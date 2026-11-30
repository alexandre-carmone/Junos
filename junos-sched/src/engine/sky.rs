//! The sky steps: Track, Align, Focus and Guide (Ekos' Guide module).
//!
//! What they rely on in KStars (verified in the fork):
//! - `mount_goto_rade` reads `ra` / `de` as strings (`dms::fromString`), and
//!   only recent KStars honours `isJ2000`: the target goes out in JNow with
//!   `isJ2000:false` (message.cpp:1043). The mount status is sent only when
//!   it changes (manager.cpp:3350), so a mount already on target says
//!   nothing: its `ra0`/`de0` (J2000, degrees, manager.cpp:3380) tell.
//! - `invoke_method` takes `{type: QMetaType id, value}` arguments (Int = 2,
//!   Double = 6, message.cpp:3474) and answers nothing; Align's
//!   `setSolverAction(1)` is "slew to target", `setTargetCoords` takes J2000
//!   hours and degrees (align_goto.cpp:798).
//! - Module statuses are the untranslated `alignStates` / `focusStates` /
//!   `guideStates` (ekos.h). `get_states` sends them again unchanged, so a
//!   terminal state counts only after a busy one was seen since the command.
//! - Focus' own retry sends `Aborted`, moves the focuser back and starts
//!   again (focus.cpp:2968): an `Aborted` is a failure only when no
//!   `In Progress` / `Framing` / `Changing Filter` follows within 90 s, any
//!   focus message extending the wait.
//! - `guide_start` on a parked mount only opens a box on the desktop
//!   (guide.cpp:1794); `guide_clear` clears the calibration.
//! - During a meridian flip (`meridianFlipStatus` 1–5) Ekos stops and
//!   restarts guiding and may abort align or focus itself: their terminal
//!   states are ignored then (the engine's step clock is frozen meanwhile).

use serde_json::json;

use super::steps::{Accept, Cx, Fail, MountRun, Res};
use super::world::{Ev, World};
use crate::astro::coords::J2000;
use crate::model::Guider;

/// Within this of the target, degrees, the mount is there.
const NEAR_DEG: f64 = 0.5;
/// Align slews first when the mount is farther than this, degrees.
const ALIGN_TRACK_DEG: f64 = 2.0;
/// With no motion this long after a goto, KStars is asked; 10 s later the
/// slew counts as rejected (limits, a refused target).
const NO_MOTION_MS: i64 = 30_000;
/// A Tracking mount this long after the goto, on target, has arrived.
const ARRIVED_MS: i64 = 5_000;
/// After arriving, the mount settles this long before the next step.
const SETTLE_MS: i64 = 3_000;
const ALIGN_QUIET_MS: i64 = 180_000;
const FOCUS_QUIET_MS: i64 = 180_000;
const FOCUS_ABORT_GRACE_MS: i64 = 90_000;
const GUIDE_QUIET_MS: i64 = 60_000;
/// After our own `guide_stop`, the module may take this long to stop.
const GUIDE_STOP_WAIT_MS: i64 = 15_000;

/// Angular separation of two (RA, Dec) points, degrees.
pub fn sep_deg(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (ra1, d1) = (a.0.to_radians(), a.1.to_radians());
    let (ra2, d2) = (b.0.to_radians(), b.1.to_radians());
    let h = ((d2 - d1) / 2.0).sin().powi(2) + d1.cos() * d2.cos() * ((ra2 - ra1) / 2.0).sin().powi(2);
    2.0 * h.sqrt().min(1.0).asin().to_degrees()
}

/// The job's target, J2000 degrees.
fn target(cx: &Cx) -> Option<(f64, f64)> {
    cx.job.target.as_ref().map(|t| (t.ra_h * 15.0, t.dec_deg))
}

fn near(w: &World, target: (f64, f64), within: f64) -> bool {
    w.position().is_some_and(|p| sep_deg(p, target) <= within)
}

fn no_target() -> Res {
    Fail::config("no_target", "the job has no target")
}

// ── Track ──────────────────────────────────────────────────────────────

/// Slew to the target and track, then let the mount settle 3 s. Guiding
/// stops first (a slew aborts it anyway, guide.cpp:1942); a parked mount is
/// unparked inline.
pub struct TrackRun {
    target:  Option<(f64, f64)>,
    unpark:  Option<MountRun>,
    /// When the goto went out.
    sent:    i64,
    slewed:  bool,
    moved:   bool,
    last:    Option<(f64, f64)>,
    probed:  bool,
    /// When the mount arrived: settling.
    arrived: Option<i64>,
}

