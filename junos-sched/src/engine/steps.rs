//! One step attempt at a time: what it sends KStars and how it tells done
//! from failed. The policy (retries, recovery, on_fail) is `mod.rs`'s; a
//! step only answers [`Res`].
//!
//! Wait, Park, Unpark and OpenCap are here, Capture in `capture.rs`, Track,
//! Align, Focus and Guide in `sky.rs`, Guide with junos-guider in
//! `guider.rs`. Align, Focus, Guide and a light
//! Capture open the rig's dust cap first when KStars says it is closed (a
//! flats or darks batch leaves it so, CLAUDE.md pitfall 11): a light job's
//! start asks and waits up to 10 s for the answer, and a darks batch marks
//! the cap closed in case none comes.
//!
//! Times in a step are the engine's step clock (`Cx::now`), which stands
//! still during a meridian flip; `Cx::wall` is the real time.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::capture::CaptureRun;
use super::guider::{junos, JunosGuideRun};
use super::sky::{AlignRun, FocusRun, GuideRun, TrackRun};
use super::world::{Ev, World};
use super::Out;
use crate::model::{FrameKind, Job, Recovery, Rig, StepKind};
use super::persist::{JobProgress, LogLevel};

/// A stop the engine sends is its own for this long: the `Aborted` /
/// `Idle` it brings is not a failure.
pub const EXPECT_STOP_MS: i64 = 15_000;

/// Why a step failed, which decides what the policy does with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Retried, then `on_fail`.
    Step,
    /// Not retried: the job goes to Error.
    Config,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Class::Step => "step",
            Class::Config => "config",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fail {
    pub class: Class,
    pub code:  &'static str,
    pub text:  String,
}

impl Fail {
    pub fn step(code: &'static str, text: impl Into<String>) -> Res {
        Res::Fail(Fail { class: Class::Step, code, text: text.into() })
    }
    pub fn config(code: &'static str, text: impl Into<String>) -> Res {
        Res::Fail(Fail { class: Class::Config, code, text: text.into() })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Res {
    Pending,
    Done,
    Fail(Fail),
    /// Something outside the scheduler took over (a capture stopped from
    /// KStars): pause the run, never retry. (reason code, in English)
    Pause(&'static str, String),
    /// The job's conditions stopped holding (a sky flat's sky too dark):
    /// it stops and goes back to idle, not an abort. (code, in English)
    Condition(&'static str, String),
}

/// What a step sees and may touch.
pub struct Cx<'a> {
    /// The step clock: frozen during a meridian flip.
    pub now:        i64,
    /// The real time, unix ms.
    pub wall:       i64,
    pub world:      &'a World,
    pub out:        &'a mut Vec<Out>,
    pub job:        &'a Job,
    pub rig:        Option<&'a Rig>,
    pub prog:       &'a mut JobProgress,
    pub esq_dir:    &'a str,
    /// Per module, until when a stop is the engine's own.
    pub expect:     &'a mut BTreeMap<&'static str, i64>,
    /// Log lines for the engine to write.
    pub notes:      &'a mut Vec<(LogLevel, &'static str, String)>,
    /// `prog` changed: persist it.
    pub dirty:      &'a mut bool,
    /// A capture batch completed: the abort streak ends.
    pub good_batch: &'a mut bool,
    /// A darks or bias batch completed on a rig with a cap: Ekos closed it.
    pub cap_closed: &'a mut bool,
    /// When Ekos' guiding last aborted or failed calibration on its own
    /// (step clock).
    pub guide_lost: Option<i64>,
    /// A browser sent a stop moments ago (`Input::UserStop`).
    pub user_stop:  bool,
    /// The last junos-guider call id's number (`Cx::rpc`, guider.rs).
    pub rpc_seq:    &'a mut u64,
}

impl Cx<'_> {
    pub fn ks(&mut self, ty: &str, payload: Value) {
        self.out.push(Out::Ks(json!({"type": ty, "payload": payload}).to_string()));
    }

    /// Send a module's stop and own its `Aborted` / `Idle` for a while.
    pub fn stop(&mut self, module: &'static str, ty: &str) {
        self.ks(ty, json!({}));
        self.expect.insert(module, self.now + EXPECT_STOP_MS);
    }

    pub fn expected(&self, module: &str) -> bool {
        self.expect.get(module).is_some_and(|until| self.now <= *until)
    }

    pub fn note(&mut self, level: LogLevel, code: &'static str, text: impl Into<String>) {
        self.notes.push((level, code, text.into()));
    }
}

/// The accept timer: no sign of life `probe_ms` after a command asks
/// `get_states` once; still none at `fail_ms` fails `no_response`.
#[derive(Clone, Debug, PartialEq)]
pub struct Accept {
    pub since:  i64,
    pub probed: bool,
}

impl Accept {
    pub fn new(now: i64) -> Self {
        Accept { since: now, probed: false }
    }

