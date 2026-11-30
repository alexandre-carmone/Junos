//! The Capture step: the job's rows shot as single-row batches.
//!
//! Each batch is one `.esq` with one `<Job>` whose `Count` is what the row
//! still needs (or one dither interval with junos-guider), loaded by path —
//! `filedata` leaks a temporary file per load (message.cpp:694) — then
//! started. One row per file keeps `seqv` (which carries no row index)
//! unambiguous and never meets KStars' "All jobs are complete" box
//! (cameraprocess.cpp:3410). KStars resets its frame counts on every load,
//! so `JobProgress::done` is the count.
//!
//! What the statuses mean here (verified in the fork):
//! - `capture_stop` gives `Idle`, never `Aborted`; an `Aborted` is a real
//!   failure (camerastate / cameraprocess).
//! - At the end of a queue Capture sends `Idle` then `Complete`
//!   (cameraprocess.cpp:1517-1525): an `Idle` with no `Complete` within 5 s
//!   is a stop from outside the scheduler, which pauses the run.
//! - Ekos' guiding aborting (or failing calibration) aborts the capture
//!   (`CameraState::processGuidingFailed`, camerastate.cpp:205): a capture
//!   `Aborted` within 10 s of one, either way round, fails `guide_lost`,
//!   which runs the policy's `on_guide_lost` before the retry.
//! - A failed meridian flip is no state of its own: KStars never sets
//!   `meridianFlipStatus` 6, it reports 5 (completed) and tries again in
//!   4 min (meridianflipstate.cpp:284-310).
//!
//! A job guided by junos-guider dithers between its light batches, watches
//! the guiding during them and guides again after a flip (`JunosCap`,
//! guider.rs).

use serde_json::json;

use super::guider::JunosCap;
use super::flats::{self, SkyWatch};
use super::steps::{Accept, Cx, Fail, Res};
use super::world::{Ev, World};
use super::Out;
use super::persist::LogLevel;
use crate::esq::build_esq;
use crate::model::{FrameKind, Guider, StepKind};

/// A guide abort this close to a capture abort caused it.
const GUIDE_LOST_MS: i64 = 10_000;

/// Wait this long for `Idle` after the engine's own `capture_stop`.
const STOP_WAIT_MS: i64 = 15_000;
/// The load reply must come within this.
const LOAD_WAIT_MS: i64 = 15_000;
/// An `Idle` this long without `Complete` is an outside stop.
const IDLE_GRACE_MS: i64 = 5_000;
/// A frame may take its exposure and delay plus this before the camera
/// counts as stalled.
const STALL_MARGIN_MS: i64 = 120_000;

enum Phase {
    Stopping { until: i64 },
    Loading { until: i64 },
    Starting(Accept),
    Running,
    /// Capture aborted at `at`: waiting for a guide abort to explain it.
    Aborted { at: i64 },
    /// junos-guider between batches: a dither, or guiding again.
    Guider,
    Finished,
}

/// The running batch, for `junos_sched_state.batch`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Batch {
    pub row:      usize,
    pub planned:  u32,
    /// KStars' frame count, once this batch sent one.
    pub seqv:     Option<u32>,
    /// This batch's exposures have begun (`expv` is its own).
    pub exposing: bool,
}

pub struct CaptureRun {
    phase:         Phase,
    row:           usize,
    planned:       u32,
    seqv:          Option<u32>,
    exposing:      bool,
    /// `done[row]` when the batch was loaded.
    base:          u32,
    path:          String,
    /// Exposure and delay of one frame.
    frame_ms:      i64,
    last_progress: i64,
    temp_since:    Option<i64>,
    idle_at:       Option<i64>,
    /// The job guides with junos-guider.
    junos:         Option<JunosCap>,
    /// A sky flat batch's watchdogs (`flats.rs`).
    sky:           Option<SkyWatch>,
}

impl CaptureRun {
    pub fn start(cx: &mut Cx) -> CaptureRun {
        let mut run = CaptureRun {
            phase:         Phase::Finished,
            row:           0,
            planned:       0,
            seqv:          None,
            exposing:      false,
            base:          0,
            path:          String::new(),
            frame_ms:      0,
            last_progress: cx.now,
            temp_since:    None,
            idle_at:       None,
            junos:         JunosCap::new(cx),
            sky:           None,
        };
        run.next(cx);
        run
    }

    /// The next batch, after making Capture idle; `Done` when every row is.
    fn next(&mut self, cx: &mut Cx) -> Res {
        cx.prog.align(&cx.job.frames);
        if cx.prog.complete(&cx.job.frames) {
            self.phase = Phase::Finished;
            return Res::Done;
        }
        if cx.world.capture_busy() {
            cx.stop("capture", "capture_stop");
            self.phase = Phase::Stopping { until: cx.now + STOP_WAIT_MS };
        } else {
            self.load(cx);
        }
        Res::Pending
    }