impl TrackRun {
    pub fn start(cx: &mut Cx) -> TrackRun {
        let mut run = TrackRun {
            target: target(cx), unpark: None, sent: cx.now, slewed: false, moved: false, last: None, probed: false,
            arrived: None,
        };
        if run.target.is_none() {
            return run;
        }
        if cx.world.guide_busy() {
            cx.stop("guide", "guide_stop");
        }
        if cx.world.mount_state() == "Parked" {
            run.unpark = Some(MountRun::start(false, cx));
        } else {
            run.goto(cx);
        }
        run
    }

    fn goto(&mut self, cx: &mut Cx) {
        let Some((ra, dec)) = self.target else { return };
        let jd = cx.wall as f64 / 86_400_000.0 + 2_440_587.5;
        let now = J2000::new(ra, dec).to_jnow(jd);
        cx.ks("mount_goto_rade", json!({
            "ra": format!("{:.8}", now.ra_deg.rem_euclid(360.0) / 15.0),
            "de": format!("{:.8}", now.dec_deg),
            "isJ2000": false,
        }));
        self.sent = cx.now;
        self.slewed = false;
        self.moved = false;
        self.last = cx.world.position();
        self.probed = false;
    }

    pub fn on(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> Res {
        let Some(target) = self.target else { return no_target() };
        if let Some(u) = &mut self.unpark {
            match u.on(cx, ev) {
                Res::Done => {
                    self.unpark = None;
                    self.goto(cx);
                    return Res::Pending;
                }
                r => return r,
            }
        }
        let near = near(cx.world, target, NEAR_DEG);
        match ev {
            Some(Ev::Mount(s)) => match s.split_whitespace().next().unwrap_or("") {
                "Slewing" => {
                    self.slewed = true;
                    self.moved = true;
                }
                "Moving" => self.moved = true,
                "Tracking" if self.slewed => {
                    self.arrived.get_or_insert(cx.now);
                }
                "Error" => return Fail::step("mount_error", "the mount reports an error"),
                "Parking" | "Parked" => return Fail::step("parked", "the mount parked instead of slewing"),
                "Idle" if self.slewed && !near => {
                    return Fail::step("slew_rejected", "the mount stopped short of the target");
                }
                _ => {}
            },
            Some(Ev::Coords) => {
                let pos = cx.world.position();
                if let (Some(a), Some(b)) = (self.last, pos) {
                    if sep_deg(a, b) > 0.05 {
                        self.moved = true;
                    }
                }
                self.last = pos;
            }
            _ => {}
        }
        let waited = cx.now - self.sent;
        if waited >= ARRIVED_MS && near && cx.world.mount_state() == "Tracking" {
            self.arrived.get_or_insert(cx.now);
        }
        if let Some(t) = self.arrived {
            return if cx.now - t >= SETTLE_MS { Res::Done } else { Res::Pending };
        }
        if !self.moved {
            if waited >= NO_MOTION_MS + 10_000 {
                return Fail::step("slew_rejected", "the mount did not move towards the target");
            }
            if waited >= NO_MOTION_MS && !self.probed {
                self.probed = true;
                cx.ks("get_states", json!({}));
            }
        }
        Res::Pending
    }

    pub fn abandon(&self, cx: &mut Cx) {
        if matches!(cx.world.mount_state(), "Slewing" | "Moving") {
            cx.stop("mount", "mount_abort");
        }
    }

    pub fn detail(&self) -> &'static str {
        if self.unpark.is_some() {
            "unparking"
        } else if self.arrived.is_some() {
            "settling"
        } else if self.slewed {
            "slewing"
        } else {
            "goto_sent"
        }
    }
}

// ── Align ──────────────────────────────────────────────────────────────

/// Plate solve, slew to the target, solve again until within Align's
/// accuracy. A mount far from the target (or nowhere known) tracks first,
/// so Align may come before Track in a job.
pub struct AlignRun {
    target: Option<(f64, f64)>,
    track:  Option<TrackRun>,
    accept: Accept,
    seen:   bool,
    last:   i64,
}

impl AlignRun {
    pub fn start(cx: &mut Cx) -> AlignRun {
        let target = target(cx);
        let mut run = AlignRun { target, track: None, accept: Accept::new(cx.now), seen: false, last: cx.now };
        if let Some(t) = target {
            if near(cx.world, t, ALIGN_TRACK_DEG) {
                run.solve(cx);
            } else {
                cx.note(super::persist::LogLevel::Info, "align_track", "Align: slewing to the target first");
                run.track = Some(TrackRun::start(cx));
            }
        }
        run
    }

