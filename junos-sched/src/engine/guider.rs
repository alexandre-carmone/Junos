//! Guiding with junos-guider directly (`Guider::Junos` rigs): the Guide
//! step over the daemon's JSON-RPC (`Out::GuiderRpc`, answered by
//! `Ev::GuiderReply`), and the engine's own stops of it.
//!
//! What it relies on in junos-guider (PHD2's event server, verified in
//! `junos-guider/src/server/{methods,rpc,events}.rs`, `engine/control.rs`):
//! - `guide {settle: {pixels, time, timeout}, recalibrate}` answers `0` at
//!   once; the outcome is the later `SettleDone {Status, Error?}` (Status 1
//!   only with an error text). It loops, selects a star and calibrates by
//!   itself first.
//! - It is refused (code 1) with "all equipment must be connected first"
//!   (`set_connected {connected:true}` connects the gear; it answers when
//!   the gear is up, up to 3 min with INDI) and with "Cannot initiate guide
//!   while … is in progress" (`stop_capture` ends the guide or dither under
//!   way, with a `SettleDone` "Stopped capturing"). `stop_capture` answers
//!   `0` at once, but with an exposure out the guide or dither stays in
//!   progress until that frame is back (`engine/control.rs`
//!   `stop_capturing`): the step waits for the app state `Stopped`.
//! - `CalibrationFailed` leaves PHD2's controller waiting with no
//!   `SettleDone` until a stop: the step sends `stop_capture` on leaving.
//! - The relay answers `-32603` at once while the daemon is away.
//!
//! Each `stop_capture` the engine sends makes the `GuidingStopped` it
//! brings its own for 15 s (`expect["guider"]`).
//!
//! A junos rig's job refuses to start while Ekos' Guide module is busy
//! (`ekos_guide_active`): Ekos may be driving the same daemon (CLAUDE.md
//! pitfall 22) and would fight the scheduler's calls. Its link to the
//! daemon can't be seen: KStars never sends `Connected` / `Disconnected`
//! over Ekos Live (`Guide::setStatus` skips them, guide.cpp:2179), and an
//! idle Guide module exists for any camera or mount.
//!
//! Also here: the Capture step's part with junos-guider (`JunosCap`), and
//! the job left waiting while the daemon is away (`Engine::guider_hold`).

use serde_json::{json, Value};

use super::persist::{ErrInfo, JobStatus, LogLevel};
use super::steps::{Class, Cx, Fail, Res, EXPECT_STOP_MS};
use super::world::{Ev, World};
use super::{Engine, Out, RunState, LEFT_COOLDOWN_MIN};
use crate::model::{FrameKind, Guider, Job, Recovery, Rig, Settle, StepKind};

/// `set_connected` may take this long (the INDI gear).
const CONNECT_MS: i64 = 180_000;
/// Past the settle timeout, a guide's `SettleDone` may take this long
/// (star selection, calibration).
const GUIDE_MARGIN_MS: i64 = 600_000;

/// The rig guides with junos-guider.
pub fn junos(rig: Option<&Rig>) -> bool {
    matches!(rig.map(|r| &r.guider), Some(Guider::Junos { .. }))
}

/// The rig's settle parameters (the default ones for an Ekos rig).
fn settle_of(rig: Option<&Rig>) -> Settle {
    match rig.map(|r| &r.guider) {
        Some(Guider::Junos { settle, .. }) => settle.clone(),
        _ => Settle::default(),
    }
}

pub fn settle_json(s: &Settle) -> Value {
    json!({"pixels": s.pixels, "time": s.time, "timeout": s.timeout})
}

/// junos-guider is doing something a stop would end.
pub fn guider_busy(w: &World) -> bool {
    w.guider && !matches!(w.guider_app.as_str(), "" | "Stopped")
}

/// Ekos' Guide module is driving a guider: one of `guideStates`' active
/// states (ekos.h). Idle, Aborted, the connection states and the error /
/// success notes are not.
pub fn ekos_guide_active(w: &World) -> bool {
    matches!(w.guide.as_str(),
        "Capturing" | "Looping" | "Subtracting" | "Subframing" | "Selecting star" | "Calibrating" | "Calibrated"
        | "Guiding" | "Suspended" | "Reacquiring" | "Dithering" | "Manual Dithering" | "Settling")
}

