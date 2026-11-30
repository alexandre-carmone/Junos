//! The internal scheduler's task: it owns `junos_sched`'s engine, feeds it
//! KStars' text, the KStars link, junos-guider's events, states and replies,
//! the browsers' `junos_sched_*` requests and their stops, and a 1 s tick,
//! then carries out what it returns.
//!
//! The inputs come through inline taps (`kstars_ws.rs`, `proxy.rs`,
//! `guider.rs`) into an unbounded queue, not from the hub's broadcast, which
//! drops messages when a reader lags: a lost `Aborted` or load reply could
//! not be recovered.
//!
//! What the engine returns is done in order:
//! - a junos-guider call goes through `GuiderLink::call`; its reply, or the
//!   `-32603` error it gets at once without the daemon, comes back as an
//!   `Input::GuiderReply`;
//! - a KStars command goes to the attached session, given 5 s to queue. A
//!   command that can't (no session, a stalled socket) is only logged: the
//!   steps' own accept timers and watchdogs turn it into `no_response`, and
//!   the session's end is what suspends the run (`ks_attached(false)`);
//! - a batch `.esq` and `plan.json` / `state.json` are written atomically
//!   under `~/.junos-scheduler/` (the `.esq` before the command that loads
//!   it). A batch that can't be written is not loaded — KStars would run
//!   the last file there — and the engine gets a refused load instead;
//! - a message for the browsers is folded into the hub's replay (the
//!   `junos_sched_*` stickies) and broadcast. `junos_sched_reply` goes to
//!   every browser: it carries the request's `req`, and a browser keeps only
//!   its own.
//!
//! `junos_sched_library` goes to the calibration library
//! (`sched_library.rs`), whose scans run beside the engine: each one's
//! frames go to the engine (`Input::Library`), and the engine's
//! `Out::LibraryRescan` starts one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use junos_sched::engine::{Engine, EngineCfg, Input, LogLevel, Out, PersistFile, Persisted, World};
use junos_sched::model::Plan;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use crate::guider::GuiderLink;
use crate::hub::Hub;
use crate::sched_library::{Index, Library};
use crate::taskqueue::write_atomic;

/// Message types the scheduler takes from browsers.
pub const SCHED_PREFIX: &str = "junos_sched_";

/// The browser commands that stop something in KStars: a failure right
/// after one is the user's, and pauses the run instead of retrying.
const USER_STOPS: &[&str] = &["capture_stop", "focus_stop", "align_stop", "guide_stop", "mount_abort", "mount_park"];

/// The browsers' junos-guider calls that stop it (`set_paused` only when it
/// pauses): a user stop too.
const GUIDER_USER_STOPS: &[&str] = &["stop_capture", "shutdown", "set_paused"];

/// A KStars command gets this long to be queued.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) enum Msg {
    Engine(Input),
    Library { req: Value, action: String },
    /// A library scan is over.
    Scanned(Index),
}

/// The way in: cheap to clone, never blocks.
#[derive(Clone)]
pub struct SchedHandle {
    tx: mpsc::UnboundedSender<Msg>,
}