    fn solve(&mut self, cx: &mut Cx) {
        let Some((ra, dec)) = self.target else { return };
        let invoke = |name: &str, args: serde_json::Value| json!({"object": "Align", "name": name, "args": args});
        cx.ks("invoke_method", invoke("setSolverAction", json!([{"type": 2, "value": 1}])));
        cx.ks("invoke_method", invoke("setTargetCoords", json!([{"type": 6, "value": ra / 15.0}, {"type": 6, "value": dec}])));
        if let Some(pa) = cx.job.target.as_ref().and_then(|t| t.pa_deg) {
            cx.ks("invoke_method", invoke("setTargetPositionAngle", json!([{"type": 6, "value": pa}])));
        }
        cx.ks("align_solve", json!({}));
        self.accept = Accept::new(cx.now);
        self.seen = false;
        self.last = cx.now;
    }

    pub fn on(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> Res {
        if self.target.is_none() {
            return no_target();
        }
        if let Some(t) = &mut self.track {
            match t.on(cx, ev) {
                Res::Done => {
                    self.track = None;
                    self.solve(cx);
                    return Res::Pending;
                }
                r => return r,
            }
        }
        match ev {
            Some(Ev::Activity("align")) => self.last = cx.now,
            Some(Ev::Align(s)) => match s.as_str() {
                _ if cx.world.flipping() => {}
                "Complete" if self.seen => return Res::Done,
                "Failed" if self.seen => return Fail::step("align_failed", "Align failed"),
                "Aborted" if self.seen && !cx.expected("align") => return Fail::step("align_aborted", "Align aborted"),
                "Idle" | "Complete" | "Failed" | "Aborted" => {}
                _ => self.seen = true,
            },
            _ => {}
        }
        if !self.seen {
            return self.accept.check(cx, 10_000, 30_000, "align_solve");
        }
        if cx.now - self.last >= ALIGN_QUIET_MS {
            return Fail::step("no_response", "Align went quiet for 3 minutes");
        }
        Res::Pending
    }

    /// Slewing to the target before the solve.
    pub fn tracking(&self) -> bool {
        self.track.is_some()
    }

    pub fn abandon(&self, cx: &mut Cx) {
        match &self.track {
            Some(t) => t.abandon(cx),
            None if cx.world.align_busy() => cx.stop("align", "align_stop"),
            None => {}
        }
    }

    pub fn detail(&self, w: &World) -> (&'static str, String) {
        match &self.track {
            Some(t) => ("align_slewing", t.detail().to_string()),
            None => ("align", w.align.clone()),
        }
    }
}

// ── Focus ──────────────────────────────────────────────────────────────

pub struct FocusRun {
    accept:  Accept,
    seen:    bool,
    last:    i64,
    /// An `Aborted` that Focus' own retry may still follow.
    aborted: Option<i64>,
}

impl FocusRun {
    pub fn start(cx: &mut Cx) -> FocusRun {
        cx.ks("focus_start", json!({}));
        FocusRun { accept: Accept::new(cx.now), seen: false, last: cx.now, aborted: None }
    }

