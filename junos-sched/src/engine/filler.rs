//! The calibration library in the run: Library jobs and the dark filler.
//!
//! The server sends the library's index after each scan (`Input::Library`:
//! the folder, its frames, when the scan began). A Library job's rows are
//! made from it when the job starts: one per set its rig's camera still
//! lacks (`calib::requirements`, `calib::missing`), counting what the set
//! misses, shot into the library folder as a calibration job shoots. With
//! nothing missing it is done; it becomes idle again once something is.
//!
//! The library counts the frames, not the jobs: whenever a Library job or
//! the filler stops, the engine asks for a rescan (`Out::LibraryRescan`),
//! and neither starts again before an index from a scan begun after that
//! (why_not `library_scan`). A run that finished but left its sets as short
//! as before — the frames didn't land in the library folder, or don't match
//! (the rig's camera is not the frames' `INSTRUME`) — ends the Library job
//! for the night (Aborted), or the filler, rather than shooting them again
//! all night.
//!
//! The dark filler (`Settings::filler`) runs while the run waits: no job
//! can run, none can for `min_gap_min` (the constraints sampled every 5 min,
//! as `select.rs` checks them) though one can later tonight, the running
//! profile's rig can shoot darks (a cap in its optical train, or a camera
//! with a shutter), and its camera lacks frames. It is a job of its own,
//! `filler`: one Capture step, one row of at most 10 min of exposure (one
//! frame at least), the bias first, then the dark set that misses the most;
//! one row a time, picked afresh after each rescan. Ekos' Capture closes a
//! dust cap of the optical train itself before darks and bias
//! (`SequenceJobState::checkDarksCoverReady` → `checkDustCapReady`,
//! sequencejobstate.cpp:495, 563); the next light job's sky steps open it
//! (`steps.rs`), and Capture itself before lights. A job that can run stops
//! the filler at once (the engine's own `capture_stop`: a frame lost), with
//! no abort. It runs only while the run is on (never paused, suspended or
//! safe-parked); its failures follow the Capture step's default policy, its
//! aborts and cooldown kept under `filler` in `state.json`.

use std::cmp::Reverse;

use super::persist::{ErrInfo, JobStatus, LogLevel};
use super::{Engine, Out, RunState};
use crate::calib::{self, CalFrame, CalKey, CalKind};
use crate::model::{Job, JobKind, Plan, Step, StepKind};

/// The filler's job id (no plan job may take it).
pub const FILLER: &str = "filler";
/// A filler row takes at most this much exposure, s.
const BATCH_S: f64 = 600.0;
/// The gap before the next job is sampled this often.
const GAP_SAMPLE_MS: i64 = 5 * 60_000;
/// While it can't, the filler is looked at again after this.
const RETRY_MS: i64 = 10_000;

#[derive(Default)]
pub(super) struct Fill {
    /// The library's frames, once the server sent them.
    lib:    Option<Vec<CalFrame>>,
    /// The library folder.
    dir:    String,
    /// When the engine asked for a rescan not answered yet.
    asked:  Option<i64>,
    /// The running Library job or filler, its rows made from the index.
    job:    Option<Synth>,
    /// A run that finished, checked against the next index.
    verify: Option<Synth>,
    /// The filler's last look.
    tried:  Option<i64>,
    /// The night the filler is off for.
    off:    Option<String>,
}

struct Synth {
    job:  Job,
    /// The sets it shoots, with the frames the library held of each.
    sets: Vec<(CalKey, u32)>,
}

/// A job by id: the running Library job or filler as the engine made it,
/// else the plan's.
pub(super) fn job_in<'a>(fill: &'a Fill, plan: &'a Plan, id: &str) -> Option<&'a Job> {
    match &fill.job {
        Some(s) if s.job.id == id => Some(&s.job),
        _ => plan.jobs.iter().find(|j| j.id == id),
    }
}

/// (set, frames missing, frames held) for each set `camera` lacks, in
/// `requirements` order: the bias first.
fn short_sets(plan: &Plan, lib: &[CalFrame], camera: &str, now: i64) -> Vec<(CalKey, u32, u32)> {
    calib::requirements(plan)
        .into_iter()
        .filter(|(k, _)| k.camera == camera)
        .filter_map(|(k, need)| {
            let s = calib::missing(lib, &k, need, now, &plan.settings.library);
            (s.missing > 0).then_some((k, s.missing, s.have))
        })
        .collect()
}