impl SchedHandle {
    fn send(&self, input: Input) {
        let _ = self.tx.send(Msg::Engine(input));
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> (SchedHandle, mpsc::UnboundedReceiver<Msg>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (SchedHandle { tx }, rx)
    }

    /// A KStars text message, before anything else may drop it.
    pub fn observe(&self, text: &str) {
        if World::wants(text) {
            self.send(Input::Ks(text.to_string()));
        }
    }

    /// The KStars message session opened or closed.
    pub fn ks_attached(&self, on: bool) {
        self.send(Input::KsAttached(on));
    }

    /// A junos-guider `guider_event` or `guider_state` (the link's detach
    /// is a `guider_state {attached:false}`).
    pub fn guider(&self, text: &str) {
        self.send(Input::Guider(text.to_string()));
    }

    /// The reply to the scheduler's `GuiderLink::call` `id`.
    pub fn guider_reply(&self, id: String, result: Option<Value>, error: Option<Value>) {
        self.send(Input::GuiderReply { id, result, error });
    }

    /// A browser's `guider_rpc`, on its way to junos-guider: a stop or a
    /// pause is noted as the user's, as a KStars stop is.
    pub fn guider_from_browser(&self, text: &str) {
        if !GUIDER_USER_STOPS.iter().any(|m| text.contains(m)) {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(text) else { return };
        let p = &v["payload"];
        let method = p["method"].as_str().unwrap_or_default();
        // `set_paused` takes `{paused}` or `[paused]`, as in PHD2.
        let pause = p["params"]["paused"] == true || p["params"][0] == true;
        if GUIDER_USER_STOPS.contains(&method) && (method != "set_paused" || pause) {
            self.send(Input::UserStop(format!("junos-guider {method}")));
        }
    }

    /// A browser message: `true` when it was the scheduler's
    /// (`junos_sched_*`), which never goes to KStars. A browser stop is
    /// noted and left for the caller to forward.
    pub fn from_browser(&self, text: &str) -> bool {
        let stop = USER_STOPS.iter().any(|t| text.contains(t));
        if !stop && !text.contains(SCHED_PREFIX) {
            return false;
        }
        let Ok(v) = serde_json::from_str::<Value>(text) else { return false };
        let Some(t) = v["type"].as_str() else { return false };
        if USER_STOPS.contains(&t) {
            self.send(Input::UserStop(t.to_string()));
            return false;
        }
        if !t.starts_with(SCHED_PREFIX) {
            return false;
        }
        let p = &v["payload"];
        let req = p["req"].clone();
        let action = p["action"].as_str().unwrap_or_default().to_string();
        match t {
            "junos_sched_plan_save" => self.send(Input::PlanSave {
                req,
                base_rev: p["base_rev"].as_u64().unwrap_or(u64::MAX),
                plan: p["plan"].clone(),
            }),
            "junos_sched_control" => {
                let job = p["job"].as_str().map(str::to_string);
                self.send(Input::Control { req, action, job, id: p["id"].as_u64() });
            }
            "junos_sched_library" => {
                let _ = self.tx.send(Msg::Library { req, action });
            }
            other => debug!("Unknown scheduler message {other}"),
        }
        true
    }
}

/// `~/.junos-scheduler`.
pub fn dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".junos-scheduler"))
        .unwrap_or_else(|| PathBuf::from(".junos-scheduler"))
}

/// The scheduler's queue, drained by `spawn`'s task (which also queues
/// its own library scans on it).
pub struct Inbox(mpsc::UnboundedReceiver<Msg>, mpsc::UnboundedSender<Msg>);

/// The scheduler's way in, made before its task since the guider link taps
/// into it.
pub fn inbox() -> (SchedHandle, Inbox) {
    let (tx, rx) = mpsc::unbounded_channel();
    // The engine's stickies go out on its first input.
    let _ = tx.send(Msg::Engine(Input::Tick));
    (SchedHandle { tx: tx.clone() }, Inbox(rx, tx))
}

/// Start the task on `inbox`, its engine rebuilt from `dir`'s `plan.json`
/// and `state.json`, its junos-guider calls made through `guider`; the
/// library folder defaults to `<captures>/Calibration`.
pub fn spawn(hub: Hub, dir: PathBuf, captures: PathBuf, guider: GuiderLink, inbox: Inbox) {
    let esq_dir = dir.join("esq");
    if let Err(e) = std::fs::create_dir_all(&esq_dir) {
        error!("Scheduler folder {} unusable: {e}", esq_dir.display());
    }
    let plan: Plan = load(&dir.join("plan.json")).unwrap_or_default();
    let state: Option<Persisted> = load(&dir.join("state.json"));
    info!("Scheduler: {} job(s), plan rev {}, in {}", plan.jobs.len(), plan.rev, dir.display());
    let cfg = EngineCfg { utc_offset_min: utc_offset_min(), esq_dir: esq_dir.to_string_lossy().into_owned() };
    let engine = Engine::new(plan, state, cfg);
    let mut library = Library::new(dir.join("library.json"), captures);
    let Inbox(rx, tx) = inbox;
    library.scan(None, engine.plan(), &tx);
    tokio::spawn(run(engine, library, rx, tx, hub, guider, dir));
}