    pub fn on(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> Res {
        match ev {
            Some(Ev::Activity("focus")) => {
                self.last = cx.now;
                if self.aborted.is_some() {
                    self.aborted = Some(cx.now);
                }
            }
            Some(Ev::Focus(s)) => match s.as_str() {
                _ if cx.world.flipping() => {}
                "Complete" if self.seen => return Res::Done,
                "Failed" if self.seen => return Fail::step("focus_failed", "autofocus failed"),
                "Aborted" if self.seen && !cx.expected("focus") => self.aborted = Some(cx.now),
                "In Progress" | "Framing" | "Changing Filter" | "User Input" => {
                    self.seen = true;
                    self.aborted = None;
                }
                _ => {}
            },
            _ => {}
        }
        if let Some(t) = self.aborted {
            if cx.now - t >= FOCUS_ABORT_GRACE_MS {
                return Fail::step("focus_aborted", "autofocus aborted");
            }
            return Res::Pending;
        }
        if !self.seen {
            return self.accept.check(cx, 10_000, 30_000, "focus_start");
        }
        if cx.now - self.last >= FOCUS_QUIET_MS {
            return Fail::step("no_response", "Focus went quiet for 3 minutes");
        }
        Res::Pending
    }

    pub fn abandon(&self, cx: &mut Cx) {
        if cx.world.focus_busy() {
            cx.stop("focus", "focus_stop");
        }
    }
}

// ── Guide ──────────────────────────────────────────────────────────────

enum GuidePhase {
    /// Nothing to do: already guiding, or a failure known at the start.
    Over(Res),
    /// Our `guide_stop` before a recalibration.
    Stopping { until: i64 },
    Started,
}

/// Start guiding through Ekos' Guide module; `recal` clears the
/// calibration first (`guide_clear`).
pub struct GuideRun {
    recal:  bool,
    phase:  GuidePhase,
    accept: Accept,
    seen:   bool,
    last:   i64,
}

impl GuideRun {
    pub fn start(cx: &mut Cx, recal: bool) -> GuideRun {
        let mut run = GuideRun { recal, phase: GuidePhase::Started, accept: Accept::new(cx.now), seen: false, last: cx.now };
        if matches!(cx.rig.map(|r| &r.guider), Some(Guider::Junos { .. })) {
            run.phase = GuidePhase::Over(Fail::config("not_implemented", "guiding with junos-guider directly comes later (M3)"));
        } else if cx.world.guide == "Guiding" && !recal {
            run.phase = GuidePhase::Over(Res::Done);
        } else if cx.world.mount_state() == "Parked" {
            run.phase = GuidePhase::Over(Fail::step("mount_parked", "the mount is parked: Ekos can't guide"));
        } else if recal && cx.world.guide_busy() {
            cx.stop("guide", "guide_stop");
            run.phase = GuidePhase::Stopping { until: cx.now + GUIDE_STOP_WAIT_MS };
        } else {
            run.begin(cx);
        }
        run
    }

    fn begin(&mut self, cx: &mut Cx) {
        if self.recal {
            cx.ks("guide_clear", json!({}));
        }
        cx.ks("guide_start", json!({}));
        self.phase = GuidePhase::Started;
        self.accept = Accept::new(cx.now);
        self.seen = false;
        self.last = cx.now;
    }

    pub fn on(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> Res {
        match &self.phase {
            GuidePhase::Over(r) => return r.clone(),
            GuidePhase::Stopping { until } => {
                if !cx.world.guide_busy() || cx.now >= *until {
                    self.begin(cx);
                }
                return Res::Pending;
            }
            GuidePhase::Started => {}
        }
        match ev {
            Some(Ev::Activity("guide")) => self.last = cx.now,
            Some(Ev::Guide(s)) => match s.as_str() {
                _ if cx.world.flipping() => {}
                "Guiding" => return Res::Done,
                "Calibration error" if self.seen => return Fail::step("calibration_error", "guide calibration failed"),
                "Aborted" if self.seen && !cx.expected("guide") => return Fail::step("guide_aborted", "guiding aborted"),
                "Idle" | "Aborted" | "Calibration error" | "Connected" | "Disconnected" => {}
                _ => self.seen = true,
            },
            _ => {}
        }
        if !self.seen {
            return self.accept.check(cx, 10_000, 30_000, "guide_start");
        }
        if cx.now - self.last >= GUIDE_QUIET_MS {
            return Fail::step("no_response", "Guide went quiet for a minute");
        }
        Res::Pending
    }

    pub fn abandon(&self, cx: &mut Cx) {
        if matches!(self.phase, GuidePhase::Started) && cx.world.guide_busy() && cx.world.guide != "Guiding" {
            cx.stop("guide", "guide_stop");
        }
    }

    pub fn detail(&self, w: &World) -> (&'static str, String) {
        match self.phase {
            GuidePhase::Stopping { .. } => ("guide_stopping", String::new()),
            _ if self.recal && !self.seen => ("guide_clearing", String::new()),
            _ => ("guide", w.guide.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sep_deg;

    #[test]
    fn separations() {
        assert!((sep_deg((10.0, 20.0), (10.0, 21.0)) - 1.0).abs() < 1e-9);
        assert!((sep_deg((0.0, 0.0), (359.0, 0.0)) - 1.0).abs() < 1e-9);
        assert!((sep_deg((0.0, 89.0), (180.0, 89.0)) - 2.0).abs() < 1e-9);
        assert_eq!(sep_deg((45.0, -30.0), (45.0, -30.0)), 0.0);
    }
}