/// A filler row's frames: what fits in `BATCH_S`, one at least.
fn batch(exposure: f64, missing: u32) -> u32 {
    if exposure > 0.0 {
        ((BATCH_S / exposure).floor() as u32).max(1).min(missing)
    } else {
        missing
    }
}

impl Engine {
    /// `Input::Library`.
    pub(super) fn on_library(&mut self, dir: String, frames: Vec<CalFrame>, since: i64) {
        self.fill.lib = Some(frames);
        self.fill.dir = dir;
        if self.fill.asked.is_some_and(|t| since < t) {
            return;
        }
        self.fill.asked = None;
        self.fill.tried = None;
        self.verify();
        // A Library job is done while its camera lacks nothing.
        let ids: Vec<(String, bool)> = self.plan.jobs.iter()
            .filter(|j| j.kind == JobKind::Library)
            .map(|j| (j.id.clone(), self.short(&j.rig).is_empty()))
            .collect();
        for (id, full) in ids {
            let p = self.st.jobs.entry(id).or_default();
            let status = match p.status {
                JobStatus::Idle if full => JobStatus::Done,
                JobStatus::Done if !full => JobStatus::Idle,
                s => s,
            };
            if status != p.status {
                p.status = status;
                self.dirty = true;
            }
        }
    }

    /// Turn the filler on or off for tonight (`skip_job` / `reset_job`,
    /// `unskip` on `FILLER`).
    pub(super) fn filler_tonight(&mut self, on: bool) {
        self.fill.off = (!on).then(|| self.st.night.clone());
    }

    /// The filler is off tonight.
    pub(super) fn filler_off(&self) -> bool {
        self.fill.off.as_deref() == Some(self.st.night.as_str())
    }

    /// A Library job waits for an index.
    pub(super) fn library_wait(&self) -> bool {
        self.fill.lib.is_none() || self.fill.asked.is_some()
    }

    /// The sets the camera of `profile`'s rig lacks.
    fn short(&self, profile: &str) -> Vec<(CalKey, u32, u32)> {
        let (Some(lib), Some(rig)) = (&self.fill.lib, self.plan.rigs.iter().find(|r| r.profile == profile)) else {
            return Vec::new();
        };
        if rig.camera.is_empty() {
            return Vec::new();
        }
        short_sets(&self.plan, lib, &rig.camera, self.now)
    }

    /// Before `start_job`: a Library job gets its rows from the index, and
    /// it or the filler counts its frames afresh.
    pub(super) fn synth_start(&mut self, id: &str) {
        if id != FILLER {
            let Some(job) = self.plan.jobs.iter().find(|j| j.id == id && j.kind == JobKind::Library) else { return };
            let mut job = job.clone();
            let sets = self.short(&job.rig);
            job.frames = sets.iter().map(|(k, missing, _)| k.frame(*missing)).collect();
            if !self.fill.dir.is_empty() {
                job.fits_dir = self.fill.dir.clone();
            }
            let sets = sets.into_iter().map(|(k, _, have)| (k, have)).collect();
            self.fill.job = Some(Synth { job, sets });
        }
        let p = self.st.jobs.entry(id.to_string()).or_default();
        p.done.clear();
        p.rows_sig.clear();
    }

    /// The job `id` left the run: a Library job or the filler has the
    /// library scanned again, and one that finished is checked against it.
    pub(super) fn synth_over(&mut self, id: &str, status: JobStatus) {
        let Some(s) = self.fill.job.take_if(|s| s.job.id == id) else { return };
        self.fill.asked = Some(self.now);
        self.out.push(Out::LibraryRescan);
        if status == JobStatus::Done && !s.sets.is_empty() {
            self.fill.verify = Some(s);
        }
        if id == FILLER {
            self.fill.tried = None;
            if self.run == RunState::Running {
                self.set_run(RunState::Waiting, "waiting", "no job can run now");
            }
        }
    }

