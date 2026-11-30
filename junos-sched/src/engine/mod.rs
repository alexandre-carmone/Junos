//! The scheduler engine: pure and deterministic, as junos-guider's engine.
//!
//! The server feeds it everything as an [`Input`] with the time
//! (`Engine::handle(now_ms, input)`) — KStars' raw text, the KStars link, the
//! browsers' requests, a 1 s tick — and carries out the [`Out`]s it returns,
//! in order: KStars commands, files, persistence, messages for the browsers.
//! Nothing in here does I/O or reads a clock, so the tests drive it with a
//! scripted KStars and a fake clock.
//!
//! The run (`RunState`): `idle` until a Start, then `running` a job or
//! `waiting` for one to become eligible; `suspended` while KStars is away
//! or not online (no commands, the job re-entered at its first step with
//! its counts on return, paused instead on another night; the night's end
//! meanwhile stops it); `paused` by the user or by a stop from outside the
//! scheduler (never retried); `safe_parked` after an `on_fail: stop`, too
//! many aborts in a row or the mount parking or failing on its own;
//! `stopped` at the end of the night. Which job runs, its constraints and
//! the night's end are `select.rs`'s; Library jobs and the dark filler,
//! which shoot the calibration library's missing frames, `filler.rs`'s.
//!
//! A job runs its steps in order. A failed step follows its [`Policy`]: the
//! retry delay (× attempt with `backoff`), then the `recovery` entries in
//! order, then the step again; once the retries are spent, `on_fail`. A
//! recovery runs once, with its kind's default timeout; one that fails
//! fails that retry. A capture that aborts because guiding was lost runs
//! the policy's `on_guide_lost` instead of `recovery` before its retry.
//! Configuration failures (KStars refusing the sequence) put the job in
//! Error at once. Any failure within 15 s of a stop tapped in a browser
//! (`Input::UserStop`) pauses the run instead. An attempt that ends badly
//! stops what it left running (`StepRun::abandon`); each stop the engine
//! sends makes the module's `Aborted` / `Idle` its own for 15 s.
//!
//! Step timers run on a step clock that stands still while a meridian flip
//! is under way (`meridianFlipStatus` 3–5: accepted, running, completed):
//! Ekos owns the flip, and the steps ignore align / guide / focus terminal
//! states meanwhile.
//!
//! Wire (the `junos_sched_*` family, all times unix ms): the engine
//! publishes the stickies `junos_sched_plan {plan}`, `junos_sched_state`
//! (`state_json`, at most once a second) and `junos_sched_log {lines}` (the
//! last 300), and answers each `junos_sched_plan_save` / `junos_sched_control`
//! with `junos_sched_reply {req, ok, errors, rev}`, `errors` being
//! `{job, level, code, text}` objects; a reply goes out after the plan it
//! saved. What the browsers show in words comes as codes they translate:
//! the run's `reason_code` (beside the English `reason`), a job's `why_not`,
//! and `active.detail` (with the module's KStars status in `active.status`).

pub mod persist;
pub mod world;

mod capture;
mod guider;
mod flats;
mod filler;
mod select;
mod sky;
mod steps;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_guider;
#[cfg(test)]
mod tests_flats;
#[cfg(test)]
mod tests_filler;
#[cfg(test)]
mod tests_night;
#[cfg(test)]
mod tests_sky;

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{json, Value};

use crate::astro::twilight;
use crate::calib::CalFrame;
use crate::model::{validate, FrameKind, Job, JobKind, Level, OnFail, Plan, Policy, Recovery, StepKind};
pub use persist::{night_of, Alert, ErrInfo, Intent, JobProgress, JobStatus, LogLevel, LogLine, Persisted};
use persist::{ALERT_CAP, LOG_CAP};
use steps::{Class, Cx, Fail, MountRun, Res, StepRun};
pub use filler::FILLER;
pub use world::{Ev, World};

/// A failure this soon after a browser's stop is the user's, not KStars'.
const USER_STOP_MS: i64 = 15_000;
/// After a restart, wait this long for KStars before pausing the run.
const RESTART_WAIT_MS: i64 = 15 * 60_000;
/// Alert when KStars has been away this long.
const LINK_ALERT_MS: i64 = 5 * 60_000;
/// A safe park that didn't take is tried again after this.
const PARK_RETRY_MS: i64 = 2 * 60_000;
/// A park restored at boot waits this long at most for the mount's status.
const STATES_WAIT_MS: i64 = 10_000;
/// The cooldown of a job whose steps ended with frames left.
const LEFT_COOLDOWN_MIN: u32 = 20;
/// A job start waits this long at most for the cap's state and, after KStars
/// came back, for the module states.
const PREPARE_MS: i64 = 10_000;
/// A meridian flip still under way after this is stuck: the step clock runs
/// again and the active step fails.
const FLIP_STUCK_MS: i64 = 30 * 60_000;