/// A JSON file, or `None`; one that doesn't parse is set aside as
/// `<name>.bad` so the scheduler starts fresh.
fn load<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            warn!("Scheduler: cannot read {}: {e}", path.display());
            return None;
        }
    };
    match serde_json::from_str(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            let bad = path.with_extension("json.bad");
            let _ = std::fs::rename(path, &bad);
            error!("Scheduler: {} is unreadable ({e}), moved to {}: starting fresh", path.display(), bad.display());
            None
        }
    }
}

fn utc_offset_min() -> i32 {
    chrono::Local::now().offset().local_minus_utc() / 60
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

async fn run(mut engine: Engine, mut library: Library, mut rx: mpsc::UnboundedReceiver<Msg>,
             tx: mpsc::UnboundedSender<Msg>, hub: Hub, guider: GuiderLink, dir: PathBuf) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let msg = tokio::select! {
            m = rx.recv() => match m {
                Some(m) => m,
                None => return,
            },
            _ = tick.tick() => {
                engine.set_utc_offset(utc_offset_min());
                Msg::Engine(Input::Tick)
            }
        };
        let outs = match msg {
            Msg::Engine(input) => {
                let (rev, tick) = (engine.plan().rev, input == Input::Tick);
                let outs = engine.handle(now_ms(), input);
                // A new plan may need other sets, or name another folder.
                if engine.plan().rev != rev || (tick && library.due(engine.run_state())) {
                    library.scan(None, engine.plan(), &tx);
                }
                outs
            }
            Msg::Library { req, action } => library.asked(req, &action, engine.plan(), &tx),
            Msg::Scanned(index) => {
                let (mut outs, input) = library.scanned(index, engine.plan(), now_ms(), &tx);
                outs.extend(engine.handle(now_ms(), input));
                outs
            }
        };
        for line in engine.drain_log() {
            let job = line.job.as_deref().unwrap_or("-");
            match line.level {
                LogLevel::Info => info!(job, code = line.code, "scheduler: {}", line.text),
                LogLevel::Warn => warn!(job, code = line.code, "scheduler: {}", line.text),
                LogLevel::Error | LogLevel::Critical => error!(job, code = line.code, "scheduler: {}", line.text),
            }
        }
        let mut unwritten: Option<String> = None;
        for out in outs {
            match out {
                Out::LibraryRescan => library.scan(None, engine.plan(), &tx),
                Out::WriteFile { path, contents } => {
                    if let Err(e) = write_atomic(Path::new(&path), contents.as_bytes(), false) {
                        error!("Scheduler: cannot write {path}: {e}");
                        unwritten = Some(path);
                    }
                }
                // The load that follows the batch file.
                Out::Ks(text) if unwritten.is_some() && text.contains("capture_load_sequence_file") => {
                    let path = unwritten.take();
                    let reply = json!({"type": "capture_load_sequence_file", "payload": {"result": false, "path": path}});
                    let _ = tx.send(Msg::Engine(Input::Ks(reply.to_string())));
                }
                out => execute(&hub, &guider, &dir, out).await,
            }
        }
    }
}