    fn load(&mut self, cx: &mut Cx) {
        let frames = &cx.job.frames;
        let Some(row) = (0..frames.len()).find(|&i| cx.prog.done[i] < frames[i].count) else {
            self.phase = Phase::Finished;
            return;
        };
        let frame = &frames[row];
        let base = cx.prog.done[row];
        let remaining = frame.count - base;
        let junos = matches!(cx.rig.map(|r| &r.guider), Some(Guider::Junos { .. }));
        let batch = match cx.rig.map(|r| &r.guider) {
            Some(Guider::Junos { dither_every, .. }) if frame.kind == FrameKind::Light => {
                remaining.min((*dither_every).max(1))
            }
            _ => remaining,
        };
        let mut esq = frame.to_esq_row(&cx.job.fits_dir);
        esq.count = batch;
        if frame.kind == FrameKind::Light {
            esq.target_name = cx.job.target.as_ref().map(|t| t.name.clone()).filter(|n| !n.is_empty());
        }
        flats::point(&mut esq, frame, cx);
        let mut head = cx.job.head.clone();
        if junos {
            // junos-guider dithers between batches; Capture must not, nor
            // watch a guide drift it can't see (KStars dithers by pulsing
            // the mount when `ditherNoGuiding` is on).
            esq.guide_dither_per_job = -1;
            head.guide_deviation.enabled = false;
            head.guide_start_deviation.enabled = false;
        }
        self.path = format!("{}/{}.esq", cx.esq_dir.trim_end_matches('/'), cx.job.id);
        cx.out.push(Out::WriteFile { path: self.path.clone(), contents: build_esq(&head, &[esq]) });
        cx.ks("capture_load_sequence_file", json!({"filepath": self.path}));
        cx.note(LogLevel::Info, "batch", format!(
            "row {}: {} × {} s {:?}{}", row + 1, batch, frame.exposure, frame.kind,
            frame.filter.as_deref().map(|f| format!(" {f}")).unwrap_or_default()));
        self.row = row;
        self.planned = batch;
        self.seqv = None;
        self.exposing = false;
        self.base = base;
        self.frame_ms = ((frame.exposure + frame.delay_s as f64) * 1000.0) as i64;
        self.temp_since = None;
        self.idle_at = None;
        self.sky = SkyWatch::new(frame, cx.now);
        self.phase = Phase::Loading { until: cx.now + LOAD_WAIT_MS };
    }

    fn running(&mut self, cx: &mut Cx) {
        self.phase = Phase::Running;
        self.last_progress = cx.now;
    }

    fn count(&mut self, cx: &mut Cx, n: u32) {
        let done = self.base + n.min(self.planned);
        if cx.prog.done[self.row] != done {
            cx.prog.done[self.row] = done;
            *cx.dirty = true;
        }
    }

    fn batch_done(&mut self, cx: &mut Cx) -> Res {
        self.count(cx, self.planned);
        *cx.good_batch = true;
        if matches!(cx.job.frames[self.row].kind, FrameKind::Dark | FrameKind::Bias) {
            *cx.cap_closed = true;
        }
        cx.note(LogLevel::Info, "batch_done", format!("row {}: {} frames", self.row + 1, cx.prog.done[self.row]));
        let light = cx.job.frames[self.row].kind == FrameKind::Light;
        if light && self.junos.as_mut().is_some_and(|j| j.between(cx)) {
            self.phase = Phase::Guider;
            return Res::Pending;
        }
        self.next(cx)
    }

    fn aborted(&mut self, cx: &mut Cx) -> Res {
        if cx.expected("capture") {
            return Res::Pending;
        }
        if cx.guide_lost.is_some_and(|t| cx.now - t <= GUIDE_LOST_MS) {
            return Self::guide_lost();
        }
        // The guide abort may come just after the capture's.
        if cx.job.steps.iter().any(|s| s.kind == StepKind::Guide) {
            self.phase = Phase::Aborted { at: cx.now };
            return Res::Pending;
        }
        Fail::step("capture_aborted", "Capture aborted")
    }

    fn guide_lost() -> Res {
        Fail::step("guide_lost", "Capture aborted: guiding was lost")
    }