    pub fn check(&mut self, cx: &mut Cx, probe_ms: i64, fail_ms: i64, what: &str) -> Res {
        let waited = cx.now - self.since;
        if waited >= fail_ms {
            return Fail::step("no_response", format!("no answer from KStars to {what}"));
        }
        if waited >= probe_ms && !self.probed {
            self.probed = true;
            cx.ks("get_states", json!({}));
        }
        Res::Pending
    }
}

/// A step that looks at the sky, once the cap is open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sky {
    Align,
    Focus,
    Guide { recal: bool },
    Capture,
}

impl Sky {
    fn run(self, cx: &mut Cx) -> StepRun {
        match self {
            Sky::Align => StepRun::Align(AlignRun::start(cx)),
            Sky::Focus => StepRun::Focus(FocusRun::start(cx)),
            Sky::Guide { recal } if junos(cx.rig) => StepRun::JunosGuide(JunosGuideRun::start(cx, recal)),
            Sky::Guide { recal } => StepRun::Guide(GuideRun::start(cx, recal)),
            Sky::Capture => StepRun::Capture(CaptureRun::start(cx)),
        }
    }

    /// Open the cap first, or start now.
    fn start(self, cx: &mut Cx) -> StepRun {
        if self.needs_cap(cx) {
            cx.note(LogLevel::Info, "open_cap", "the cap is closed: opening it first");
            StepRun::Opening(CapRun::start(cx), self)
        } else {
            self.run(cx)
        }
    }

    fn needs_cap(self, cx: &Cx) -> bool {
        let Some(cap) = cx.rig.and_then(|r| r.cap.as_deref()) else { return false };
        if !cx.world.cap_closed(cap) {
            return false;
        }
        match self {
            // The next batch's row is a light, or a sky flat.
            Sky::Capture => {
                let frames = &cx.job.frames;
                (0..frames.len())
                    .find(|&i| cx.prog.done.get(i).copied().unwrap_or(0) < frames[i].count)
                    .is_some_and(|i| frames[i].kind == FrameKind::Light || super::flats::is_sky_frame(&frames[i]))
            }
            _ => true,
        }
    }
}

pub enum StepRun {
    Wait { until: i64 },
    Mount(MountRun),
    Cap(CapRun),
    Capture(CaptureRun),
    Track(TrackRun),
    Align(AlignRun),
    Focus(FocusRun),
    Guide(GuideRun),
    /// Guide with junos-guider (guider.rs).
    JunosGuide(JunosGuideRun),
    /// The cap opening before a sky step.
    Opening(CapRun, Sky),
}