pub struct EngineCfg {
    /// Local time minus UTC, minutes: the night rolls over at local noon.
    pub utc_offset_min: i32,
    /// Where the batch `.esq` files go.
    pub esq_dir:        String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// A KStars text message, raw.
    Ks(String),
    /// The KStars message session opened or closed.
    KsAttached(bool),
    /// junos-guider text, raw: `guider_event`, `guider_state` (only its link
    /// and app state are read).
    Guider(String),
    /// The reply to an `Out::GuiderRpc`: `result` or `error` (`{code,
    /// message}`), as `guider_rpc_result` carries them.
    GuiderReply { id: String, result: Option<Value>, error: Option<Value> },
    /// `junos_sched_control {req, action, job?, id?}` (`id`: the alert an
    /// `ack` acknowledges; all of them without).
    Control { req: Value, action: String, job: Option<String>, id: Option<u64> },
    /// `junos_sched_plan_save {req, base_rev, plan}`.
    PlanSave { req: Value, base_rev: u64, plan: Value },
    /// A browser sent a stop (`capture_stop`, `mount_abort`, …) to KStars.
    UserStop(String),
    /// The calibration library after a scan: its folder, its frames, and
    /// when the scan began (unix ms).
    Library { dir: String, frames: Vec<CalFrame>, since: i64 },
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersistFile {
    Plan,
    State,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    /// A whole `{type, payload}` text for KStars.
    Ks(String),
    /// A batch `.esq`, to write atomically before the next `Ks`.
    WriteFile { path: String, contents: String },
    /// `plan.json` or `state.json`, whole.
    Persist { file: PersistFile, json: String },
    /// A whole message for every browser.
    Publish { text: String },
    /// A junos-guider JSON-RPC call; `id` is `"s{n}"`, answered by an
    /// `Input::GuiderReply` with the same `id`.
    GuiderRpc { id: String, method: String, params: Value },
    /// Scan the calibration library again: frames were shot into it. The
    /// answer is an `Input::Library` from a scan begun after this.
    LibraryRescan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Idle,
    Running,
    Waiting,
    Suspended,
    Paused,
    SafeParked,
    Stopped,
}

enum Phase {
    Run(StepRun),
    /// Before a retry.
    Delay { until: i64 },
    /// Before the job's first step (`first`), `until` at most: the reply to
    /// the job start's `CAP_PARK` query (`cap`: the device and `prop_seq`
    /// when it went out) and, after KStars came back, the module states
    /// (`states`: the guide state known again).
    Prepare { first: usize, cap: Option<(String, u64)>, states: bool, until: i64 },
    /// The recovery entries before a retry, `list[idx]` running until its
    /// kind's default timeout.
    Recover { idx: usize, list: Vec<Recovery>, run: StepRun, until: Option<i64> },
    /// `on_fail: park_and_wait`: parking (until `park_until` at most, the
    /// Park step's default timeout), then waiting.
    ParkWait { park: Option<MountRun>, park_until: i64, wait_ms: i64, until: Option<i64> },
}

/// The job being run.
struct Active {
    job:     String,
    step:    usize,
    /// 1 for the first try.
    attempt: u8,
    policy:  Policy,
    /// When this attempt started (the step's `timeout_s`).
    started: i64,
    phase:   Phase,
    /// The last failure was a capture losing its guiding: the retry runs
    /// `on_guide_lost`.
    lost:    bool,
}

/// Parking the mount after the run: verified, tried again every 2 min.
struct Shutdown {
    sent:   Option<i64>,
    probed: bool,
    /// A park restored at boot, not sent yet: until when its first
    /// `mount_park` waits for the mount's status (`get_states`' answer);
    /// `i64::MAX` until KStars is online.
    wait:   Option<i64>,
}

struct Suspension {
    since:   i64,
    prev:    RunState,
    /// Waiting for KStars after a server restart.
    restart: bool,
    alerted: bool,
}

pub struct Engine {
    cfg:        EngineCfg,
    plan:       Plan,
    st:         Persisted,
    world:      World,
    run:        RunState,
    /// Why the run is in its state: a code for the browsers, and in English.
    reason_code: &'static str,
    reason:     String,
    active:     Option<Active>,
    shutdown:   Option<Shutdown>,
    susp:       Option<Suspension>,
    /// Jobs with validation errors.
    invalid:    BTreeSet<String>,
    user_stop:  Option<i64>,
    /// Per module, until when (step clock) a stop is the engine's own.
    expect:     BTreeMap<&'static str, i64>,
    /// Step-clock time of Ekos' last guide abort not caused by the engine.
    guide_lost: Option<i64>,
    /// Real time the step clock lost to meridian flips, and the start of
    /// the flip under way.
    frozen:     i64,
    flip_since: Option<i64>,
    /// The flip under way was given up on (`FLIP_STUCK_MS`): the clock runs
    /// until KStars reports another.
    flip_stuck: bool,
    link_ok:    bool,
    dialog:     Option<String>,
    booted:     bool,
    now:        i64,
    out:        Vec<Out>,
    notes:      Vec<(LogLevel, &'static str, String)>,
    good_batch: bool,
    /// A darks or bias batch ended (`Cx::cap_closed`).
    cap_closed: bool,
    /// KStars came back: the next job start waits for the module states.
    reentry:    bool,
    /// A batch ended: check the running job's constraints.
    recheck:    bool,
    /// The last minute's check (`select::check`).
    last_check: i64,
    fresh:      Vec<LogLine>,
    /// `junos_sched_reply`s, published after the plan they may have saved.
    replies:    Vec<Value>,
    // What to write or publish at the end of `handle`.
    dirty:      bool,
    plan_dirty: bool,
    plan_pub:   bool,
    log_pub:    bool,
    force_pub:  bool,
    last_state: String,
    last_pub:   i64,
    /// The last junos-guider call id's number (guider.rs).
    rpc_seq:    u64,
    /// The job waiting for junos-guider to come back (guider.rs).
    ghold:      Option<guider::Hold>,
    /// The library index, Library jobs' rows and the dark filler.
    fill:       filler::Fill,
}

impl Engine {
    pub fn new(plan: Plan, persisted: Option<Persisted>, cfg: EngineCfg) -> Engine {
        let mut e = Engine {
            cfg,
            plan,
            st: persisted.unwrap_or_default(),
            world: World::default(),
            run: RunState::Idle,
            reason_code: "",
            reason: String::new(),
            active: None,
            shutdown: None,
            susp: None,
            invalid: BTreeSet::new(),
            user_stop: None,
            expect: BTreeMap::new(),
            guide_lost: None,
            frozen: 0,
            flip_since: None,
            flip_stuck: false,
            link_ok: false,
            dialog: None,
            booted: false,
            now: 0,
            out: Vec::new(),
            notes: Vec::new(),
            good_batch: false,
            cap_closed: false,
            reentry: false,
            recheck: false,
            last_check: 0,
            fresh: Vec::new(),
            replies: Vec::new(),
            dirty: false,
            plan_dirty: false,
            plan_pub: true,
            log_pub: true,
            force_pub: true,
            last_state: String::new(),
            last_pub: i64::MIN,
            rpc_seq: 0,
            ghold: None,
            fill: filler::Fill::default(),
        };
        // A plan that failed to load is empty: its jobs' progress stays.
        e.plan_changed(false);
        e
    }

    pub fn set_utc_offset(&mut self, min: i32) {
        self.cfg.utc_offset_min = min;
    }

    /// The step clock: real time less the meridian flips.
    fn clock(&self) -> i64 {
        self.now - self.frozen - self.flip_since.map_or(0, |s| self.now - s)
    }