/// The job is guided by junos-guider: its rig is a junos one and it has a
/// Guide step.
pub fn junos_guided(job: &Job, rig: Option<&Rig>) -> bool {
    junos(rig) && job.steps.iter().any(|s| s.kind == StepKind::Guide)
}

impl Cx<'_> {
    /// A junos-guider call; its id.
    pub fn rpc(&mut self, method: &str, params: Value) -> String {
        *self.rpc_seq += 1;
        let id = format!("s{}", self.rpc_seq);
        self.out.push(Out::GuiderRpc { id: id.clone(), method: method.into(), params });
        id
    }

    /// Stop junos-guider (`stop_capture`) and own the `GuidingStopped`.
    pub fn stop_guider(&mut self) {
        self.rpc("stop_capture", json!({}));
        self.expect.insert("guider", self.now + EXPECT_STOP_MS);
    }

    /// Stop guiding before the mount moves: junos-guider's for a junos rig,
    /// Ekos' otherwise.
    pub fn stop_guiding(&mut self) {
        if junos(self.rig) {
            if guider_busy(self.world) {
                self.stop_guider();
            }
        } else if self.world.guide_busy() {
            self.stop("guide", "guide_stop");
        }
    }
}

/// The reply to call `id`, if `ev` is it: `Ok(result)` or `Err((code,
/// message))`.
fn reply_to(ev: Option<&Ev>, id: &str) -> Option<Result<Value, (i64, String)>> {
    match ev {
        Some(Ev::GuiderReply { id: got, result, error }) if got == id => Some(match error {
            Some(e) => Err((e["code"].as_i64().unwrap_or(0), e["message"].as_str().unwrap_or("").to_string())),
            None => Ok(result.clone().unwrap_or(Value::Null)),
        }),
        _ => None,
    }
}

/// The `-32603` the relay answers while the daemon is away.
fn link_failure(message: &str) -> Res {
    Fail::step("guider_link", format!("junos-guider: {message}"))
}

enum Phase {
    /// The daemon is away: the engine holds the job until it is back.
    Away,
    /// `guide` sent.
    Calling { id: String },
    /// `set_connected` sent, then `guide` again.
    Connecting { id: String, until: i64 },
    /// `stop_capture` sent, then `guide` again.
    Stopping { id: String },
    /// `stop_capture` answered: `guide` again once the daemon says
    /// `Stopped` (`until` at most).
    Draining { until: i64 },
    /// `guide` accepted: waiting for `SettleDone`.
    Settling,
}

/// Start guiding with junos-guider: `guide`, done on a good `SettleDone`.
/// `recal` asks for a new calibration.
pub struct JunosGuideRun {
    recal:     bool,
    settle:    Settle,
    phase:     Phase,
    connected: bool,
    stopped:   bool,
    until:     i64,
}

impl JunosGuideRun {
    pub fn start(cx: &mut Cx, recal: bool) -> JunosGuideRun {
        let settle = settle_of(cx.rig);
        let until = cx.now + settle.timeout as i64 * 1000 + GUIDE_MARGIN_MS;
        let mut run = JunosGuideRun { recal, settle, phase: Phase::Away, connected: false, stopped: false, until };
        if cx.world.guider {
            run.guide(cx);
        }
        run
    }

    fn guide(&mut self, cx: &mut Cx) {
        let id = cx.rpc("guide", json!({"settle": settle_json(&self.settle), "recalibrate": self.recal}));
        self.phase = Phase::Calling { id };
    }