impl StepRun {
    /// Start an attempt of a step: its first commands go out now.
    pub fn start(kind: &StepKind, cx: &mut Cx) -> StepRun {
        match kind {
            StepKind::Wait { s } => StepRun::Wait { until: cx.now + *s as i64 * 1000 },
            StepKind::Park => StepRun::Mount(MountRun::start(true, cx)),
            StepKind::Unpark => StepRun::Mount(MountRun::start(false, cx)),
            StepKind::OpenCap => StepRun::Cap(CapRun::start(cx)),
            StepKind::Capture => Sky::Capture.start(cx),
            StepKind::Track => StepRun::Track(TrackRun::start(cx)),
            StepKind::Align => Sky::Align.start(cx),
            StepKind::Focus => Sky::Focus.start(cx),
            StepKind::Guide => Sky::Guide { recal: false }.start(cx),
        }
    }

    /// Start a recovery, run as its step would.
    pub fn recovery(r: &Recovery, cx: &mut Cx) -> StepRun {
        match r {
            Recovery::Wait { s } => StepRun::Wait { until: cx.now + *s as i64 * 1000 },
            Recovery::Track => StepRun::Track(TrackRun::start(cx)),
            Recovery::Align => Sky::Align.start(cx),
            Recovery::Focus => Sky::Focus.start(cx),
            Recovery::Guide { recalibrate } => Sky::Guide { recal: *recalibrate }.start(cx),
        }
    }

    /// React to a KStars event (`None`: the clock moved).
    pub fn on(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> Res {
        match self {
            StepRun::Wait { until } => if cx.now >= *until { Res::Done } else { Res::Pending },
            StepRun::Mount(m) => m.on(cx, ev),
            StepRun::Cap(c) => c.on(cx, ev),
            StepRun::Capture(c) => c.on(cx, ev),
            StepRun::Track(t) => t.on(cx, ev),
            StepRun::Align(a) => a.on(cx, ev),
            StepRun::Focus(f) => f.on(cx, ev),
            StepRun::Guide(g) => g.on(cx, ev),
            StepRun::JunosGuide(g) => g.on(cx, ev),
            StepRun::Opening(cap, sky) => match cap.on(cx, ev) {
                Res::Done => {
                    *self = sky.run(cx);
                    self.on(cx, None)
                }
                r => r,
            },
        }
    }

    /// The attempt is over without success (a failure, a timeout, the job
    /// leaving): stop what it left running, as the engine's own stop.
    pub fn abandon(&self, cx: &mut Cx) {
        match self {
            StepRun::Capture(c) => {
                if cx.world.capture_busy() && !cx.expected("capture") {
                    cx.stop("capture", "capture_stop");
                }
                c.abandon_guider(cx);
            }
            StepRun::Track(t) => t.abandon(cx),
            StepRun::Align(a) => a.abandon(cx),
            StepRun::Focus(f) => f.abandon(cx),
            StepRun::Guide(g) => g.abandon(cx),
            StepRun::JunosGuide(g) => g.abandon(cx),
            _ => {}
        }
    }

    /// For `active.detail` and `active.status`: a code, and the KStars
    /// module's status when the code is the module's name.
    pub fn detail(&self, world: &World) -> (&'static str, String) {
        match self {
            StepRun::Wait { .. } => ("waiting", String::new()),
            StepRun::Mount(_) => ("mount", world.mount.clone()),
            StepRun::Cap(_) | StepRun::Opening(..) => ("cap_opening", String::new()),
            StepRun::Capture(c) => c.detail(world),
            StepRun::Track(t) => (t.detail(), String::new()),
            StepRun::Align(a) => a.detail(world),
            StepRun::Focus(_) => ("focus", world.focus.clone()),
            StepRun::Guide(g) => g.detail(world),
            StepRun::JunosGuide(g) => g.detail(world),
        }
    }

    /// The running batch.
    pub fn batch(&self) -> Option<super::capture::Batch> {
        match self {
            StepRun::Capture(c) => c.batch(),
            _ => None,
        }
    }

    /// The deadline the step sets itself (a Wait's end).
    pub fn until(&self) -> Option<i64> {
        match self {
            StepRun::Wait { until } => Some(*until),
            _ => None,
        }
    }
}

/// Park or unpark the mount. Done on the status; KStars sends a mount status
/// only when it changes (manager.cpp:3350), so a quiet mount is probed.
pub struct MountRun {
    park:   bool,
    accept: Accept,
    first:  String,
    moved:  bool,
}

impl MountRun {
    pub fn start(park: bool, cx: &mut Cx) -> MountRun {
        let run = MountRun { park, accept: Accept::new(cx.now), first: cx.world.mount.clone(), moved: false };
        // junos-guider would guide on through the park.
        if park && junos(cx.rig) && super::guider::guider_busy(cx.world) {
            cx.stop_guider();
        }
        if !run.reached(cx.world) {
            cx.ks(if park { "mount_park" } else { "mount_unpark" }, json!({}));
        }
        run
    }