async fn execute(hub: &Hub, guider: &GuiderLink, dir: &Path, out: Out) {
    match out {
        Out::GuiderRpc { id, method, params } => guider.call(id, method, params),
        Out::Ks(text) => match tokio::time::timeout(SEND_TIMEOUT, hub.send_to_kstars(text)).await {
            Ok(true) => {}
            Ok(false) => debug!("Scheduler command dropped: no KStars session"),
            Err(_) => warn!("Scheduler command dropped: KStars is not reading"),
        },
        Out::Persist { file, json } => {
            let path = dir.join(match file {
                PersistFile::Plan => "plan.json",
                PersistFile::State => "state.json",
            });
            if let Err(e) = write_atomic(&path, json.as_bytes(), false) {
                error!("Scheduler: cannot write {}: {e}", path.display());
            }
        }
        Out::Publish { text } => {
            hub.capture(&text).await;
            hub.broadcast_text(text);
        }
        // `run` scans the library and writes the batch files itself.
        Out::LibraryRescan | Out::WriteFile { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::Outbound;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("junos-sched-{tag}-{}-{nanos}", std::process::id()))
    }

    fn msg(ty: &str, payload: Value) -> String {
        json!({"type": ty, "payload": payload}).to_string()
    }

    #[test]
    fn browser_messages_are_sorted() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let h = SchedHandle { tx };
        assert!(h.from_browser(&msg("junos_sched_control", json!({"req": "a", "action": "start"}))));
        assert!(matches!(rx.try_recv(), Ok(Msg::Engine(Input::Control { action, .. })) if action == "start"));
        assert!(h.from_browser(&msg("junos_sched_control", json!({"req": "b", "action": "ack", "id": 7}))));
        assert!(matches!(rx.try_recv(), Ok(Msg::Engine(Input::Control { id: Some(7), .. }))));
        assert!(h.from_browser(&msg("junos_sched_plan_save", json!({"req": 1, "base_rev": 4, "plan": {}}))));
        assert!(matches!(rx.try_recv(), Ok(Msg::Engine(Input::PlanSave { base_rev: 4, .. }))));
        assert!(h.from_browser(&msg("junos_sched_library", json!({"req": 2, "action": "rescan"}))));
        assert!(matches!(rx.try_recv(), Ok(Msg::Library { .. })));
        // A stop is noted and still forwarded; anything else is KStars'.
        assert!(!h.from_browser(&msg("capture_stop", json!({}))));
        assert!(matches!(rx.try_recv(), Ok(Msg::Engine(Input::UserStop(t))) if t == "capture_stop"));
        assert!(!h.from_browser(&msg("capture_start", json!({"note": "junos_sched_"}))));
        assert!(rx.try_recv().is_err());
        // junos-guider: a stop or a pause, not a resume nor a loop.
        h.guider_from_browser(&msg("guider_rpc", json!({"method": "stop_capture", "params": {}, "id": 1})));
        assert!(matches!(rx.try_recv(), Ok(Msg::Engine(Input::UserStop(t))) if t == "junos-guider stop_capture"));
        h.guider_from_browser(&msg("guider_rpc", json!({"method": "set_paused", "params": [true], "id": 2})));
        assert!(matches!(rx.try_recv(), Ok(Msg::Engine(Input::UserStop(_)))));
        h.guider_from_browser(&msg("guider_rpc", json!({"method": "set_paused", "params": {"paused": false}, "id": 3})));
        h.guider_from_browser(&msg("guider_rpc", json!({"method": "loop", "params": {}, "id": 4})));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_bad_state_file_is_set_aside() {
        let dir = temp_dir("bad");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("state.json"), "{not json").unwrap();
        assert!(load::<Persisted>(&dir.join("state.json")).is_none());
        assert!(dir.join("state.json.bad").exists() && !dir.join("state.json").exists());
        assert!(load::<Persisted>(&dir.join("plan.json")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The next browser message of type `ty` matching `want`.
    async fn browser_until(rx: &mut tokio::sync::broadcast::Receiver<std::sync::Arc<Outbound>>, ty: &str,
                           want: impl Fn(&Value) -> bool) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Outbound::Text(t) = rx.recv().await.unwrap().as_ref() {
                    let v: Value = serde_json::from_str(t).unwrap();
                    if v["type"] == ty && want(&v["payload"]) {
                        return v["payload"].clone();
                    }
                }
            }
        }).await.expect("browser message")
    }

    /// The next KStars command of type `ty`.
    async fn kstars_until(rx: &mut mpsc::Receiver<String>, ty: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let v: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
                if v["type"] == ty {
                    return v["payload"].clone();
                }
            }
        }).await.expect("KStars command")
    }

    #[tokio::test]
    async fn a_darks_run_through_the_task() {
        let dir = temp_dir("run");
        let hub = Hub::new();
        let (ks_tx, mut ks_rx) = mpsc::channel(64);
        *hub.kstars_msg_tx.lock().await = Some(ks_tx);
        let mut browser = hub.subscribe();
        let (sched, inbox) = inbox();
        let guider = GuiderLink::spawn(hub.clone(), "ws://127.0.0.1:1".into(), Some(sched.clone()));
        spawn(hub.clone(), dir.clone(), dir.join("captures"), guider, inbox);

        let plan = json!({
            "rigs": [{"profile": "Sim", "camera": "CCD Simulator"}],
            "jobs": [{"id": "darks", "rig": "Sim", "steps": [{"kind": {"type": "capture"}}],
                      "frames": [{"kind": "dark", "exposure": 1, "count": 2}]}]});
        assert!(sched.from_browser(&msg("junos_sched_plan_save", json!({"req": "s", "base_rev": 0, "plan": plan}))));
        let r = browser_until(&mut browser, "junos_sched_reply", |p| p["req"] == "s").await;
        assert_eq!((r["ok"].as_bool(), r["rev"].as_u64()), (Some(true), Some(1)));

        // KStars online with the rig's profile.
        sched.ks_attached(true);
        sched.observe(&msg("new_connection_state", json!({"connected": true, "online": true})));
        sched.observe(&msg("get_profiles", json!({"selectedProfile": "Sim", "profiles": []})));
        sched.observe(&msg("new_capture_state", json!({"status": "Idle"})));
        sched.from_browser(&msg("junos_sched_control", json!({"req": "go", "action": "start"})));
        let r = browser_until(&mut browser, "junos_sched_reply", |p| p["req"] == "go").await;
        assert_eq!(r["ok"], true, "{r}");

        let load = kstars_until(&mut ks_rx, "capture_load_sequence_file").await;
        let path = load["filepath"].as_str().unwrap().to_string();
        assert_eq!(Path::new(&path), dir.join("esq").join("darks.esq"));
        assert!(std::fs::read_to_string(&path).unwrap().contains("<Count>2</Count>"));
        sched.observe(&msg("capture_load_sequence_file", json!({"result": true, "path": path})));
        kstars_until(&mut ks_rx, "capture_start").await;
        for m in [json!({"status": "Capturing"}), json!({"seqv": 1, "seqr": 2}), json!({"seqv": 2, "seqr": 2}),
                  json!({"status": "Idle"}), json!({"status": "Complete"})] {
            sched.observe(&msg("new_capture_state", m));
        }
        browser_until(&mut browser, "junos_sched_state", |p| p["run"] == "stopped").await;

        // The stickies are in the replay; the run is on disk.
        let snap = hub.replay_snapshot().await.join("\n");
        for t in ["junos_sched_plan", "junos_sched_state", "junos_sched_log", "junos_sched_library"] {
            assert!(snap.contains(t), "{t} replayed");
        }
        let saved: Persisted = serde_json::from_str(&std::fs::read_to_string(dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved.jobs["darks"].done, vec![2]);
        let plan: Plan = serde_json::from_str(&std::fs::read_to_string(dir.join("plan.json")).unwrap()).unwrap();
        assert_eq!(plan.rev, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_batch_that_cannot_be_written_is_not_loaded() {
        let dir = temp_dir("unwritable");
        std::fs::create_dir_all(&dir).unwrap();
        // `esq` is a file: no batch can be written under it.
        std::fs::write(dir.join("esq"), "").unwrap();
        let hub = Hub::new();
        let (ks_tx, mut ks_rx) = mpsc::channel(64);
        *hub.kstars_msg_tx.lock().await = Some(ks_tx);
        let mut browser = hub.subscribe();
        let (sched, inbox) = inbox();
        let guider = GuiderLink::spawn(hub.clone(), "ws://127.0.0.1:1".into(), Some(sched.clone()));
        spawn(hub.clone(), dir.clone(), dir.join("captures"), guider, inbox);

        let plan = json!({
            "rigs": [{"profile": "Sim", "camera": "CCD Simulator"}],
            "jobs": [{"id": "darks", "rig": "Sim", "steps": [{"kind": {"type": "capture"}}],
                      "frames": [{"kind": "dark", "exposure": 1, "count": 2}]}]});
        sched.from_browser(&msg("junos_sched_plan_save", json!({"req": "s", "base_rev": 0, "plan": plan})));
        browser_until(&mut browser, "junos_sched_reply", |p| p["req"] == "s").await;
        sched.ks_attached(true);
        sched.observe(&msg("new_connection_state", json!({"connected": true, "online": true})));
        sched.observe(&msg("get_profiles", json!({"selectedProfile": "Sim", "profiles": []})));
        sched.observe(&msg("new_capture_state", json!({"status": "Idle"})));
        sched.from_browser(&msg("junos_sched_control", json!({"req": "go", "action": "start"})));
        let s = browser_until(&mut browser, "junos_sched_state", |p| p["jobs"][0]["status"] == "error").await;
        assert_eq!(s["jobs"][0]["last_error"]["code"], "load_failed");
        while let Ok(text) = ks_rx.try_recv() {
            assert!(!text.contains("capture_load_sequence_file"), "{text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_library_job_runs_on_the_scanned_library() {
        let dir = temp_dir("lib");
        let hub = Hub::new();
        let (ks_tx, mut ks_rx) = mpsc::channel(64);
        *hub.kstars_msg_tx.lock().await = Some(ks_tx);
        let mut browser = hub.subscribe();
        let (sched, inbox) = inbox();
        let guider = GuiderLink::spawn(hub.clone(), "ws://127.0.0.1:1".into(), Some(sched.clone()));
        spawn(hub.clone(), dir.clone(), dir.join("captures"), guider, inbox);

        // A light job that can't run tonight needs 2 bias frames; the
        // Library job shoots them into the (empty) library.
        let plan = json!({
            "rigs": [{"profile": "Sim", "camera": "CCD Simulator"}],
            "settings": {"library": {"bias": 2, "darks": 0}},
            "jobs": [{"id": "m31", "rig": "Sim", "steps": [{"kind": {"type": "capture"}}],
                      "frames": [{"exposure": 60, "count": 5}], "constraints": {"start_after": 4_000_000_000_000_i64}},
                     {"id": "lib", "rig": "Sim", "kind": "library", "steps": [{"kind": {"type": "capture"}}]}]});
        assert!(sched.from_browser(&msg("junos_sched_plan_save", json!({"req": "s", "base_rev": 0, "plan": plan}))));
        let r = browser_until(&mut browser, "junos_sched_reply", |p| p["req"] == "s").await;
        assert_eq!(r["ok"], true, "{r}");
        sched.ks_attached(true);
        sched.observe(&msg("new_connection_state", json!({"connected": true, "online": true})));
        sched.observe(&msg("get_profiles", json!({"selectedProfile": "Sim", "profiles": []})));
        sched.observe(&msg("new_capture_state", json!({"status": "Idle"})));
        sched.from_browser(&msg("junos_sched_control", json!({"req": "go", "action": "start"})));

        let load = kstars_until(&mut ks_rx, "capture_load_sequence_file").await;
        let path = load["filepath"].as_str().unwrap().to_string();
        let esq = std::fs::read_to_string(&path).unwrap();
        let lib = dir.join("captures").join("Calibration");
        assert!(esq.contains("<Type>Bias</Type>") && esq.contains("<Count>2</Count>"), "{esq}");
        assert!(esq.contains(&format!("<FITSDirectory>{}</FITSDirectory>", lib.display())), "{esq}");
        sched.observe(&msg("capture_load_sequence_file", json!({"result": true, "path": path})));
        kstars_until(&mut ks_rx, "capture_start").await;
        for m in [json!({"status": "Capturing"}), json!({"seqv": 2, "seqr": 2}), json!({"status": "Complete"})] {
            sched.observe(&msg("new_capture_state", m));
        }
        // The rescan it asks for finds none of them: not tonight any more.
        let s = browser_until(&mut browser, "junos_sched_state", |p| p["jobs"][1]["status"] == "aborted").await;
        assert_eq!(s["jobs"][1]["last_error"]["code"], "library_no_progress");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