    pub fn on(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> Res {
        if !matches!(self.phase, Phase::Finished) && self.junos.as_mut().is_some_and(|j| j.flip(cx, ev)) {
            self.phase = Phase::Guider;
            return Res::Pending;
        }
        match &mut self.phase {
            Phase::Finished => Res::Done,
            Phase::Guider => match self.junos.as_mut().map_or(Res::Done, |j| j.on(cx, ev)) {
                Res::Done => self.next(cx),
                r => r,
            },
            Phase::Aborted { at } => {
                if cx.guide_lost.is_some_and(|t| t >= *at - GUIDE_LOST_MS) {
                    Self::guide_lost()
                } else if cx.now - *at >= GUIDE_LOST_MS {
                    Fail::step("capture_aborted", "Capture aborted")
                } else {
                    Res::Pending
                }
            }
            Phase::Stopping { until } => {
                if !cx.world.capture_busy() {
                    self.load(cx);
                } else if cx.now >= *until {
                    cx.note(LogLevel::Warn, "capture_busy", format!("Capture still {}: loading anyway", cx.world.capture));
                    self.load(cx);
                }
                if matches!(self.phase, Phase::Finished) { Res::Done } else { Res::Pending }
            }
            Phase::Loading { until } => match ev {
                Some(Ev::LoadReply { result, path }) if *path == self.path => {
                    if *result {
                        // A stop of ours from before is spent: an `Idle`
                        // from now on is someone else's.
                        cx.expect.remove("capture");
                        cx.ks("capture_start", json!({}));
                        self.phase = Phase::Starting(Accept::new(cx.now));
                        Res::Pending
                    } else {
                        Fail::config("load_failed", format!("the sequence {} was not loaded (refused by KStars, or not written)", self.path))
                    }
                }
                _ if cx.now >= *until => Fail::config("load_no_reply", "KStars did not answer the sequence load"),
                _ => Res::Pending,
            },
            // A `Complete` before any sign of this batch is the last one's
            // (`get_states` repeats it): the start didn't take.
            Phase::Starting(accept) => match ev {
                Some(Ev::Capture(s)) if s == "Aborted" => self.aborted(cx),
                Some(Ev::Capture(s)) if !matches!(s.as_str(), "Idle" | "" | "Complete") => {
                    self.running(cx);
                    self.on(cx, ev)
                }
                Some(Ev::CaptureProgress | Ev::Exposure) => {
                    self.running(cx);
                    self.on(cx, ev)
                }
                _ => accept.check(cx, 20_000, 30_000, "capture_start"),
            },
            Phase::Running => self.on_running(cx, ev),
        }
    }

    fn on_running(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> Res {
        if cx.job.frames[self.row].kind == FrameKind::Light {
            if let Some(r) = self.junos.as_mut().and_then(|j| j.watch(cx, ev)) {
                return r;
            }
        }
        match ev {
            Some(Ev::CaptureProgress) => {
                if let Some(n) = cx.world.seqv {
                    self.seqv = Some(n);
                    self.count(cx, n);
                }
                self.last_progress = cx.now;
            }
            Some(Ev::Exposure) => {
                self.exposing = true;
                self.last_progress = cx.now;
            }
            Some(Ev::Capture(s)) => match s.as_str() {
                "Complete" => return self.batch_done(cx),
                "Aborted" => return self.aborted(cx),
                "Idle" => {
                    if cx.expected("capture") {
                        // Our stop's one `Idle`.
                        cx.expect.remove("capture");
                    } else if cx.user_stop {
                        return Res::Pause("browser_stop", "Capture was stopped from a browser".into());
                    } else {
                        self.idle_at.get_or_insert(cx.now);
                    }
                }
                "Setting Temperature" => {
                    self.temp_since.get_or_insert(cx.now);
                }
                _ => {
                    if self.temp_since.take().is_some() {
                        self.last_progress = cx.now;
                    }
                    self.idle_at = None;
                }
            },
            _ => {}
        }
        if let Some(r) = self.sky.as_mut().and_then(|w| w.on(cx, ev)) {
            return r;
        }
        if self.idle_at.is_some_and(|t| cx.now - t >= IDLE_GRACE_MS) {
            return Res::Pause("outside_stop", "Capture was stopped outside the scheduler".into());
        }
        let cooler_ms = cx.rig.map_or(20, |r| r.cooler_timeout_min) as i64 * 60_000;
        if let Some(since) = self.temp_since {
            if cx.now - since >= cooler_ms {
                cx.stop("capture", "capture_stop");
                return Fail::step("cooler_timeout", "the camera did not reach its temperature");
            }
        } else if self.idle_at.is_none() && cx.now - self.last_progress >= self.frame_ms + STALL_MARGIN_MS {
            cx.stop("capture", "capture_stop");
            return Fail::step("camera_stall", "no frame progress from the camera");
        }
        Res::Pending
    }

    pub fn batch(&self) -> Option<Batch> {
        match self.phase {
            Phase::Loading { .. } | Phase::Starting(_) | Phase::Running => Some(Batch {
                row: self.row, planned: self.planned, seqv: self.seqv, exposing: self.exposing,
            }),
            _ => None,
        }
    }

    pub fn detail(&self, world: &World) -> (&'static str, String) {
        let code = match &self.phase {
            Phase::Stopping { .. } => "capture_stopping",
            Phase::Loading { .. } => "capture_loading",
            Phase::Starting(_) => "capture_starting",
            Phase::Running => return ("capture", world.capture.clone()),
            Phase::Aborted { .. } => "capture_aborted",
            Phase::Guider => self.junos.as_ref().map_or("capture_dithering", |j| j.detail()),
            Phase::Finished => "done",
        };
        (code, String::new())
    }

    /// The step is left: stop a guide started between batches.
    pub fn abandon_guider(&self, cx: &mut Cx) {
        if let Some(j) = &self.junos {
            j.abandon(cx);
        }
    }
}