    /// Stop or restart the step clock as a flip starts or ends; a flip that
    /// lasts past `FLIP_STUCK_MS` fails the active step.
    fn follow_flip(&mut self) {
        if !self.world.flipping() {
            self.flip_stuck = false;
        }
        if let Some(s) = self.flip_since.filter(|s| self.now - s >= FLIP_STUCK_MS) {
            self.frozen += self.now - s;
            self.flip_since = None;
            self.flip_stuck = true;
            if self.active.is_some() {
                let f = Fail { class: Class::Step, code: "flip_stuck", text: "the meridian flip did not end in 30 min".into() };
                self.fail_active(f);
            }
            return;
        }
        match (self.world.flipping() && !self.flip_stuck, self.flip_since) {
            (true, None) => {
                self.flip_since = Some(self.now);
                if self.active.is_some() {
                    self.log(LogLevel::Info, None, None, "flip", "meridian flip: step timers on hold");
                }
            }
            (false, Some(s)) => {
                self.frozen += self.now - s;
                self.flip_since = None;
                if self.active.is_some() {
                    self.log(LogLevel::Info, None, None, "flip_over", "meridian flip over");
                }
            }
            _ => {}
        }
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn persisted(&self) -> &Persisted {
        &self.st
    }

    pub fn run_state(&self) -> RunState {
        self.run
    }

    /// The log lines written since the last call (for the server's tracing).
    pub fn drain_log(&mut self) -> Vec<LogLine> {
        std::mem::take(&mut self.fresh)
    }

    pub fn handle(&mut self, now_ms: i64, input: Input) -> Vec<Out> {
        self.now = now_ms;
        if !self.booted {
            self.boot();
        }
        match input {
            Input::Ks(text) => {
                for ev in self.world.apply(&text) {
                    self.on_event(ev);
                }
            }
            Input::KsAttached(on) => {
                self.world.set_attached(on);
                if on {
                    self.ks("get_connection", json!({}));
                }
                self.link_changed();
            }
            Input::Guider(text) => self.guider_input(&text),
            Input::GuiderReply { id, result, error } => self.on_event(Ev::GuiderReply { id, result, error }),
            Input::Control { req, action, job, id } => self.control(req, &action, job.as_deref(), id),
            Input::PlanSave { req, base_rev, plan } => self.plan_save(req, base_rev, plan),
            Input::UserStop(ty) => {
                self.user_stop = Some(self.now);
                if self.active.is_some() {
                    self.log(LogLevel::Info, None, None, "user_stop", format!("{ty} sent from a browser"));
                }
            }
            Input::Library { dir, frames, since } => self.on_library(dir, frames, since),
            Input::Tick => self.tick(),
        }
        if std::mem::take(&mut self.recheck) {
            self.check_active();
        }
        self.guider_hold();
        self.pump();
        self.flush();
        std::mem::take(&mut self.out)
    }

    // ── Boot, links, ticks ─────────────────────────────────────────────

    /// Rebuild the run from `state.json` on the first input (the first time
    /// the engine knows the date).
    fn boot(&mut self) {
        self.booted = true;
        for job in self.st.jobs.values_mut() {
            if job.status == JobStatus::Running {
                job.status = JobStatus::Idle;
            }
        }
        let tonight = night_of(self.now, self.cfg.utc_offset_min);
        match self.st.intent {
            Intent::Running if self.st.night == tonight => {
                self.run = RunState::Suspended;
                self.reason_code = "restart_wait";
                self.reason = "waiting for KStars after a restart".into();
                self.susp = Some(Suspension { since: self.now, prev: RunState::Running, restart: true, alerted: false });
                self.log(LogLevel::Info, None, None, "restart", "server restarted: the run resumes once KStars is online");
            }
            Intent::Running | Intent::Paused => {
                self.run = RunState::Paused;
                self.st.intent = Intent::Paused;
                self.reason_code = "restart_paused";
                self.reason = "interrupted by a server restart".into();
                self.log(LogLevel::Warn, None, None, "restart_paused", "server restarted: the run is paused, Resume to go on");
            }
            Intent::Stopped => {}
        }
        if self.st.parking && self.st.night != tonight {
            self.st.parking = false;
            self.log(LogLevel::Info, None, None, "restart_park_dropped", "server restarted after a park cut short on another night: not parking");
        } else if self.st.parking {
            self.shutdown = Some(Shutdown { sent: None, probed: false, wait: Some(i64::MAX) });
            if self.run == RunState::Idle {
                self.run = RunState::SafeParked;
                self.reason_code = "restart_park";
                self.reason = "parking the mount, as before the server restart".into();
            }
            self.log(LogLevel::Warn, None, None, "restart_park", "server restarted while parking: the mount parks once KStars is online");
        }
    }

    fn link_changed(&mut self) {
        let ok = self.world.attached && self.world.online;
        if ok == self.link_ok {
            return;
        }
        self.link_ok = ok;
        if ok {
            self.ks("get_profiles", json!({}));
            self.ks("get_states", json!({}));
            self.ks("artificial_horizon_get", json!({}));
            // A park under way starts over: the new session knows nothing
            // of the mount yet, and the old one may have lost the command.
            if let Some(sd) = &mut self.shutdown {
                sd.sent = None;
                sd.probed = false;
                if sd.wait.is_some() {
                    sd.wait = Some(self.now + STATES_WAIT_MS);
                }
            }
            // Whether each rig's cap is closed, for the first sky step; its
            // changes pushed from now on (Ekos closes it for darks itself).
            let caps: BTreeSet<String> = self.plan.rigs.iter().filter_map(|r| r.cap.clone()).collect();
            for cap in caps {
                self.ks("device_property_subscribe", json!({"device": cap, "properties": ["CAP_PARK"]}));
                self.ks("device_property_get", json!({"device": cap, "property": "CAP_PARK"}));
            }
            if self.run == RunState::Suspended {
                // Capture may have run on without us: its frames are not
                // counted, and a load must not land on a busy queue.
                self.ks("capture_stop", json!({}));
                self.expect.insert("capture", self.clock() + steps::EXPECT_STOP_MS);
                let prev = self.susp.take().map_or(RunState::Running, |s| s.prev);
                if night_of(self.now, self.cfg.utc_offset_min) != self.st.night {
                    // Another night: as after a restart, the user decides.
                    self.set_run(RunState::Paused, "night_over_while_away", "the night changed while KStars was away");
                    self.st.intent = Intent::Paused;
                    self.log(LogLevel::Warn, None, None, "night_over_while_away",
                        "KStars is back on another night: the run is paused, Resume to go on");
                } else {
                    self.run = prev;
                    self.reason_code = "";
                    self.reason.clear();
                    self.reentry = true;
                    self.log(LogLevel::Info, None, None, "link_back", "KStars is back: the run goes on");
                }
            }
        } else {
            // Where the mount points is not known any more.
            self.drop_hold(None);
        }
        if !ok && matches!(self.run, RunState::Running | RunState::Waiting) {
            self.deactivate(JobStatus::Idle, false);
            self.susp = Some(Suspension { since: self.now, prev: RunState::Running, restart: false, alerted: false });
            self.run = RunState::Suspended;
            (self.reason_code, self.reason) = if self.world.attached {
                ("ekos_offline", "Ekos is not online".into())
            } else {
                ("kstars_away", "KStars is not attached".into())
            };
            self.log(LogLevel::Info, None, None, "suspended", format!("run suspended: {}", self.reason));
        }
        self.force_pub = true;
    }

    fn tick(&mut self) {
        if let Some(s) = &mut self.susp {
            let away = self.now - s.since;
            if s.restart && away >= RESTART_WAIT_MS {
                self.susp = None;
                self.run = RunState::Paused;
                self.st.intent = Intent::Paused;
                self.reason_code = "restart_timeout";
                self.reason = "KStars did not come back after a restart".into();
                self.log(LogLevel::Warn, None, None, "restart_timeout", "KStars was not online 15 min after the restart: the run is paused");
            } else if !s.alerted && away >= LINK_ALERT_MS {
                s.alerted = true;
                self.log(LogLevel::Warn, None, None, "link_lost", "KStars has been away for 5 minutes");
            }
        }
        self.drive(None);
        if self.now - self.last_check >= select::CHECK_MS {
            self.last_check = self.now;
            self.check();
        }
    }

    fn on_event(&mut self, ev: Ev) {
        match &ev {
            Ev::Connection => self.link_changed(),
            Ev::Dialog(p) => self.on_dialog(p),
            Ev::Mount(s) => self.mount_safety(s),
            // Two schedulers can't share the rig.
            Ev::Scheduler if (1..=4).contains(&self.world.scheduler)
                && matches!(self.run, RunState::Running | RunState::Waiting) => {
                self.pause("kstars_scheduler", "KStars' own scheduler started", LogLevel::Warn);
            }
            Ev::Guide(s) if matches!(s.as_str(), "Aborted" | "Calibration error") => {
                let clock = self.clock();
                let ours = self.expect.get("guide").is_some_and(|t| clock <= *t);
                if !ours && !self.world.flipping() {
                    self.guide_lost = Some(clock);
                }
            }
            _ => {}
        }
        self.drive(Some(&ev));
    }

    // ── Browser requests ───────────────────────────────────────────────

    /// Queue the reply to `req`: `flush` sends it after the plan, so a
    /// browser that sees it ok already has the plan it saved.
    fn reply(&mut self, req: Value, errors: Vec<Value>) {
        let ok = errors.is_empty();
        self.replies.push(json!({"req": req, "ok": ok, "errors": errors, "rev": self.plan.rev}));
        self.force_pub = true;
    }

    fn refusal(code: &str, text: &str) -> Vec<Value> {
        vec![json!({"job": null, "level": "error", "code": code, "text": text})]
    }

    fn control(&mut self, req: Value, action: &str, job: Option<&str>, id: Option<u64>) {
        let errors = match action {
            "start" => self.start(),
            "stop" => {
                if !matches!(self.run, RunState::Idle | RunState::Stopped) {
                    // A safe park goes on until the mount says Parked; one
                    // restored at boot is the user's to call off.
                    let parking = self.run == RunState::SafeParked && self.reason_code != "restart_park";
                    self.stop_capture();
                    self.deactivate(JobStatus::Idle, true);
                    if !parking {
                        self.shutdown = None;
                    }
                    self.susp = None;
                    self.st.intent = Intent::Stopped;
                    self.set_run(RunState::Stopped, "user_stop", "stopped by the user");
                    self.log(LogLevel::Info, None, None, "stop", "run stopped");
                }
                vec![]
            }
            "pause" => {
                if matches!(self.run, RunState::Running | RunState::Waiting | RunState::Suspended) {
                    self.susp = None;
                    self.pause("user_pause", "paused by the user", LogLevel::Info);
                    vec![]
                } else {
                    Self::refusal("not_running", "the run is not running")
                }
            }
            "resume" => {
                if self.run == RunState::Paused {
                    self.roll_night();
                    self.go(RunState::Running);
                    self.log(LogLevel::Info, None, None, "resume", "run resumed");
                    vec![]
                } else {
                    Self::refusal("not_paused", "the run is not paused")
                }
            }
            "reset_job" | "skip_job" | "unskip" => self.job_action(action, job),
            "ack" => {
                for a in self.st.alerts.iter_mut().filter(|a| id.is_none_or(|id| a.id == id)) {
                    a.acked = true;
                }
                self.dirty = true;
                vec![]
            }
            _ => Self::refusal("bad_action", &format!("unknown action '{action}'")),
        };
        self.reply(req, errors);
    }

    fn start(&mut self) -> Vec<Value> {
        if matches!(self.run, RunState::Running | RunState::Waiting | RunState::Suspended) {
            return Self::refusal("already_running", "the run is already on");
        }
        if (1..=4).contains(&self.world.scheduler) {
            return Self::refusal("kstars_scheduler", "KStars' own scheduler is running");
        }
        let errors: Vec<Value> = validate(&self.plan)
            .into_iter()
            .filter(|i| i.level == Level::Error)
            .map(|i| serde_json::to_value(i).unwrap_or(Value::Null))
            .collect();
        if !errors.is_empty() {
            return errors;
        }
        self.roll_night();
        for p in self.st.jobs.values_mut() {
            if p.status == JobStatus::Error {
                p.status = JobStatus::Idle;
            }
        }
        // The rig was seen to; the last run's abort streak is over.
        self.st.consecutive_aborts = 0;
        self.shutdown = None;
        self.go(RunState::Running);
        self.log(LogLevel::Info, None, None, "start", "run started");
        vec![]
    }

    /// Run (or suspend until KStars is online).
    fn go(&mut self, run: RunState) {
        self.st.intent = Intent::Running;
        // A browser's stop before this Start / Resume is answered: a batch's
        // own end-of-job Idle must not be taken for it.
        self.user_stop = None;
        if self.link_ok {
            self.set_run(run, "", "");
            self.ks("get_states", json!({}));
            self.ks("artificial_horizon_get", json!({}));
            if self.world.profile.is_none() {
                self.ks("get_profiles", json!({}));
            }
            if self.world.site.is_none() {
                self.ks("astro_get_location", json!({}));
            }
            // The night is checked at the next tick.
            self.last_check = 0;
        } else {
            self.susp = Some(Suspension { since: self.now, prev: run, restart: false, alerted: false });
            self.set_run(RunState::Suspended, "wait_online", "waiting for KStars to be online");
        }
    }

    /// `reset_job` (its progress forgotten; not while it runs), `skip_job`
    /// (Aborted for tonight) and `unskip` (an Aborted job idle again, its
    /// counts kept). On the dark filler (`FILLER`): skip turns it off for
    /// tonight, reset and unskip turn it on again.
    fn job_action(&mut self, action: &str, job: Option<&str>) -> Vec<Value> {
        let Some(id) = job.filter(|id| *id == FILLER || self.plan.jobs.iter().any(|j| j.id == *id)) else {
            return Self::refusal("no_job", "no such job");
        };
        let active = self.active.as_ref().is_some_and(|a| a.job == id);
        match action {
            "reset_job" => {
                if active {
                    return Self::refusal("job_active", "the job is running");
                }
                self.st.jobs.insert(id.to_string(), JobProgress::default());
                if id == FILLER {
                    self.filler_tonight(true);
                }
                self.log(LogLevel::Info, Some(id), None, "reset_job", "job reset");
            }
            "unskip" => {
                let off = id == FILLER && self.filler_off();
                let p = self.st.jobs.entry(id.to_string()).or_default();
                if p.status != JobStatus::Aborted && !off {
                    return Self::refusal("not_aborted", "the job is not aborted");
                }
                p.status = JobStatus::Idle;
                p.aborts = 0;
                p.cooldown_until = None;
                p.last_error = None;
                if id == FILLER {
                    self.filler_tonight(true);
                }
                self.log(LogLevel::Info, Some(id), None, "unskip", "job back in tonight's run");
            }
            _ if id == FILLER => {
                if active {
                    self.stop_capture();
                    self.deactivate(JobStatus::Idle, true);
                }
                self.filler_tonight(false);
                self.log(LogLevel::Info, Some(id), None, "skip_job", "dark filler off for tonight");
            }
            _ => {
                if active {
                    self.stop_capture();
                    self.deactivate(JobStatus::Aborted, true);
                }
                let p = self.st.jobs.entry(id.to_string()).or_default();
                p.status = JobStatus::Aborted;
                p.last_error = Some(ErrInfo { class: "user".into(), code: "skipped".into(), text: "skipped".into(), t: self.now });
                self.log(LogLevel::Info, Some(id), None, "skip_job", "job skipped for tonight");
            }
        }
        // A job waiting for junos-guider waits no more.
        self.drop_hold(Some(id));
        self.dirty = true;
        vec![]
    }

    fn plan_save(&mut self, req: Value, base_rev: u64, plan: Value) {
        if base_rev != self.plan.rev {
            let text = format!("the plan changed (rev {}), reload it", self.plan.rev);
            return self.reply(req, Self::refusal("stale_rev", &text));
        }
        let mut new: Plan = match serde_json::from_value(plan) {
            Ok(p) => p,
            Err(e) => return self.reply(req, Self::refusal("bad_plan", &e.to_string())),
        };
        let errors: Vec<Value> = validate(&new)
            .into_iter()
            .filter(|i| i.level == Level::Error)
            .map(|i| serde_json::to_value(i).unwrap_or(Value::Null))
            .collect();
        if !errors.is_empty() {
            return self.reply(req, errors);
        }
        if let Some(a) = &self.active {
            let old = self.plan.jobs.iter().find(|j| j.id == a.job);
            let same = new.jobs.iter().find(|j| j.id == a.job);
            // Who guides it is read as each step and batch starts (a junos
            // rig's batches carry no dithers): it can't change mid-job.
            let junos_of = |plan: &Plan, j: &Job| guider::junos(plan.rigs.iter().find(|r| r.profile == j.rig));
            // A Library job's rows are the engine's; the filler is no plan job.
            let unchanged = match (old, same) {
                _ if a.job == FILLER => true,
                (Some(o), Some(n)) => {
                    let rows = o.kind == JobKind::Library || o.frames == n.frames;
                    n.kind == o.kind && rows && o.rig == n.rig && o.steps == n.steps
                        && junos_of(&self.plan, o) == junos_of(&new, n)
                }
                _ => false,
            };
            if !unchanged {
                return self.reply(req, Self::refusal("running_job", "the running job's frames, steps, rig and guider can't change"));
            }
        }
        new.rev = self.plan.rev + 1;
        self.plan = new;
        self.plan_changed(true);
        // The running job may have been turned off.
        self.recheck = true;
        self.plan_dirty = true;
        self.plan_pub = true;
        self.log(LogLevel::Info, None, None, "plan_saved", format!("plan saved (rev {})", self.plan.rev));
        self.reply(req, vec![]);
    }

    /// The plan is new; `prune` drops the progress of the jobs it no longer
    /// has (a save, not a start: a plan.json that failed to load would wipe
    /// every job's counts).
    fn plan_changed(&mut self, prune: bool) {
        self.invalid = validate(&self.plan)
            .into_iter()
            .filter(|i| i.level == Level::Error)
            .filter_map(|i| i.job)
            .collect();
        if prune {
            let ids: BTreeSet<&str> = self.plan.jobs.iter().map(|j| j.id.as_str()).collect();
            self.st.jobs.retain(|id, _| id == FILLER || ids.contains(id.as_str()));
            self.prune_hold();
        }
        // A Library job's rows are made when it starts.
        for job in self.plan.jobs.iter().filter(|j| j.kind == JobKind::Normal) {
            self.st.jobs.entry(job.id.clone()).or_default().align(&job.frames);
        }
        self.dirty = true;
    }

    /// A Start or Resume on a new night forgets the last night's aborts.
    fn roll_night(&mut self) {
        let tonight = night_of(self.now, self.cfg.utc_offset_min);
        if self.st.night == tonight {
            return;
        }
        self.st.night = tonight;
        self.st.consecutive_aborts = 0;
        for p in self.st.jobs.values_mut() {
            p.aborts = 0;
            p.cooldown_until = None;
            if p.status == JobStatus::Aborted {
                p.status = JobStatus::Idle;
            }
        }
        self.dirty = true;
    }

    fn start_job(&mut self, id: &str) {
        if self.ekos_guides_too(id) {
            return;
        }
        self.synth_start(id);
        self.set_run(RunState::Running, "", "");
        self.st.active = Some(id.to_string());
        if let Some(p) = self.st.jobs.get_mut(id) {
            p.status = JobStatus::Running;
        }
        self.dirty = true;
        self.log(LogLevel::Info, Some(id), None, "job_start", "job started");
        // Guiding left on by the last job: a job without a Track step (whose
        // goto stops it) would leave it guiding through its own pointing (a
        // wall or sky flat's slew) or unwatched (darks, the filler).
        let tracks = filler::job_in(&self.fill, &self.plan, id).is_some_and(|j| j.steps.iter().any(|s| s.kind == StepKind::Track));
        if !tracks {
            self.stop_guider();
        }
        // Whether the cap is closed, for the sky steps to open it: a job
        // under the sky waits for the answer (Ekos may have closed it for
        // the last darks); and after KStars came back, a job that stops
        // guiding or reads it waits for the module states.
        let (seq0, states) = (self.world.prop_seq, std::mem::take(&mut self.reentry));
        let job = filler::job_in(&self.fill, &self.plan, id);
        let sky = job.is_some_and(|j| j.frames.iter().any(|f| f.kind == FrameKind::Light || flats::is_sky_frame(f)));
        let guides = job.is_some_and(|j| j.steps.iter().any(|s| matches!(s.kind, StepKind::Track | StepKind::Align | StepKind::Guide)));
        let cap = job
            .and_then(|j| self.plan.rigs.iter().find(|r| r.profile == j.rig))
            .and_then(|r| r.cap.clone());
        if let Some(cap) = &cap {
            self.ks("device_property_get", json!({"device": cap, "property": "CAP_PARK"}));
        }
        let cap = cap.filter(|_| sky).map(|c| (c, seq0));
        let states = states && guides;
        self.active = Some(Active {
            job:     id.to_string(),
            step:    0,
            attempt: 1,
            policy:  Policy::default(),
            started: self.clock(),
            phase:   Phase::Delay { until: self.clock() },
            lost:    false,
        });
        let first = self.held_step(id);
        if cap.is_none() && !states {
            return self.start_step(first);
        }
        let until = self.clock() + PREPARE_MS;
        if let Some(a) = &mut self.active {
            a.step = first;
            a.phase = Phase::Prepare { first, cap, states, until };
        }
    }

    // ── Steps and their policy ─────────────────────────────────────────

    /// Run `f` on the active job with a step context; the notes it leaves
    /// become log lines.
    fn with_cx<R>(&mut self, f: impl FnOnce(&mut Cx, &mut Active) -> R) -> Option<R> {
        let clock = self.clock();
        let (r, job_id, step, sky) = {
            let a = self.active.as_mut()?;
            let job = filler::job_in(&self.fill, &self.plan, &a.job)?;
            let sky = job.frames.iter().any(|f| f.kind == FrameKind::Light || flats::is_sky_frame(f));
            let rig = self.plan.rigs.iter().find(|r| r.profile == job.rig);
            let prog = self.st.jobs.entry(a.job.clone()).or_default();
            let mut cx = Cx {
                now: clock,
                wall: self.now,
                world: &self.world,
                out: &mut self.out,
                job,
                rig,
                prog,
                esq_dir: &self.cfg.esq_dir,
                expect: &mut self.expect,
                notes: &mut self.notes,
                dirty: &mut self.dirty,
                good_batch: &mut self.good_batch,
                cap_closed: &mut self.cap_closed,
                guide_lost: self.guide_lost,
                user_stop: self.user_stop.is_some_and(|t| self.now - t <= USER_STOP_MS),
                rpc_seq: &mut self.rpc_seq,
            };
            let r = f(&mut cx, a);
            (r, a.job.clone(), a.step, sky)
        };
        for (level, code, text) in std::mem::take(&mut self.notes) {
            self.log(level, Some(&job_id), Some(step), code, text);
        }
        if std::mem::take(&mut self.cap_closed) {
            if let Some(cap) = self.active_job().and_then(|j| self.plan.rigs.iter().find(|r| r.profile == j.rig)).and_then(|r| r.cap.clone()) {
                self.world.mark_cap_closed(&cap);
            }
        }
        if std::mem::take(&mut self.good_batch) {
            self.recheck = true;
            // Only a job under the sky shows the rig works again: darks, a
            // Library job or the filler shoot under clouds too.
            if sky && self.st.consecutive_aborts != 0 {
                self.st.consecutive_aborts = 0;
                self.dirty = true;
            }
        }
        Some(r)
    }

    fn active_job(&self) -> Option<&Job> {
        let a = self.active.as_ref()?;
        filler::job_in(&self.fill, &self.plan, &a.job)
    }

    fn step_kind(&self) -> Option<StepKind> {
        let a = self.active.as_ref()?;
        self.active_job()?.steps.get(a.step).map(|s| s.kind.clone())
    }

    fn start_step(&mut self, idx: usize) {
        let Some(step) = self.active_job().and_then(|j| j.steps.get(idx)).cloned() else {
            return self.steps_over();
        };
        let job = self.active.as_ref().map(|a| a.job.clone());
        self.log(LogLevel::Info, job.as_deref(), Some(idx), "step", format!("step {}: {}", idx + 1, kind_name(&step.kind)));
        self.with_cx(|cx, a| {
            a.step = idx;
            a.attempt = 1;
            a.policy = step.effective_policy();
            a.started = cx.now;
            a.phase = Phase::Run(StepRun::start(&step.kind, cx));
        });
    }

    /// The same step again.
    fn retry_run(&mut self) {
        let Some(kind) = self.step_kind() else { return };
        self.with_cx(|cx, a| {
            a.started = cx.now;
            a.phase = Phase::Run(StepRun::start(&kind, cx));
        });
    }

    /// Drive the active step and the shutdown with an event or the clock.
    fn drive(&mut self, ev: Option<&Ev>) {
        self.follow_flip();
        self.drive_shutdown();
        // A park restored at boot is over (parked, no mount, expired).
        if self.shutdown.is_none() && self.reason_code == "restart_park" {
            self.set_run(RunState::Stopped, "", "");
        }
        let mut ev = ev;
        for _ in 0..16 {
            let Some((tag, res)) = self.poll(ev) else { return };
            ev = None;
            if res == Res::Pending {
                return;
            }
            self.settle(tag, res);
        }
    }

    fn poll(&mut self, ev: Option<&Ev>) -> Option<(Tag, Res)> {
        self.with_cx(|cx, a| match &mut a.phase {
            Phase::Run(run) => {
                let timeout = a.policy.timeout_s as i64 * 1000;
                let res = if timeout > 0 && cx.now - a.started >= timeout {
                    Fail::step("timeout", format!("no result in {} s", a.policy.timeout_s))
                } else {
                    run.on(cx, ev)
                };
                if matches!(res, Res::Fail(_)) {
                    run.abandon(cx);
                }
                (Tag::Run, res)
            }
            Phase::Delay { until } => (Tag::Delay, if cx.now >= *until { Res::Done } else { Res::Pending }),
            Phase::Prepare { cap, states, until, .. } => {
                let ready = cap.as_ref().is_none_or(|(c, seq)| cx.world.cap_since(c, *seq))
                    && (!*states || !cx.world.guide.is_empty());
                (Tag::Prepare, if ready || cx.now >= *until { Res::Done } else { Res::Pending })
            }
            Phase::Recover { run, until, .. } => {
                let res = if until.is_some_and(|t| cx.now >= t) {
                    Fail::step("timeout", "the recovery took too long")
                } else {
                    run.on(cx, ev)
                };
                if matches!(res, Res::Fail(_)) {
                    run.abandon(cx);
                }
                (Tag::Recover, res)
            }
            Phase::ParkWait { park, park_until, wait_ms, until } => {
                if let Some(p) = park {
                    if cx.now >= *park_until {
                        return (Tag::ParkWait, Fail::step("timeout", "the mount did not park"));
                    }
                    match p.on(cx, ev) {
                        Res::Done => {
                            *park = None;
                            *until = Some(cx.now + *wait_ms);
                            // Kept with the job: a KStars drop or a restart
                            // drops the phase, not the wait.
                            cx.prog.cooldown_until = Some(cx.wall + *wait_ms);
                            *cx.dirty = true;
                            (Tag::ParkWait, Res::Pending)
                        }
                        r => (Tag::ParkWait, r),
                    }
                } else if until.is_some_and(|t| cx.now >= t) {
                    (Tag::ParkWait, Res::Done)
                } else {
                    (Tag::ParkWait, Res::Pending)
                }
            }
        })
    }

    /// Fail the running attempt (or recovery) from outside the step.
    fn fail_active(&mut self, f: Fail) {
        let tag = self.with_cx(|cx, a| match &a.phase {
            Phase::Run(run) => {
                run.abandon(cx);
                Some(Tag::Run)
            }
            Phase::Recover { run, .. } => {
                run.abandon(cx);
                Some(Tag::Recover)
            }
            _ => None,
        }).flatten();
        if let Some(tag) = tag {
            self.settle(tag, Res::Fail(f));
        }
    }

    fn settle(&mut self, tag: Tag, res: Res) {
        match (tag, res) {
            (_, Res::Pending) => {}
            (_, Res::Pause(code, reason)) => self.pause(code, &reason, LogLevel::Warn),
            (_, Res::Condition(code, text)) => {
                let job = self.active.as_ref().map(|a| a.job.clone());
                self.log(LogLevel::Info, job.as_deref(), None, code, text);
                self.deactivate(JobStatus::Idle, true);
            }
            (Tag::Run, Res::Done) => self.step_done(false),
            (Tag::Run, Res::Fail(f)) => self.step_failed(f),
            (Tag::Delay, _) => self.next_recovery(0),
            (Tag::Prepare, _) => {
                if let Some(Phase::Prepare { first, .. }) = self.active.as_ref().map(|a| &a.phase) {
                    let first = *first;
                    self.start_step(first);
                }
            }
            (Tag::Recover, Res::Done) => {
                let idx = match &self.active.as_ref().map(|a| &a.phase) {
                    Some(Phase::Recover { idx, .. }) => *idx,
                    _ => return,
                };
                self.next_recovery(idx + 1);
            }
            (Tag::Recover, Res::Fail(f)) => {
                let text = format!("recovery failed: {}", f.text);
                self.step_failed(Fail { class: Class::Step, code: "recovery_failed", text });
            }
            (Tag::ParkWait, Res::Done) => {
                let job = self.active.as_ref().map(|a| a.job.clone());
                self.log(LogLevel::Info, job.as_deref(), None, "rerun", "running the job again from its first step");
                self.start_step(0);
            }
            (Tag::ParkWait, Res::Fail(f)) => self.safe_park("park_failed", &format!("parking failed: {}", f.text)),
        }
    }

    fn step_done(&mut self, skipped: bool) {
        let Some(a) = &self.active else { return };
        let (job, step) = (a.job.clone(), a.step);
        if !skipped {
            self.log(LogLevel::Info, Some(&job), Some(step), "step_done", format!("step {} done", step + 1));
        }
        self.start_step(step + 1);
    }

    /// The last step is over.
    fn steps_over(&mut self) {
        let Some(job) = self.active_job().cloned() else { return };
        let complete = self.st.jobs.get(&job.id).is_some_and(|p| p.complete(&job.frames));
        if complete {
            self.log(LogLevel::Info, Some(&job.id), None, "job_done", "job done");
            self.deactivate(JobStatus::Done, true);
        } else {
            let f = Fail { class: Class::Step, code: "frames_left", text: "the steps ended with frames left".into() };
            self.abort_job(LEFT_COOLDOWN_MIN, f);
        }
    }

    fn step_failed(&mut self, f: Fail) {
        let Some(a) = &self.active else { return };
        let (job, step, attempt, policy) = (a.job.clone(), a.step, a.attempt, a.policy.clone());
        // A configuration failure is no stop of the user's, whenever it comes.
        if f.class != Class::Config && self.user_stop.is_some_and(|t| self.now - t <= USER_STOP_MS) {
            return self.pause("browser_stop", "stopped from a browser", LogLevel::Warn);
        }
        if f.class == Class::Config {
            self.log(LogLevel::Error, Some(&job), Some(step), f.code, f.text.clone());
            self.stop_capture();
            if let Some(p) = self.st.jobs.get_mut(&job) {
                p.last_error = Some(ErrInfo { class: f.class.name().into(), code: f.code.into(), text: f.text, t: self.now });
            }
            return self.deactivate(JobStatus::Error, true);
        }
        let of = policy.retries as u32 + 1;
        self.log(LogLevel::Warn, Some(&job), Some(step), f.code, format!("{} (attempt {attempt}/{of})", f.text));
        if attempt <= policy.retries {
            let delay = policy.retry_delay_s as i64 * if policy.backoff { attempt as i64 } else { 1 } * 1000;
            let until = self.clock() + delay;
            if let Some(a) = &mut self.active {
                a.attempt += 1;
                a.lost = f.code == "guide_lost";
                a.phase = Phase::Delay { until };
            }
            return;
        }
        match policy.on_fail {
            OnFail::Continue => {
                self.log(LogLevel::Warn, Some(&job), Some(step), "step_skipped", format!("step {} skipped", step + 1));
                self.step_done(true);
            }
            OnFail::AbortJob { cooldown_min } => self.abort_job(cooldown_min, f),
            OnFail::ParkAndWait { min } => {
                self.stop_capture();
                if !self.count_abort(&f) {
                    return;
                }
                // Aborted too often: not again tonight.
                if self.st.jobs.get(&job).is_some_and(|p| p.status == JobStatus::Aborted) {
                    return self.deactivate(JobStatus::Aborted, true);
                }
                self.log(LogLevel::Warn, Some(&job), Some(step), "park_and_wait", format!("parking, then again in {min} min"));
                let park_ms = Policy::default_for(&StepKind::Park).timeout_s as i64 * 1000;
                let wait_ms = min as i64 * 60_000;
                self.with_cx(|cx, a| {
                    cx.prog.cooldown_until = Some(cx.wall + wait_ms);
                    *cx.dirty = true;
                    a.phase = Phase::ParkWait { park: Some(MountRun::start(true, cx)), park_until: cx.now + park_ms, wait_ms, until: None };
                });
            }
            OnFail::Stop => {
                if let Some(p) = self.st.jobs.get_mut(&job) {
                    p.last_error = Some(ErrInfo { class: f.class.name().into(), code: f.code.into(), text: f.text.clone(), t: self.now });
                }
                self.safe_park("step_failed", &format!("{job}: {}", f.text));
            }
        }
    }

    /// Before the retry `attempt`, the recovery entries from `idx` on; none
    /// left starts the step again.
    fn next_recovery(&mut self, idx: usize) {
        let Some(a) = &self.active else { return };
        let last_retry = a.attempt as u32 == a.policy.retries as u32 + 1;
        let guide_step = self.step_kind() == Some(StepKind::Guide);
        // A capture that lost its guiding runs `on_guide_lost`; on a Guide
        // step a Guide recovery only comes before the last retry.
        let list: Vec<Recovery> = if a.lost {
            a.policy.on_guide_lost.clone()
        } else {
            a.policy.recovery.iter()
                .filter(|r| !(guide_step && matches!(r, Recovery::Guide { .. }) && !last_retry))
                .cloned()
                .collect()
        };
        let Some(r) = list.get(idx).cloned() else { return self.retry_run() };
        let (job, step) = (a.job.clone(), a.step);
        self.log(LogLevel::Info, Some(&job), Some(step), "recovery", format!("recovery: {}", recovery_name(&r)));
        let timeout = Policy::default_for(&recovery_kind(&r)).timeout_s as i64 * 1000;
        self.with_cx(|cx, a| {
            let run = StepRun::recovery(&r, cx);
            let until = (timeout > 0).then_some(cx.now + timeout);
            a.phase = Phase::Recover { idx, list, run, until };
        });
    }

    /// Count an abort; `false` when it ended the run (too many in a row).
    fn count_abort(&mut self, f: &Fail) -> bool {
        let Some(id) = self.active.as_ref().map(|a| a.job.clone()) else { return false };
        self.count_abort_of(id, f)
    }

    /// `count_abort` for job `id`, active or not.
    fn count_abort_of(&mut self, id: String, f: &Fail) -> bool {
        let max = self.plan.settings.max_aborts_per_job;
        let p = self.st.jobs.entry(id.clone()).or_default();
        p.aborts += 1;
        p.last_error = Some(ErrInfo { class: f.class.name().into(), code: f.code.into(), text: f.text.clone(), t: self.now });
        let gone = p.aborts >= max;
        if gone {
            p.status = JobStatus::Aborted;
        }
        self.st.consecutive_aborts += 1;
        self.dirty = true;
        if gone {
            self.log(LogLevel::Warn, Some(&id), None, "job_aborted", format!("aborted {max} times: not tonight any more"));
        }
        let streak = self.st.consecutive_aborts;
        if streak >= self.plan.settings.max_consecutive_aborts {
            self.safe_park("abort_streak", &format!("{streak} job aborts in a row"));
            return false;
        }
        true
    }

    fn abort_job(&mut self, cooldown_min: u32, f: Fail) {
        self.stop_capture();
        let id = self.active.as_ref().map(|a| a.job.clone());
        if !self.count_abort(&f) {
            return;
        }
        let Some(id) = id else { return };
        let until = self.now + cooldown_min as i64 * 60_000;
        let aborted = self.st.jobs.get(&id).is_some_and(|p| p.status == JobStatus::Aborted);
        if !aborted {
            if let Some(p) = self.st.jobs.get_mut(&id) {
                p.cooldown_until = Some(until);
            }
            self.log(LogLevel::Warn, Some(&id), None, "job_cooldown", format!("job aborted: {}; again in {cooldown_min} min", f.text));
        }
        self.deactivate(if aborted { JobStatus::Aborted } else { JobStatus::Idle }, true);
    }

    /// Drop the active job, leaving it `status`; `forget` also drops it as
    /// the job to resume.
    fn deactivate(&mut self, status: JobStatus, forget: bool) {
        if self.link_ok {
            self.with_cx(|cx, a| match &a.phase {
                Phase::Run(run) | Phase::Recover { run, .. } => run.abandon(cx),
                _ => {}
            });
        }
        if let Some(a) = self.active.take() {
            if let Some(p) = self.st.jobs.get_mut(&a.job) {
                p.status = status;
            }
            self.synth_over(&a.job, status);
        }
        if forget {
            self.st.active = None;
        }
        self.dirty = true;
    }

    fn stop_capture(&mut self) {
        if self.world.capture_busy() {
            self.stop_module("capture", "capture_stop");
        }
    }

    /// Send a module's stop, unless one went out moments ago, and own the
    /// `Aborted` / `Idle` it brings.
    fn stop_module(&mut self, module: &'static str, ty: &str) {
        let clock = self.clock();
        if !self.world.attached || self.expect.get(module).is_some_and(|t| clock <= *t) {
            return;
        }
        self.ks(ty, json!({}));
        self.expect.insert(module, clock + steps::EXPECT_STOP_MS);
    }

    /// Stop everything the run may have left going on the sky: capture,
    /// align, focus and guiding (Ekos' and junos-guider's).
    fn stop_all(&mut self) {
        self.stop_capture();
        self.stop_guider();
        if self.world.align_busy() {
            self.stop_module("align", "align_stop");
        }
        if self.world.focus_busy() {
            self.stop_module("focus", "focus_stop");
        }
        if self.world.guide_busy() {
            self.stop_module("guide", "guide_stop");
        }
    }

    fn pause(&mut self, code: &'static str, reason: &str, level: LogLevel) {
        if self.active.is_some() {
            self.stop_capture();
        }
        self.deactivate(JobStatus::Idle, false);
        self.set_run(RunState::Paused, code, reason);
        self.st.intent = Intent::Paused;
        self.log(level, None, None, "paused", format!("run paused: {reason}"));
    }

    fn safe_park(&mut self, code: &'static str, reason: &str) {
        self.log(LogLevel::Critical, None, None, "safe_park", format!("safe park: {reason}"));
        self.deactivate(JobStatus::Idle, true);
        self.stop_all();
        self.susp = None;
        self.set_run(RunState::SafeParked, code, reason);
        self.st.intent = Intent::Stopped;
        self.shutdown = Some(Shutdown { sent: None, probed: false, wait: None });
        self.drive_shutdown();
    }

    /// The end of the run: the mount parks with `park_at_end`.
    fn end_run(&mut self, code: &'static str, reason: &str) {
        self.log(LogLevel::Info, None, None, "run_end", format!("run over: {reason}"));
        self.set_run(RunState::Stopped, code, reason);
        self.st.intent = Intent::Stopped;
        self.st.active = None;
        if self.plan.settings.park_at_end && !matches!(self.world.mount_state(), "" | "Parked") {
            self.shutdown = Some(Shutdown { sent: None, probed: false, wait: None });
            self.drive_shutdown();
        }
    }

    /// Park the mount: `mount_park` again every 2 min until it says Parked;
    /// a rig whose mount never reports is left alone.
    fn drive_shutdown(&mut self) {
        let Some(sd) = &mut self.shutdown else { return };
        if sd.wait.is_some() && night_of(self.now, self.cfg.utc_offset_min) != self.st.night {
            self.shutdown = None;
            return self.log(LogLevel::Info, None, None, "restart_park_dropped", "the night is over: the park restored at the restart is dropped");
        }
        if !self.link_ok {
            return;
        }
        let state = self.world.mount_state().to_string();
        if state == "Parked" {
            self.shutdown = None;
            return self.log(LogLevel::Info, None, None, "parked", "mount parked");
        }
        match sd.sent {
            Some(t) if state.is_empty() && sd.probed && self.now - t >= 20_000 => {
                self.shutdown = None;
                self.log(LogLevel::Warn, None, None, "no_mount", "no mount status: nothing parked");
            }
            Some(t) if !sd.probed && self.now - t >= 10_000 => {
                sd.probed = true;
                self.ks("get_states", json!({}));
            }
            Some(t) if self.now - t >= PARK_RETRY_MS => {
                sd.sent = Some(self.now);
                sd.probed = false;
                self.ks("mount_park", json!({}));
                self.log(LogLevel::Critical, None, None, "park_retry", format!("mount not parked ({state}): parking again"));
            }
            Some(_) => {}
            None if state.is_empty() && sd.wait.is_some_and(|t| self.now < t) => {}
            None => {
                sd.sent = Some(self.now);
                sd.wait = None;
                self.ks("mount_park", json!({}));
            }
        }
    }

    // ── Dialogs ────────────────────────────────────────────────────────

    /// KStars' message boxes. Their title, text and buttons come translated
    /// (`KSMessageBox::createMessageObject` sends `i18n` strings), so the two
    /// a dark batch meets are told apart by their shape: the shutter question
    /// is a `questionYesNo` (icon 4, Question) naming the camera, the cover
    /// prompt a `warningContinueCancel` (icon 2, Warning), both with their
    /// two buttons in that order (capturedeviceadaptor.cpp:648, 827). The
    /// shutter is answered from `rig.camera_has_shutter`; "Continue" goes
    /// only to a rig that covers the scope itself (a cap, or a shutter).
    /// Any other question during a capture, or one the rig can't answer,
    /// blocks Capture: the run pauses with an alert for the user, who
    /// answers it in KStars and resumes.
    fn on_dialog(&mut self, p: &Value) {
        let title = p["title"].as_str().unwrap_or("").to_string();
        let message = p["message"].as_str().unwrap_or("").to_string();
        if title.is_empty() && message.is_empty() {
            self.dialog = None;
            return;
        }
        let key = format!("{title}\n{message}");
        if self.dialog.as_deref() == Some(key.as_str()) {
            return;
        }
        self.dialog = Some(key);
        let buttons: Vec<String> = p["buttons"].as_array()
            .map(|a| a.iter().filter_map(Value::as_str).map(|b| b.replace('&', "")).collect())
            .unwrap_or_default();
        let icon = p["icon"].as_i64().unwrap_or(-1);
        let batch = match self.active.as_ref().map(|a| &a.phase) {
            Some(Phase::Run(StepRun::Capture(c))) => Some(c.batch()),
            _ => None,
        };
        let rig = self.active_job().and_then(|j| self.plan.rigs.iter().find(|r| r.profile == j.rig));
        let dark = batch.flatten()
            .and_then(|b| self.active_job().and_then(|j| j.frames.get(b.row)))
            .is_some_and(|f| matches!(f.kind, FrameKind::Dark | FrameKind::Bias));
        let two = buttons.len() == 2;
        let camera = rig.map(|r| r.camera.as_str()).filter(|c| !c.is_empty());
        let shutter_q = dark && two && icon == 4
            && (title == "Dark Exposure" || camera.is_some_and(|c| message.contains(c)));
        let cover_q = dark && two && icon == 2;
        let shutter = rig.and_then(|r| r.camera_has_shutter);
        let covered = rig.is_some_and(|r| r.cap.is_some() || r.camera_has_shutter == Some(true));
        let answer = match () {
            _ if shutter_q => shutter.map(|s| if s { 0 } else { 1 }),
            _ if cover_q && covered => Some(0),
            _ => None,
        };
        if let Some(i) = answer {
            let b = buttons[i].clone();
            self.ks("dialog_get_response", json!({"button": b}));
            self.log(LogLevel::Info, None, None, "dialog", format!("answered \"{b}\" to KStars: {message}"));
            return;
        }
        self.log(LogLevel::Warn, None, None, "dialog", format!("KStars asks: {title}: {message}"));
        // A question waits for its answer, and Capture with it.
        if batch.is_some() && buttons.len() >= 2 {
            self.pause("dialog", "KStars asks a question", LogLevel::Warn);
        }
    }

    // ── Output ─────────────────────────────────────────────────────────

    fn ks(&mut self, ty: &str, payload: Value) {
        self.out.push(Out::Ks(json!({"type": ty, "payload": payload}).to_string()));
    }

    fn publish(&mut self, ty: &str, payload: Value) {
        self.out.push(Out::Publish { text: json!({"type": ty, "payload": payload}).to_string() });
    }

    fn set_run(&mut self, run: RunState, code: &'static str, reason: &str) {
        if self.run != run || self.reason != reason {
            self.force_pub = true;
        }
        self.run = run;
        self.reason_code = code;
        self.reason = reason.to_string();
        self.dirty = true;
    }

    fn log(&mut self, level: LogLevel, job: Option<&str>, step: Option<usize>, code: &str, text: impl Into<String>) {
        let text = text.into();
        if level >= LogLevel::Warn {
            let id = self.st.next_alert;
            self.st.next_alert += 1;
            self.st.alerts.push(Alert { id, level, text: text.clone(), t: self.now, acked: false });
            while self.st.alerts.len() > ALERT_CAP {
                let i = self.st.alerts.iter().position(|a| a.acked).unwrap_or(0);
                self.st.alerts.remove(i);
            }
            self.force_pub = true;
        }
        let line = LogLine { t: self.now, level, job: job.map(str::to_string), step, code: code.to_string(), text };
        self.fresh.push(line.clone());
        self.st.log.push_back(line);
        while self.st.log.len() > LOG_CAP {
            self.st.log.pop_front();
        }
        self.log_pub = true;
        self.dirty = true;
    }

    /// The `junos_sched_state` payload.
    pub fn state_json(&self) -> Value {
        // Deadlines are on the step clock; the browsers want real time.
        let behind = self.now - self.clock();
        let active = self.active.as_ref().map(|a| {
            let kind = self.step_kind();
            // (deadline, detail code, KStars status or recovery kind, recovering)
            let (deadline, (detail, status), recovering) = match &a.phase {
                Phase::Run(run) => {
                    let timeout = (a.policy.timeout_s > 0).then(|| a.started + a.policy.timeout_s as i64 * 1000);
                    (run.until().or(timeout), run.detail(&self.world), false)
                }
                Phase::Delay { until } => (Some(*until), ("retry_wait", String::new()), false),
                Phase::Prepare { until, .. } => (Some(*until), ("preparing", String::new()), false),
                Phase::Recover { list, idx, run, until } => {
                    (run.until().or(*until), ("recovery", recovery_name(&list[*idx])), true)
                }
                Phase::ParkWait { park, until, .. } => {
                    (*until, (if park.is_some() { "parking" } else { "park_wait" }, String::new()), false)
                }
            };
            json!({
                "job": a.job, "step": a.step, "kind": kind.as_ref().map(kind_name),
                "attempt": a.attempt, "of": a.policy.retries as u32 + 1,
                "deadline": deadline.map(|d| d + behind), "detail": detail, "status": status, "recovering": recovering,
            })
        });
        // KStars' counts are shown once this batch sent its own.
        let batch = self.active.as_ref().and_then(|a| match &a.phase {
            Phase::Run(run) => run.batch(),
            _ => None,
        }).map(|b| json!({
            "row": b.row, "planned": b.planned, "seqv": b.seqv, "expv": self.world.expv.filter(|_| b.exposing),
        }));
        let jobs: Vec<Value> = self.plan.jobs.iter().map(|job| {
            // A running Library job's rows are the ones it shoots.
            let job = filler::job_in(&self.fill, &self.plan, &job.id).unwrap_or(job);
            let mut p = self.st.jobs.get(&job.id).cloned().unwrap_or_default();
            p.align(&job.frames);
            let running = self.active.as_ref().is_some_and(|a| a.job == job.id);
            let skipped = p.last_error.as_ref().is_some_and(|e| e.code == "skipped");
            json!({
                "id": job.id, "status": p.status, "done": p.done,
                "total": job.frames.iter().map(|f| f.count).collect::<Vec<_>>(),
                "aborts": p.aborts, "cooldown_until": p.cooldown_until, "last_error": p.last_error,
                "skipped": skipped, "why_not": if running { None } else { self.why_not(job) },
            })
        }).collect();
        // The dark filler off for tonight (skipped, aborted, its frames gone
        // astray): `unskip` puts it back.
        let filler_off = self.plan.settings.filler.is_some()
            && (self.filler_off() || self.st.jobs.get(FILLER).is_some_and(|p| p.status == JobStatus::Aborted));
        let sun_alt = self.world.site.map(|(lat, lon)| {
            let jd = self.now as f64 / 86_400_000.0 + 2_440_587.5;
            (twilight::sun_alt(jd, lat, lon) * 10.0).round() / 10.0
        });
        json!({
            "run": self.run, "reason": self.reason, "reason_code": self.reason_code,
            "links": {"kstars": self.world.attached, "online": self.world.online, "guider": self.world.guider},
            "active": active, "batch": batch, "jobs": jobs, "filler_off": filler_off, "sun_alt": sun_alt,
            "alerts": self.st.alerts, "rev": self.plan.rev,
        })
    }

    /// Persist and publish what changed.
    fn flush(&mut self) {
        if self.st.parking != self.shutdown.is_some() {
            self.st.parking = self.shutdown.is_some();
            self.dirty = true;
        }
        if std::mem::take(&mut self.plan_dirty) {
            let json = serde_json::to_string(&self.plan).unwrap_or_default();
            self.out.push(Out::Persist { file: PersistFile::Plan, json });
        }
        if std::mem::take(&mut self.plan_pub) {
            let plan = serde_json::to_value(&self.plan).unwrap_or(Value::Null);
            self.publish("junos_sched_plan", json!({"plan": plan}));
        }
        if std::mem::take(&mut self.dirty) {
            let json = serde_json::to_string(&self.st).unwrap_or_default();
            self.out.push(Out::Persist { file: PersistFile::State, json });
        }
        if std::mem::take(&mut self.log_pub) {
            let lines = serde_json::to_value(&self.st.log).unwrap_or(Value::Null);
            self.publish("junos_sched_log", json!({"lines": lines}));
        }
        for r in std::mem::take(&mut self.replies) {
            self.publish("junos_sched_reply", r);
        }
        let state = json!({"type": "junos_sched_state", "payload": self.state_json()}).to_string();
        if state != self.last_state && (self.force_pub || self.now - self.last_pub >= 1000) {
            self.out.push(Out::Publish { text: state.clone() });
            self.last_state = state;
            self.last_pub = self.now;
            self.force_pub = false;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tag {
    Run,
    Delay,
    Prepare,
    Recover,
    ParkWait,
}

fn kind_name(k: &StepKind) -> String {
    serde_json::to_value(k).ok().and_then(|v| v["type"].as_str().map(str::to_string)).unwrap_or_default()
}

/// The step a recovery runs as (its default policy's timeout).
fn recovery_kind(r: &Recovery) -> StepKind {
    match r {
        Recovery::Track => StepKind::Track,
        Recovery::Align => StepKind::Align,
        Recovery::Focus => StepKind::Focus,
        Recovery::Guide { .. } => StepKind::Guide,
        Recovery::Wait { s } => StepKind::Wait { s: *s },
    }
}

fn recovery_name(r: &Recovery) -> String {
    serde_json::to_value(r).ok().and_then(|v| v["type"].as_str().map(str::to_string)).unwrap_or_default()
}