    /// The index after a finished run: some set must have more frames.
    fn verify(&mut self) {
        let (Some(s), Some(lib)) = (self.fill.verify.take(), &self.fill.lib) else { return };
        let rules = &self.plan.settings.library;
        if s.sets.iter().any(|(k, have)| calib::missing(lib, k, 0, self.now, rules).have > *have) {
            return;
        }
        let text = "the frames shot are not in the library: check its folder, and that the rig's camera is the frames' INSTRUME";
        if s.job.id == FILLER {
            self.fill.off = Some(self.st.night.clone());
            self.log(LogLevel::Warn, Some(FILLER), None, "library_no_progress", format!("dark filler off tonight: {text}"));
        } else {
            let p = self.st.jobs.entry(s.job.id.clone()).or_default();
            p.status = JobStatus::Aborted;
            p.last_error = Some(ErrInfo { class: "step".into(), code: "library_no_progress".into(), text: text.into(), t: self.now });
            self.log(LogLevel::Warn, Some(&s.job.id), None, "library_no_progress", format!("not tonight any more: {text}"));
        }
    }

    /// The running filler gives way to a job that can run, or stops when
    /// it was turned off.
    pub(super) fn filler_yield(&mut self) {
        if self.active.as_ref().is_none_or(|a| a.job != FILLER) {
            return;
        }
        let next = self.plan.jobs.iter()
            .find(|j| j.kind == JobKind::Normal && self.why_not(j).is_none())
            .map(|j| j.id.clone());
        let text = match next {
            Some(id) => format!("dark filler stopped: {id} can run"),
            None if self.plan.settings.filler.is_none() => "dark filler turned off".into(),
            None => return,
        };
        self.log(LogLevel::Info, Some(FILLER), None, "filler_yield", text);
        self.deactivate(JobStatus::Idle, true);
    }

    /// Start the filler when the run waits and it may; `true` when it did.
    pub(super) fn try_filler(&mut self) -> bool {
        let Some(gap_min) = self.plan.settings.filler.as_ref().map(|f| f.min_gap_min) else { return false };
        if self.fill.tried.is_some_and(|t| self.now - t < RETRY_MS) {
            return false;
        }
        self.fill.tried = Some(self.now);
        if self.fill.asked.is_some() || self.filler_off() {
            return false;
        }
        let Some(rig) = self.world.profile.as_ref().and_then(|p| self.plan.rigs.iter().find(|r| r.profile == *p)) else {
            return false;
        };
        if rig.cap.is_none() && rig.camera_has_shutter != Some(true) {
            return false;
        }
        let profile = rig.profile.clone();
        let now = self.now;
        if self.st.jobs.get(FILLER).is_some_and(|p| p.status == JobStatus::Aborted || p.cooldown_until.is_some_and(|c| c > now)) {
            return false;
        }
        let short = self.short(&profile);
        let most = |kind: Option<CalKind>| {
            short.iter().filter(|s| kind.is_none_or(|k| s.0.kind == k)).min_by_key(|s| Reverse(s.1)).cloned()
        };
        let Some((key, missing, have)) = most(Some(CalKind::Bias)).or_else(|| most(None)) else { return false };
        // No job may become eligible within the gap.
        let end = now + gap_min as i64 * 60_000;
        let mut t = now;
        loop {
            t = (t + GAP_SAMPLE_MS).min(end);
            if self.plan.jobs.iter().any(|j| j.kind == JobKind::Normal && self.why_not_at(j, t).is_none()) {
                return false;
            }
            if t >= end {
                break;
            }
        }
        if !self.later_window() {
            return false;
        }
        let frame = key.frame(batch(key.exposure.unwrap_or(calib::BIAS_EXPOSURE), missing));
        let what = format!("{} × {} s {:?} ({missing} missing)", frame.count, frame.exposure, frame.kind);
        let job = Job {
            id: FILLER.into(),
            name: "Dark filler".into(),
            rig: profile,
            kind: JobKind::Library,
            steps: vec![Step::new(StepKind::Capture)],
            frames: vec![frame],
            fits_dir: self.fill.dir.clone(),
            ..Job::default()
        };
        self.fill.job = Some(Synth { job, sets: vec![(key, have)] });
        self.log(LogLevel::Info, Some(FILLER), None, "filler", format!("dark filler: {what}; no job for {gap_min} min"));
        self.start_job(FILLER);
        self.set_run(RunState::Running, "filler", "dark filler: shooting missing calibration frames");
        self.drive(None);
        true
    }
}