    pub fn on(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> Res {
        if cx.now >= self.until {
            return Fail::step("timeout", "junos-guider did not settle");
        }
        match &self.phase {
            Phase::Away => {
                if cx.world.guider {
                    self.guide(cx);
                }
            }
            Phase::Calling { id } => match reply_to(ev, id) {
                Some(Ok(_)) => self.phase = Phase::Settling,
                Some(Err((-32603, m))) => return link_failure(&m),
                Some(Err((_, m))) if m.contains("must be connected") && !self.connected => {
                    self.connected = true;
                    cx.note(LogLevel::Info, "guider_connect", "connecting junos-guider's gear");
                    let id = cx.rpc("set_connected", json!({"connected": true}));
                    self.phase = Phase::Connecting { id, until: cx.now + CONNECT_MS };
                }
                Some(Err((_, m))) if m.contains("in progress") && !self.stopped => {
                    self.stopped = true;
                    cx.note(LogLevel::Info, "guider_busy", format!("junos-guider: {m}: stopping it first"));
                    let id = cx.rpc("stop_capture", json!({}));
                    cx.expect.insert("guider", cx.now + EXPECT_STOP_MS);
                    self.phase = Phase::Stopping { id };
                }
                Some(Err((_, m))) => return Fail::step("guide_refused", format!("junos-guider refused to guide: {m}")),
                None => {}
            },
            Phase::Connecting { id, until } => match reply_to(ev, id) {
                Some(Ok(_)) => self.guide(cx),
                Some(Err((-32603, m))) => return link_failure(&m),
                Some(Err((_, m))) => return Fail::step("guider_connect", format!("junos-guider could not connect its gear: {m}")),
                None if cx.now >= *until => return Fail::step("guider_connect", "junos-guider's gear did not connect in 3 minutes"),
                None => {}
            },
            Phase::Stopping { id } => match reply_to(ev, id) {
                Some(Err((-32603, m))) => return link_failure(&m),
                Some(_) if !guider_busy(cx.world) => self.guide(cx),
                Some(_) => self.phase = Phase::Draining { until: cx.now + EXPECT_STOP_MS },
                None => {}
            },
            Phase::Draining { until } => {
                if !guider_busy(cx.world) || cx.now >= *until {
                    self.guide(cx);
                }
            }
            Phase::Settling => match ev {
                Some(Ev::GuiderEvent { name, payload }) if name == "SettleDone" => {
                    return if payload["Status"].as_i64() == Some(0) {
                        Res::Done
                    } else {
                        let e = payload["Error"].as_str().unwrap_or("settling failed");
                        Fail::step("settle_failed", format!("junos-guider: {e}"))
                    };
                }
                Some(Ev::GuiderEvent { name, payload }) if name == "CalibrationFailed" => {
                    let r = payload["Reason"].as_str().unwrap_or("calibration failed");
                    return Fail::step("calibration_failed", format!("junos-guider calibration failed: {r}"));
                }
                _ => {}
            },
        }
        Res::Pending
    }

    /// Leaving before a good settle: stop the guide under way (a failed
    /// calibration waits for it).
    pub fn abandon(&self, cx: &mut Cx) {
        if cx.world.guider && !matches!(self.phase, Phase::Away) {
            cx.stop_guider();
        }
    }

    pub fn detail(&self, w: &World) -> (&'static str, String) {
        match self.phase {
            Phase::Away => ("guider_away", String::new()),
            Phase::Connecting { .. } => ("guider_connecting", String::new()),
            Phase::Stopping { .. } | Phase::Draining { .. } => ("guider_stopping", String::new()),
            Phase::Calling { .. } | Phase::Settling => ("guide", w.guider_app.clone()),
        }
    }
}

// ── Capture with junos-guider ─────────────────────────────────────────

/// Not guiding this long during a light batch is a lost guiding.
const NOT_GUIDING_MS: i64 = 30_000;
/// Past the settle timeout, a dither's `SettleDone` may take this long.
const DITHER_MARGIN_MS: i64 = 30_000;
/// Dithers failing in a row before guiding starts again.
const DITHER_FAILS: u8 = 3;

enum CapPhase {
    Idle,
    /// `dither` sent; `accepted` once it answered `0`.
    Dither { id: String, accepted: bool, until: i64 },
    /// Guiding again, inline.
    Reguide(JunosGuideRun),
}

/// What a Capture step of a job guided by junos-guider adds (capture.rs):
/// Ekos neither dithers nor watches the guiding there, so it is done here.
/// - Between light batches, `dither {amount, raOnly, settle}` and its
///   `SettleDone`; a failed dither is a warning, three in a row start
///   guiding again inline.
/// - During a light batch, guiding lost — an unexpected `GuidingStopped`,
///   or not guiding (`StarLost`, an app state other than Guiding) for 30 s
///   — fails the batch `guide_lost`, which runs the policy's
///   `on_guide_lost` before the retry, as with Ekos. A stop or a pause from a
///   browser's guide tab (the relay's `Input::UserStop`) pauses the run.
/// - A meridian flip (Ekos' own, unguided): status 4 (running) stops
///   junos-guider, 5 (completed) stops Capture, guides again and reloads
///   the frames left.
pub struct JunosCap {
    phase:        CapPhase,
    fails:        u8,
    lost_since:   Option<i64>,
    flip_stopped: bool,
}

impl JunosCap {
    pub fn new(cx: &Cx) -> Option<JunosCap> {
        junos_guided(cx.job, cx.rig).then_some(JunosCap { phase: CapPhase::Idle, fails: 0, lost_since: None, flip_stopped: false })
    }

