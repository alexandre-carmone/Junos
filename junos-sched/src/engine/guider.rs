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
//!   way, with a `SettleDone` "Stopped capturing").
//! - `CalibrationFailed` leaves PHD2's controller waiting with no
//!   `SettleDone` until a stop: the step sends `stop_capture` on leaving.
//! - The relay answers `-32603` at once while the daemon is away.
//!
//! Each `stop_capture` the engine sends makes the `GuidingStopped` it
//! brings its own for 15 s (`expect["guider"]`).
//!
//! A junos rig's job refuses to start while Ekos' Guide module is connected
//! (its status neither empty nor `Disconnected`): Ekos would drive the same
//! daemon (CLAUDE.md pitfall 22) and fight the scheduler's calls.

use serde_json::{json, Value};

use super::persist::{ErrInfo, JobStatus, LogLevel};
use super::steps::{Cx, Fail, Res, EXPECT_STOP_MS};
use super::world::{Ev, World};
use super::{Engine, Out};
use crate::model::{Guider, Job, Rig, Settle, StepKind};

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

/// Ekos' Guide module is connected to a guider.
pub fn ekos_guide_connected(w: &World) -> bool {
    !matches!(w.guide.as_str(), "" | "Disconnected")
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
                Some(_) => self.guide(cx),
                None => {}
            },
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
            Phase::Stopping { .. } => ("guider_stopping", String::new()),
            Phase::Calling { .. } | Phase::Settling => ("guide", w.guider_app.clone()),
        }
    }
}

impl Engine {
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

    /// Ekos' Guide module is connected while job `id` would guide with
    /// junos-guider: the job goes to Error (both would drive the daemon).
    pub(super) fn ekos_guides_too(&mut self, id: &str) -> bool {
        let Some(job) = self.plan.jobs.iter().find(|j| j.id == id) else { return false };
        let rig = self.plan.rigs.iter().find(|r| r.profile == job.rig);
        if !junos_guided(job, rig) || !ekos_guide_connected(&self.world) {
            return false;
        }
        let text = format!("Ekos' Guide module is connected ({}): disconnect it to guide with junos-guider", self.world.guide);
        self.log(LogLevel::Error, Some(id), None, "ekos_guiding", text.clone());
        let p = self.st.jobs.entry(id.to_string()).or_default();
        p.status = JobStatus::Error;
        p.last_error = Some(ErrInfo { class: "config".into(), code: "ekos_guiding".into(), text, t: self.now });
        self.dirty = true;
        true
    }
}