    fn reached(&self, w: &World) -> bool {
        match w.mount_state() {
            "Parked" => self.park,
            "" | "Parking" | "Error" => false,
            _ => !self.park,
        }
    }

    pub fn on(&mut self, cx: &mut Cx, _ev: Option<&Ev>) -> Res {
        if self.reached(cx.world) {
            return Res::Done;
        }
        if cx.world.mount_state() == "Error" {
            return Fail::step("mount_error", "the mount reports an error");
        }
        if cx.world.mount != self.first {
            self.moved = true;
        }
        if self.moved {
            return Res::Pending;
        }
        self.accept.check(cx, 10_000, 30_000, if self.park { "mount_park" } else { "mount_unpark" })
    }
}

/// Open the dust cap: `CAP_PARK` → `UNPARK`, confirmed by polling the
/// property, since a set for a driver KStars hasn't registered yet is
/// dropped silently (CLAUDE.md pitfall 3).
pub struct CapRun {
    device:  String,
    seq0:    u64,
    seen:    bool,
    polled:  i64,
    started: i64,
}

impl CapRun {
    pub fn start(cx: &mut Cx) -> CapRun {
        let device = cx.rig.and_then(|r| r.cap.clone()).unwrap_or_default();
        let run = CapRun { device, seq0: cx.world.prop_seq, seen: false, polled: cx.now, started: cx.now };
        if !run.device.is_empty() {
            run.send(cx, true);
        }
        run
    }

    fn send(&self, cx: &mut Cx, set: bool) {
        if set {
            cx.ks("device_property_set", json!({"device": self.device, "property": "CAP_PARK",
                "elements": [{"name": "UNPARK", "state": 1}, {"name": "PARK", "state": 0}]}));
        }
        cx.ks("device_property_get", json!({"device": self.device, "property": "CAP_PARK"}));
    }

    pub fn on(&mut self, cx: &mut Cx, _ev: Option<&Ev>) -> Res {
        if self.device.is_empty() {
            cx.note(LogLevel::Warn, "no_cap", "OpenCap: the rig names no cap");
            return Res::Done;
        }
        if let Some((seq, p)) = cx.world.props.get(&(self.device.clone(), "CAP_PARK".to_string())) {
            if *seq > self.seq0 {
                self.seen = true;
                let state = p["state"].as_i64().unwrap_or(-1);
                let unparked = p["switches"].as_array().is_some_and(|sw| {
                    sw.iter().any(|s| s["name"] == "UNPARK" && s["state"].as_i64() == Some(1))
                });
                if state == 3 {
                    return Fail::step("cap_alert", format!("{} reports an alert", self.device));
                }
                if unparked && (state == 0 || state == 1) {
                    return Res::Done;
                }
            }
        }
        if cx.now - self.started >= 120_000 {
            return Fail::step("no_response", format!("{} did not open", self.device));
        }
        if cx.now - self.polled >= 3_000 {
            self.polled = cx.now;
            self.send(cx, !self.seen);
        }
        Res::Pending
    }
}