    /// A light batch is over: dither when the next batch is a light one
    /// too; `true` when it does (`on` until done).
    pub fn between(&mut self, cx: &mut Cx) -> bool {
        self.lost_since = None;
        let frames = &cx.job.frames;
        let next_light = (0..frames.len())
            .find(|&i| cx.prog.done.get(i).copied().unwrap_or(0) < frames[i].count)
            .is_some_and(|i| frames[i].kind == FrameKind::Light);
        let Some(Guider::Junos { pixels, ra_only, settle, .. }) = cx.rig.map(|r| r.guider.clone()) else { return false };
        if !next_light {
            return false;
        }
        let id = cx.rpc("dither", json!({"amount": pixels, "raOnly": ra_only, "settle": settle_json(&settle)}));
        let until = cx.now + settle.timeout as i64 * 1000 + DITHER_MARGIN_MS;
        self.phase = CapPhase::Dither { id, accepted: false, until };
        true
    }

    fn reguide(&mut self, cx: &mut Cx) {
        self.fails = 0;
        self.lost_since = None;
        self.phase = CapPhase::Reguide(JunosGuideRun::start(cx, false));
    }

    fn dither_failed(&mut self, cx: &mut Cx, why: &str) -> Res {
        self.fails += 1;
        cx.note(LogLevel::Warn, "dither_failed", format!("dither failed ({}/{DITHER_FAILS}): {why}", self.fails));
        if self.fails >= DITHER_FAILS {
            cx.note(LogLevel::Warn, "reguide", "dithers keep failing: guiding again");
            self.reguide(cx);
            return Res::Pending;
        }
        self.phase = CapPhase::Idle;
        Res::Done
    }

    /// Between batches; `Done` when the next batch may load.
    pub fn on(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> Res {
        match &mut self.phase {
            CapPhase::Idle => Res::Done,
            CapPhase::Dither { id, accepted, until } => {
                match reply_to(ev, id) {
                    Some(Ok(_)) => *accepted = true,
                    Some(Err((_, m))) => return self.dither_failed(cx, &m),
                    None => {}
                }
                match ev {
                    Some(Ev::GuiderEvent { name, payload }) if *accepted && name == "SettleDone" => {
                        if payload["Status"].as_i64() == Some(0) {
                            self.fails = 0;
                            self.phase = CapPhase::Idle;
                            return Res::Done;
                        }
                        let e = payload["Error"].as_str().unwrap_or("settling failed").to_string();
                        self.dither_failed(cx, &e)
                    }
                    _ if cx.now >= *until => self.dither_failed(cx, "no SettleDone"),
                    _ => Res::Pending,
                }
            }
            CapPhase::Reguide(run) => match run.on(cx, ev) {
                Res::Done => {
                    self.phase = CapPhase::Idle;
                    self.lost_since = None;
                    Res::Done
                }
                Res::Fail(f) => {
                    run.abandon(cx);
                    Fail::step("guide_lost", format!("guiding again failed: {}", f.text))
                }
                r => r,
            },
        }
    }

    /// During a light batch: `Some` once the guiding is lost.
    pub fn watch(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> Option<Res> {
        if cx.world.flipping() {
            self.lost_since = None;
            return None;
        }
        match ev {
            Some(Ev::GuiderEvent { name, .. }) => match name.as_str() {
                // A pause from a browser's guide tab (`Input::UserStop`).
                "Paused" if cx.user_stop => {
                    return Some(Res::Pause("browser_stop", "junos-guider was paused from a browser".into()));
                }
                "GuidingStopped" if !cx.expected("guider") => {
                    return Some(Fail::step("guide_lost", "junos-guider stopped guiding"));
                }
                "StarLost" => {
                    self.lost_since.get_or_insert(cx.now);
                }
                "GuideStep" => self.lost_since = None,
                _ => {}
            },
            Some(Ev::GuiderState) if cx.world.guider_app == "Guiding" => self.lost_since = None,
            _ => {}
        }
        if cx.world.guider_app != "Guiding" {
            self.lost_since.get_or_insert(cx.now);
        }
        self.lost_since
            .filter(|t| cx.now - t >= NOT_GUIDING_MS)
            .map(|_| Fail::step("guide_lost", "junos-guider lost its guiding for 30 s"))
    }

    /// A meridian flip: `true` when Capture must stop and wait for `on`
    /// (guiding again after the flip).
    pub fn flip(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> bool {
        match ev {
            Some(Ev::Flip(4)) if !self.flip_stopped => {
                self.flip_stopped = true;
                if guider_busy(cx.world) {
                    cx.note(LogLevel::Info, "flip_guider", "meridian flip: junos-guider stopped");
                    cx.stop_guider();
                }
                false
            }
            Some(Ev::Flip(5)) if self.flip_stopped => {
                self.flip_stopped = false;
                if cx.world.capture_busy() {
                    cx.stop("capture", "capture_stop");
                }
                cx.note(LogLevel::Info, "flip_reguide", "meridian flip over: guiding again before the frames left");
                self.reguide(cx);
                true
            }
            _ => false,
        }
    }

    pub fn abandon(&self, cx: &mut Cx) {
        if let CapPhase::Reguide(run) = &self.phase {
            run.abandon(cx);
        }
    }

    pub fn detail(&self) -> &'static str {
        match self.phase {
            CapPhase::Reguide(_) => "capture_reguiding",
            _ => "capture_dithering",
        }
    }
}

// ── junos-guider away ─────────────────────────────────────────────────

/// junos-guider away this long while its job waits: the job aborts.
const AWAY_MS: i64 = 5 * 60_000;

/// A job left when junos-guider went away, re-entered at its Guide step
/// when it comes back.
pub struct Hold {
    job:   String,
    since: i64,
}

impl Engine {
    /// The job needs junos-guider, which is away (its `why_not`).
    pub(super) fn guider_away(&self, job: &Job) -> bool {
        !self.world.guider && junos_guided(job, self.plan.rigs.iter().find(|r| r.profile == job.rig))
    }

    /// junos-guider going away from a running job guided by it, at its
    /// Guide step or later (a Guide recovery included, not a park and wait):
    /// Capture stops and the job waits, idle, its counts kept (other jobs may
    /// run). Back within 5 min, the job runs again from its Guide step; else
    /// it aborts. The hold goes, and the job re-enters at its first step,
    /// when KStars leaves or Ekos goes offline meanwhile (the pointing is no
    /// longer known), and with no abort when another job starts or the job
    /// is skipped, reset, turned off or deleted.
    pub(super) fn guider_hold(&mut self) {
        if let Some(h) = &self.ghold {
            if !matches!(self.run, RunState::Running | RunState::Waiting | RunState::Suspended) {
                self.ghold = None;
            } else if !self.world.guider && self.now - h.since >= AWAY_MS {
                let id = h.job.clone();
                self.ghold = None;
                if self.st.active.as_deref() == Some(id.as_str()) {
                    self.st.active = None;
                }
                let live = self.plan.jobs.iter().any(|j| j.id == id)
                    && self.st.jobs.get(&id).is_none_or(|p| p.status != JobStatus::Aborted);
                let f = Fail { class: Class::Step, code: "guider_gone", text: "junos-guider was away for 5 minutes".into() };
                if live && self.count_abort_of(id.clone(), &f) && self.st.jobs.get(&id).is_some_and(|p| p.status != JobStatus::Aborted) {
                    if let Some(p) = self.st.jobs.get_mut(&id) {
                        p.cooldown_until = Some(self.now + LEFT_COOLDOWN_MIN as i64 * 60_000);
                    }
                    self.log(LogLevel::Warn, Some(&id), None, "job_cooldown",
                        format!("job aborted: {}; again in {LEFT_COOLDOWN_MIN} min", f.text));
                }
            }
        }
        if self.world.guider || self.run != RunState::Running {
            return;
        }
        let (Some(a), Some(job)) = (&self.active, self.active_job()) else { return };
        if !junos_guided(job, self.plan.rigs.iter().find(|r| r.profile == job.rig)) {
            return;
        }
        let first = job.steps.iter().position(|s| s.kind == StepKind::Guide).unwrap_or(0);
        let guide_recovery = matches!(&a.phase, super::Phase::Recover { list, idx, .. } if matches!(list.get(*idx), Some(Recovery::Guide { .. })));
        // A park and wait reruns the job from its first step anyway.
        if (a.step < first && !guide_recovery) || matches!(a.phase, super::Phase::ParkWait { .. }) {
            return;
        }
        let id = a.job.clone();
        self.log(LogLevel::Warn, Some(&id), None, "guider_away", "junos-guider went away: the job waits for it, 5 min at most");
        self.stop_capture();
        self.deactivate(JobStatus::Idle, false);
        self.ghold = Some(Hold { job: id, since: self.now });
    }

    /// The step job `id` starts at: its Guide step when it waited for
    /// junos-guider, else the first. Another job starting drops the hold,
    /// with no abort: it may move the mount or stop the guider, so the held
    /// job starts over from its first step.
    pub(super) fn held_step(&mut self, id: &str) -> usize {
        let Some(h) = self.ghold.take() else { return 0 };
        if h.job != id {
            self.log(LogLevel::Info, Some(&h.job), None, "hold_dropped",
                "another job started: this one starts over from its first step");
            return 0;
        }
        self.log(LogLevel::Info, Some(id), None, "guider_back", "junos-guider is back: guiding again");
        self.active_job()
            .and_then(|j| j.steps.iter().position(|s| s.kind == StepKind::Guide))
            .unwrap_or(0)
    }

    /// Forget the hold of job `id`, or any job's: it re-enters at its first
    /// step.
    pub(super) fn drop_hold(&mut self, id: Option<&str>) {
        if self.ghold.as_ref().is_some_and(|h| id.is_none_or(|id| h.job == id)) {
            self.ghold = None;
        }
    }

    /// The job a hold waits for left the plan or was turned off.
    pub(super) fn prune_hold(&mut self) {
        if self.ghold.as_ref().is_some_and(|h| !self.plan.jobs.iter().any(|j| j.id == h.job && j.enabled)) {
            self.ghold = None;
        }
    }

    /// junos-guider text: fold it, then hand the events to the steps.
    pub(super) fn guider_input(&mut self, text: &str) {
        for ev in self.world.apply_guider(text) {
            self.on_event(ev);
        }
    }

    /// A junos-guider call outside a step; its id.
    pub(super) fn guider_rpc(&mut self, method: &str, params: Value) -> String {
        self.rpc_seq += 1;
        let id = format!("s{}", self.rpc_seq);
        self.out.push(Out::GuiderRpc { id: id.clone(), method: method.into(), params });
        id
    }

    /// Stop junos-guider when it guides for the running profile's rig (the
    /// night's end, a safe park, a job whose constraints stopped holding).
    pub(super) fn stop_guider(&mut self) {
        let ours = self.world.profile.as_ref()
            .is_some_and(|p| junos(self.plan.rigs.iter().find(|r| r.profile == *p)));
        if !ours || !guider_busy(&self.world) {
            return;
        }
        let clock = self.clock();
        if self.expect.get("guider").is_some_and(|t| clock <= *t) {
            return;
        }
        self.guider_rpc("stop_capture", json!({}));
        self.expect.insert("guider", clock + EXPECT_STOP_MS);
    }

    /// Ekos' Guide module is busy while job `id` would guide with
    /// junos-guider: the job goes to Error (both would drive the daemon).
    pub(super) fn ekos_guides_too(&mut self, id: &str) -> bool {
        let Some(job) = self.plan.jobs.iter().find(|j| j.id == id) else { return false };
        let rig = self.plan.rigs.iter().find(|r| r.profile == job.rig);
        if !junos_guided(job, rig) || !ekos_guide_active(&self.world) {
            return false;
        }
        let text = format!("Ekos' Guide module is busy ({}): stop it to guide with junos-guider", self.world.guide);
        self.log(LogLevel::Error, Some(id), None, "ekos_guiding", text.clone());
        let p = self.st.jobs.entry(id.to_string()).or_default();
        p.status = JobStatus::Error;
        p.last_error = Some(ErrInfo { class: "config".into(), code: "ekos_guiding".into(), text, t: self.now });
        self.dirty = true;
        true
    }
}
