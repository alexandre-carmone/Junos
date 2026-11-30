//! The scheduler's plan: rigs, jobs, their ordered steps with an error policy
//! each, and their frames; `validate` checks a plan before it is saved or
//! run (the browser shows the issues, the server enforces them).
//!
//! JSON shape (the browser builds it by hand with `serde_json::json!`):
//! - structs are objects with snake_case keys; a missing key takes its
//!   default (`#[serde(default)]`), so an older or partial plan still loads;
//! - enums with data — `StepKind`, `Recovery`, `OnFail`, `FlatSource`,
//!   `Guider` — are objects tagged by `"type"` in snake_case, their fields
//!   beside the tag: `{"type":"wait","s":30}`, `{"type":"track"}`,
//!   `{"type":"abort_job","cooldown_min":20}`;
//! - plain enums — `FrameKind`, `JobKind`, `Level` — are snake_case strings;
//! - times (`start_after`, `end_before`) are unix milliseconds.
//!
//! ```json
//! {"rev": 3,
//!  "rigs": [{"profile": "Simulators", "camera": "CCD Simulator", "guider": {"type": "ekos"}}],
//!  "jobs": [{"id": "m31", "name": "M 31", "rig": "Simulators",
//!            "target": {"name": "M 31", "ra_h": 0.712, "dec_deg": 41.27},
//!            "steps": [{"kind": {"type": "track"}},
//!                      {"kind": {"type": "capture"},
//!                       "policy": {"retries": 3, "on_fail": {"type": "abort_job", "cooldown_min": 20}}}],
//!            "frames": [{"kind": "light", "filter": "Ha", "exposure": 300, "count": 12, "gain": 100}]}]}
//! ```

use serde::{Deserialize, Serialize};

use crate::esq::{EsqHead, EsqRow, FlatDuration, PreAction};

/// The whole plan, saved as `plan.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    /// Bumped by the server on each save; a save from an older one is refused.
    pub rev:      u64,
    pub settings: Settings,
    pub rigs:     Vec<Rig>,
    /// In priority order.
    pub jobs:     Vec<Job>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Light jobs with the `dark` constraint wait for the sun below this, °.
    pub light_sun_alt:          f64,
    /// Park the mount when the night ends.
    pub park_at_end:            bool,
    /// The night ends when the sun rises past this, °.
    pub dawn_sun_alt:           f64,
    /// A job that aborted this many times is done for the night.
    pub max_aborts_per_job:     u32,
    /// This many aborts in a row, whatever the job, park the rig and end the run.
    pub max_consecutive_aborts: u32,
    /// Fill idle time with missing darks and bias; `None` is off.
    pub filler:                 Option<Filler>,
    pub library:                LibraryRules,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            light_sun_alt:          -12.0,
            park_at_end:            true,
            dawn_sun_alt:           -6.0,
            max_aborts_per_job:     3,
            max_consecutive_aborts: 3,
            filler:                 None,
            library:                LibraryRules::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filler {
    /// Only when the next light job is at least this far away, minutes.
    pub min_gap_min: u32,
}

impl Default for Filler {
    fn default() -> Self {
        Self { min_gap_min: 15 }
    }
}

/// The calibration library: how many darks and bias a set needs, and when a
/// library frame still matches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryRules {
    /// The library folder; empty means `<captures>/Calibration` (the server
    /// resolves it).
    pub dir:          String,
    /// Frames per dark set.
    pub darks:        u32,
    /// Frames per bias set.
    pub bias:         u32,
    /// Older frames don't count.
    pub max_age_days: u32,
    /// Sensor temperature tolerance, °C.
    pub temp_tol:     f64,
}

impl Default for LibraryRules {
    fn default() -> Self {
        Self { dir: String::new(), darks: 20, bias: 50, max_age_days: 90, temp_tol: 1.0 }
    }
}

/// One rig, keyed by the KStars profile that runs it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rig {
    /// The KStars equipment profile; `Job::rig` names it.
    pub profile:            String,
    /// The camera's INDI name (the FITS `INSTRUME`).
    pub camera:             String,
    pub guider:             Guider,
    /// The dust cap's INDI name, opened before the sky steps.
    pub cap:                Option<String>,
    /// Whether darks can be shot with the camera's own shutter; `None` asks
    /// nothing and lets KStars' dialog decide.
    pub camera_has_shutter: Option<bool>,
    /// The cooler must reach its target within this, minutes.
    pub cooler_timeout_min: u32,
}

impl Default for Rig {
    fn default() -> Self {
        Self {
            profile:            String::new(),
            camera:             String::new(),
            guider:             Guider::default(),
            cap:                None,
            camera_has_shutter: None,
            cooler_timeout_min: 20,
        }
    }
}

/// Who guides: Ekos' Guide module, or junos-guider driven directly.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Guider {
    #[default]
    Ekos,
    Junos {
        /// Dither between batches of this many light frames.
        #[serde(default = "one")]
        dither_every: u32,
        /// Dither amount, px.
        #[serde(default = "three")]
        pixels: f64,
        #[serde(default)]
        ra_only: bool,
        #[serde(default)]
        settle: Settle,
    },
}

fn one() -> u32 { 1 }
fn three() -> f64 { 3.0 }
fn twenty() -> u32 { 20 }

/// PHD2's settle parameters (the native Guide tab's defaults).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settle {
    /// Settled within this distance of the lock, px.
    pub pixels:  f64,
    /// … for this long, s.
    pub time:    u32,
    /// Give up after, s.
    pub timeout: u32,
}

impl Default for Settle {
    fn default() -> Self {
        Self { pixels: 1.5, time: 10, timeout: 60 }
    }
}

/// A Library job's rows are the missing darks and bias, generated at run time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    #[default]
    Normal,
    Library,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Job {
    /// A safe slug, `[A-Za-z0-9_-]{1,64}`: it names the job's `.esq`.
    pub id:          String,
    pub name:        String,
    pub enabled:     bool,
    /// The `Rig::profile` it runs on.
    pub rig:         String,
    /// `None` for a calibration job.
    pub target:      Option<Target>,
    pub kind:        JobKind,
    /// Run in this order.
    pub steps:       Vec<Step>,
    pub head:        EsqHead,
    pub frames:      Vec<Frame>,
    /// Where KStars writes the frames (`<FITSDirectory>`).
    pub fits_dir:    String,
    pub constraints: Constraints,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            id:          String::new(),
            name:        String::new(),
            enabled:     true,
            rig:         String::new(),
            target:      None,
            kind:        JobKind::Normal,
            steps:       Vec::new(),
            head:        EsqHead::default(),
            frames:      Vec::new(),
            fits_dir:    String::new(),
            constraints: Constraints::default(),
        }
    }
}

/// J2000 coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    #[serde(default)]
    pub name:    String,
    pub ra_h:    f64,
    pub dec_deg: f64,
    /// The camera's position angle for Align, °.
    #[serde(default)]
    pub pa_deg:  Option<f64>,
}

/// One step of a job, with its own error policy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub kind:   StepKind,
    /// `None` takes `Policy::default_for(kind)`.
    #[serde(default)]
    pub policy: Option<Policy>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StepKind {
    Unpark,
    /// Slew to the target and track.
    Track,
    /// Plate solve and correct onto the target.
    Align,
    Focus,
    Guide,
    Capture,
    Park,
    OpenCap,
    Wait { s: u32 },
}

/// What a step does when it fails: `recovery` runs before each retry, then
/// `on_fail` once the retries are spent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    pub retries:       u8,
    /// Wait before a retry, s.
    pub retry_delay_s: u32,
    /// The delay grows with the attempt: `retry_delay_s × attempt`.
    pub backoff:       bool,
    /// The whole step, s; 0 is none (the per-kind inactivity watchdogs
    /// still apply).
    pub timeout_s:     u32,
    /// Run in order before each retry, each with its own default policy and
    /// no recovery of its own. On a Guide step, a `Guide` recovery runs only
    /// before the last retry.
    pub recovery:      Vec<Recovery>,
    pub on_fail:       OnFail,
    /// Capture only (empty elsewhere): run when a capture aborts because
    /// guiding was lost, before resuming.
    pub on_guide_lost: Vec<Recovery>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            retries:       0,
            retry_delay_s: 0,
            backoff:       false,
            timeout_s:     0,
            recovery:      Vec::new(),
            on_fail:       OnFail::default(),
            on_guide_lost: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Recovery {
    Track,
    Align,
    Focus,
    Guide {
        #[serde(default)]
        recalibrate: bool,
    },
    Wait { s: u32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OnFail {
    /// Skip the step; the job goes on.
    Continue,
    /// Abort the job; it may run again tonight after the cooldown.
    AbortJob {
        #[serde(default = "twenty")]
        cooldown_min: u32,
    },
    /// Park, wait, then run the job again from its first step.
    ParkAndWait { min: u32 },
    /// Park safely and end the run.
    Stop,
}

impl Default for OnFail {
    fn default() -> Self {
        OnFail::AbortJob { cooldown_min: 20 }
    }
}

impl Policy {
    /// The policy a step gets when it has none of its own.
    pub fn default_for(kind: &StepKind) -> Policy {
        let abort = OnFail::AbortJob { cooldown_min: 20 };
        let p = |retries, retry_delay_s, timeout_s, on_fail| Policy {
            retries, retry_delay_s, timeout_s, on_fail, ..Policy::default()
        };
        match kind {
            StepKind::Unpark => p(2, 10, 120, OnFail::Stop),
            StepKind::Park => p(2, 10, 300, OnFail::Stop),
            StepKind::Track => p(2, 5, 300, abort),
            StepKind::Align => Policy { recovery: vec![Recovery::Track], ..p(2, 10, 600, abort) },
            StepKind::Focus => p(1, 10, 900, OnFail::Continue),
            StepKind::Guide => Policy {
                backoff: true,
                recovery: vec![Recovery::Guide { recalibrate: true }],
                ..p(2, 10, 600, abort)
            },
            StepKind::Capture => Policy {
                on_guide_lost: vec![Recovery::Guide { recalibrate: false }],
                ..p(3, 5, 0, abort)
            },
            StepKind::OpenCap => p(2, 5, 60, abort),
            StepKind::Wait { .. } => p(0, 0, 0, OnFail::Continue),
        }
    }
}

impl Step {
    pub fn new(kind: StepKind) -> Step {
        Step { kind, policy: None }
    }

    /// The step's own policy, else its kind's default; `on_guide_lost` only
    /// on a Capture.
    pub fn effective_policy(&self) -> Policy {
        let mut p = self.policy.clone().unwrap_or_else(|| Policy::default_for(&self.kind));
        if self.kind != StepKind::Capture {
            p.on_guide_lost.clear();
        }
        p
    }
}

/// The steps a new job starts with: a light job tracks, aligns, focuses and
/// guides before it captures; a calibration job only captures (a wall or sky
/// flat's pointing is the row's `PreAction`).
pub fn default_steps(frames: &[Frame]) -> Vec<Step> {
    let kinds = if frames.iter().any(|f| f.kind == FrameKind::Light) {
        vec![StepKind::Track, StepKind::Align, StepKind::Focus, StepKind::Guide, StepKind::Capture]
    } else {
        vec![StepKind::Capture]
    };
    kinds.into_iter().map(Step::new).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameKind {
    #[default]
    Light,
    Dark,
    Bias,
    Flat,
}

/// One row of a job's sequence: one `.esq` `<Job>`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Frame {
    pub kind:      FrameKind,
    /// A filter wheel label; `None` leaves the wheel alone.
    pub filter:    Option<String>,
    /// Seconds.
    pub exposure:  f64,
    pub count:     u32,
    /// (x, y), written `[1, 1]`.
    pub bin:       (u32, u32),
    pub gain:      Option<f64>,
    pub offset:    Option<f64>,
    /// Cooler target, °C (`<Temperature force='true'>`).
    pub temp:      Option<f64>,
    /// The position in the camera's ISO list.
    pub iso_index: Option<u32>,
    /// A `CCD_CAPTURE_FORMAT` label; `None` keeps the camera's.
    pub format:    Option<String>,
    /// "FITS", "XISF" or "Native".
    pub encoding:  String,
    /// Between frames, s.
    pub delay_s:   u32,
    /// Flat rows only.
    pub flat:      Option<Flat>,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            kind:      FrameKind::Light,
            filter:    None,
            exposure:  0.0,
            count:     1,
            bin:       (1, 1),
            gain:      None,
            offset:    None,
            temp:      None,
            iso_index: None,
            format:    None,
            encoding:  "FITS".into(),
            delay_s:   0,
            flat:      None,
        }
    }
}

impl Frame {
    /// The row's `.esq` `<Job>`, all `count` frames, saved under `fits_dir`
    /// as `Type/Filter/Type_Filter_exposure`. Only lights dither (0: the
    /// Guide module's frequency). A wall flat points the mount first; a sky
    /// flat's pointing depends on the sun, so the caller sets its
    /// `pre_action`.
    pub fn to_esq_row(&self, fits_dir: &str) -> EsqRow {
        let kind = match self.kind {
            FrameKind::Light => "Light",
            FrameKind::Dark => "Dark",
            FrameKind::Bias => "Bias",
            FrameKind::Flat => "Flat",
        };
        let flat = self.flat.as_ref().filter(|_| self.kind == FrameKind::Flat);
        EsqRow {
            exposure: self.exposure,
            format: self.format.clone(),
            encoding: self.encoding.clone(),
            bin_x: self.bin.0,
            bin_y: self.bin.1,
            temperature: self.temp,
            filter: self.filter.clone(),
            frame_type: kind.into(),
            count: self.count,
            delay: self.delay_s,
            guide_dither_per_job: if self.kind == FrameKind::Light { 0 } else { -1 },
            fits_directory: fits_dir.into(),
            iso_index: self.iso_index,
            gain: self.gain,
            offset: self.offset,
            pre_action: match flat.map(|f| &f.source) {
                Some(FlatSource::Wall { az, alt }) => Some(PreAction::Wall { az: *az, alt: *alt }),
                _ => None,
            },
            flat_duration: match flat {
                Some(f) if f.adu > 0.0 => FlatDuration::Adu {
                    value: f.adu,
                    tolerance: f.tol,
                    sky_flat: matches!(f.source, FlatSource::Sky { .. }),
                },
                _ => FlatDuration::Manual,
            },
            ..EsqRow::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Flat {
    pub source: FlatSource,
    /// Target mean ADU; above 0 KStars adapts the exposure, 0 keeps it.
    pub adu:    f64,
    /// ± ADU.
    pub tol:    f64,
}

impl Default for Flat {
    fn default() -> Self {
        Self { source: FlatSource::Panel, adu: 0.0, tol: 1000.0 }
    }
}

/// Where a flat's light comes from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FlatSource {
    /// The rig's light panel (in the KStars optical train).
    #[default]
    Panel,
    /// A lit wall; the mount points there first.
    Wall { az: f64, alt: f64 },
    /// The twilight sky at `alt`° opposite the sun, while the sun is between
    /// `sun_from`° and `sun_to`°; too dark once the exposure passes
    /// `max_exp` s.
    Sky { alt: f64, sun_from: f64, sun_to: f64, max_exp: f64 },
}

/// When a job may run. The defaults constrain nothing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Constraints {
    /// Minimum target altitude, °.
    pub min_alt:     Option<f64>,
    /// Stay above KStars' artificial horizon.
    pub horizon:     bool,
    /// Only while the sun is below `Settings::light_sun_alt`.
    pub dark:        bool,
    /// Minimum Moon separation, °.
    pub moon_sep:    Option<f64>,
    /// Unix ms.
    pub start_after: Option<i64>,
    /// Unix ms.
    pub end_before:  Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Error,
    Warning,
}

/// One validation finding; an `Error` blocks the save, a `Warning` doesn't.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Issue {
    /// The job's id; `None` for the plan itself.
    pub job:   Option<String>,
    pub level: Level,
    /// Stable, for the browser's translations.
    pub code:  &'static str,
    /// English, for logs.
    pub text:  String,
}

/// `[A-Za-z0-9_-]{1,64}`.
pub fn is_safe_slug(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Every problem in the plan, errors and warnings, in plan order.
pub fn validate(plan: &Plan) -> Vec<Issue> {
    let mut out = Vec::new();
    let mut push = |job: Option<&str>, level, code, text: String| {
        out.push(Issue { job: job.map(str::to_string), level, code, text });
    };
    for (i, rig) in plan.rigs.iter().enumerate() {
        if plan.rigs[..i].iter().any(|r| r.profile == rig.profile) {
            push(None, Level::Error, "rig_duplicate", format!("two rigs for profile '{}'", rig.profile));
        }
    }
    for (i, job) in plan.jobs.iter().enumerate() {
        let id = Some(job.id.as_str());
        if !is_safe_slug(&job.id) {
            push(id, Level::Error, "job_id", format!("job id '{}' is not [A-Za-z0-9_-]{{1,64}}", job.id));
        }
        if plan.jobs[..i].iter().any(|j| j.id == job.id) {
            push(id, Level::Error, "job_id_duplicate", format!("job id '{}' is used twice", job.id));
        }
        if job.id == crate::engine::FILLER {
            push(id, Level::Error, "job_id_reserved", format!("job id '{}' is the dark filler's", job.id));
        }
        let rig = plan.rigs.iter().find(|r| r.profile == job.rig);
        if rig.is_none() {
            push(id, Level::Error, "rig_missing", format!("no rig for profile '{}'", job.rig));
        }
        let kinds: Vec<&StepKind> = job.steps.iter().map(|s| &s.kind).collect();
        if !kinds.contains(&&StepKind::Capture) {
            push(id, Level::Error, "no_capture", "the job has no Capture step".into());
        }
        if job.target.is_none() {
            for (k, name) in [(StepKind::Track, "Track"), (StepKind::Align, "Align"), (StepKind::Guide, "Guide")] {
                if kinds.contains(&&k) {
                    push(id, Level::Error, "needs_target", format!("{name} needs a target"));
                }
            }
        }
        if job.kind == JobKind::Normal && job.frames.is_empty() {
            push(id, Level::Error, "no_frames", "the job has no frames".into());
        }
        for (n, f) in job.frames.iter().enumerate() {
            let row = n + 1;
            if f.count == 0 {
                push(id, Level::Error, "frame_count", format!("row {row}: count must be at least 1"));
            }
            if !(f.exposure.is_finite() && f.exposure >= 0.0) {
                push(id, Level::Error, "frame_exposure", format!("row {row}: exposure must be 0 s or more"));
            }
            if let Some(Flat { source: FlatSource::Sky { .. }, adu, .. }) = &f.flat {
                if job.frames.len() > 1 {
                    push(id, Level::Error, "sky_flat_alone", format!("row {row}: a sky flat must be the job's only row"));
                }
                if *adu <= 0.0 {
                    push(id, Level::Error, "sky_flat_adu", format!("row {row}: a sky flat needs a target ADU"));
                }
            }
            // KStars slews to the wall and stops tracking (`<PreAction>`,
            // sequencejobstate.cpp:649-664); a light row loaded after it, with
            // no Track between, would expose at the wall.
            let wall = matches!(&f.flat, Some(Flat { source: FlatSource::Wall { .. }, .. }));
            if wall && job.frames[n + 1..].iter().any(|g| g.kind == FrameKind::Light) {
                push(id, Level::Error, "wall_flat_before_light",
                     format!("row {row}: a wall flat must come after the light rows (it points the mount at the wall)"));
            }
        }
        if let Some(guide) = kinds.iter().position(|k| **k == StepKind::Guide) {
            for (k, name) in [(StepKind::Track, "Track"), (StepKind::Align, "Align"), (StepKind::Focus, "Focus")] {
                if kinds[guide + 1..].contains(&&k) {
                    push(id, Level::Warning, "after_guide", format!("{name} after Guide stops guiding"));
                }
            }
        }
        if kinds.contains(&&StepKind::OpenCap) && rig.is_some_and(|r| r.cap.is_none()) {
            push(id, Level::Warning, "open_cap_no_cap", "OpenCap but the rig has no cap".into());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rig() -> Rig {
        Rig { profile: "Sim".into(), camera: "CCD Simulator".into(), ..Rig::default() }
    }

    fn light_job(id: &str) -> Job {
        let frames = vec![Frame { filter: Some("Ha".into()), exposure: 300.0, count: 10, ..Frame::default() }];
        Job {
            id: id.into(),
            name: id.into(),
            rig: "Sim".into(),
            target: Some(Target { name: "M 31".into(), ra_h: 0.712, dec_deg: 41.27, pa_deg: None }),
            steps: default_steps(&frames),
            frames,
            ..Job::default()
        }
    }

    fn plan(jobs: Vec<Job>) -> Plan {
        Plan { rigs: vec![rig()], jobs, ..Plan::default() }
    }

    fn codes(plan: &Plan) -> Vec<(Level, &'static str)> {
        validate(plan).into_iter().map(|i| (i.level, i.code)).collect()
    }

    #[test]
    fn serde_round_trip() {
        let mut p = plan(vec![light_job("m31")]);
        p.rev = 7;
        p.settings.filler = Some(Filler::default());
        p.rigs[0].guider = Guider::Junos { dither_every: 2, pixels: 4.0, ra_only: true, settle: Settle::default() };
        p.rigs[0].cap = Some("Flip Flat".into());
        p.jobs[0].steps[1].policy = Some(Policy {
            recovery: vec![Recovery::Wait { s: 30 }, Recovery::Guide { recalibrate: true }],
            on_fail: OnFail::ParkAndWait { min: 15 },
            ..Policy::default_for(&StepKind::Align)
        });
        p.jobs[0].steps.push(Step::new(StepKind::Wait { s: 60 }));
        p.jobs[0].frames.push(Frame {
            kind: FrameKind::Flat,
            temp: Some(-10.0),
            flat: Some(Flat { source: FlatSource::Wall { az: 90.0, alt: 20.0 }, adu: 25000.0, tol: 500.0 }),
            ..Frame::default()
        });
        p.jobs[0].constraints = Constraints { min_alt: Some(30.0), horizon: true, dark: true, moon_sep: Some(40.0),
                                              start_after: Some(1_764_000_000_000), end_before: None };
        let text = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<Plan>(&text).unwrap(), p);
    }

    #[test]
    fn hand_written_json_parses() {
        let v = json!({
            "rev": 3,
            "rigs": [{"profile": "Sim", "camera": "CCD Simulator",
                      "guider": {"type": "junos", "dither_every": 3}}],
            "jobs": [
                {"id": "m31", "name": "M 31", "rig": "Sim",
                 "target": {"name": "M 31", "ra_h": 0.712, "dec_deg": 41.27},
                 "steps": [{"kind": {"type": "track"}},
                           {"kind": {"type": "wait", "s": 30}},
                           {"kind": {"type": "capture"},
                            "policy": {"retries": 1, "on_fail": {"type": "abort_job"},
                                       "on_guide_lost": [{"type": "guide"}]}}],
                 "frames": [{"kind": "light", "filter": "Ha", "exposure": 300, "count": 12, "gain": 100, "bin": [2, 2]}]},
                {"id": "flats", "rig": "Sim", "enabled": false,
                 "steps": [{"kind": {"type": "capture"}}],
                 "frames": [{"kind": "flat", "filter": "L",
                             "flat": {"source": {"type": "sky", "alt": 75, "sun_from": -2, "sun_to": -9, "max_exp": 10},
                                      "adu": 25000}}]}
            ]
        });
        let p: Plan = serde_json::from_value(v).unwrap();
        assert_eq!(p.settings, Settings::default());
        assert_eq!(p.rigs[0].guider, Guider::Junos { dither_every: 3, pixels: 3.0, ra_only: false, settle: Settle::default() });
        assert_eq!(p.rigs[0].cooler_timeout_min, 20);
        let m31 = &p.jobs[0];
        assert!(m31.enabled);
        assert_eq!(m31.steps[1].kind, StepKind::Wait { s: 30 });
        let capture = m31.steps[2].effective_policy();
        assert_eq!((capture.retries, &capture.on_fail), (1, &OnFail::AbortJob { cooldown_min: 20 }));
        assert_eq!(capture.on_guide_lost, vec![Recovery::Guide { recalibrate: false }]);
        let f = &m31.frames[0];
        assert_eq!((f.exposure, f.count, f.bin, f.gain, f.encoding.as_str()), (300.0, 12, (2, 2), Some(100.0), "FITS"));
        let flats = &p.jobs[1];
        assert!(!flats.enabled && flats.target.is_none());
        assert_eq!(flats.frames[0].flat.as_ref().unwrap().tol, 1000.0);
        assert!(validate(&p).is_empty(), "{:?}", validate(&p));
    }

    #[test]
    fn unknown_tags_are_refused() {
        assert!(serde_json::from_value::<Step>(json!({"kind": {"type": "dance"}})).is_err());
    }

    #[test]
    fn policy_defaults() {
        use StepKind::*;
        let table = [
            (Unpark, 2, 10, false, OnFail::Stop),
            (Park, 2, 10, false, OnFail::Stop),
            (Track, 2, 5, false, OnFail::AbortJob { cooldown_min: 20 }),
            (Align, 2, 10, false, OnFail::AbortJob { cooldown_min: 20 }),
            (Focus, 1, 10, false, OnFail::Continue),
            (Guide, 2, 10, true, OnFail::AbortJob { cooldown_min: 20 }),
            (Capture, 3, 5, false, OnFail::AbortJob { cooldown_min: 20 }),
            (OpenCap, 2, 5, false, OnFail::AbortJob { cooldown_min: 20 }),
        ];
        for (kind, retries, delay, backoff, on_fail) in table {
            let p = Policy::default_for(&kind);
            assert_eq!((p.retries, p.retry_delay_s, p.backoff, &p.on_fail), (retries, delay, backoff, &on_fail), "{kind:?}");
        }
        assert_eq!(Policy::default_for(&Align).recovery, vec![Recovery::Track]);
        assert_eq!(Policy::default_for(&Guide).recovery, vec![Recovery::Guide { recalibrate: true }]);
        assert_eq!(Policy::default_for(&Capture).on_guide_lost, vec![Recovery::Guide { recalibrate: false }]);
        assert!(Policy::default_for(&Track).recovery.is_empty());

        // A step's own policy wins; on_guide_lost stays a Capture's.
        let own = Policy { retries: 5, on_guide_lost: vec![Recovery::Focus], ..Policy::default() };
        let focus = Step { kind: Focus, policy: Some(own.clone()) };
        assert_eq!(focus.effective_policy(), Policy { on_guide_lost: vec![], ..own.clone() });
        assert_eq!(Step { kind: Capture, policy: Some(own.clone()) }.effective_policy(), own);
        assert_eq!(Step::new(Focus).effective_policy(), Policy::default_for(&Focus));
    }

    #[test]
    fn default_steps_by_frames() {
        let kinds = |frames: &[Frame]| default_steps(frames).into_iter().map(|s| s.kind).collect::<Vec<_>>();
        let light = Frame::default();
        let dark = Frame { kind: FrameKind::Dark, ..Frame::default() };
        assert_eq!(kinds(&[dark.clone(), light]),
                   vec![StepKind::Track, StepKind::Align, StepKind::Focus, StepKind::Guide, StepKind::Capture]);
        assert_eq!(kinds(&[dark]), vec![StepKind::Capture]);
        assert!(default_steps(&[]).iter().all(|s| s.policy.is_none()));
    }

    #[test]
    fn validation_table() {
        use Level::*;
        // (what changes, the issues it gives)
        type Edit = fn(&mut Plan);
        let cases: [(&str, Edit, Vec<(Level, &str)>); 17] = [
            ("valid", |_| {}, vec![]),
            ("bad id", |p| p.jobs[0].id = "m 31".into(), vec![(Error, "job_id")]),
            ("long id", |p| p.jobs[0].id = "a".repeat(65), vec![(Error, "job_id")]),
            ("duplicate id", |p| p.jobs.push(light_job("m31")), vec![(Error, "job_id_duplicate")]),
            ("reserved id", |p| p.jobs[0].id = "filler".into(), vec![(Error, "job_id_reserved")]),
            ("no rig", |p| p.jobs[0].rig = "Other".into(), vec![(Error, "rig_missing")]),
            ("duplicate rig", |p| p.rigs.push(rig()), vec![(Error, "rig_duplicate")]),
            ("no capture", |p| { p.jobs[0].steps.pop(); }, vec![(Error, "no_capture")]),
            ("no target", |p| p.jobs[0].target = None,
             vec![(Error, "needs_target"), (Error, "needs_target"), (Error, "needs_target")]),
            ("no frames", |p| p.jobs[0].frames.clear(), vec![(Error, "no_frames")]),
            ("library without frames", |p| { p.jobs[0].frames.clear(); p.jobs[0].kind = JobKind::Library; }, vec![]),
            ("zero count, negative exposure", |p| { p.jobs[0].frames[0].count = 0; p.jobs[0].frames[0].exposure = -1.0; },
             vec![(Error, "frame_count"), (Error, "frame_exposure")]),
            ("sky flat with another row, no ADU", |p| {
                let sky = FlatSource::Sky { alt: 75.0, sun_from: -2.0, sun_to: -9.0, max_exp: 10.0 };
                p.jobs[0].frames.push(Frame { kind: FrameKind::Flat, flat: Some(Flat { source: sky, ..Flat::default() }),
                                              ..Frame::default() });
            }, vec![(Error, "sky_flat_alone"), (Error, "sky_flat_adu")]),
            ("wall flat before a light row", |p| {
                let wall = Flat { source: FlatSource::Wall { az: 90.0, alt: 20.0 }, ..Flat::default() };
                p.jobs[0].frames.insert(0, Frame { kind: FrameKind::Flat, flat: Some(wall), ..Frame::default() });
            }, vec![(Error, "wall_flat_before_light")]),
            ("align and focus after guide", |p| {
                p.jobs[0].steps.push(Step::new(StepKind::Align));
                p.jobs[0].steps.push(Step::new(StepKind::Focus));
            }, vec![(Warning, "after_guide"), (Warning, "after_guide")]),
            ("open cap without a cap", |p| p.jobs[0].steps.insert(0, Step::new(StepKind::OpenCap)),
             vec![(Warning, "open_cap_no_cap")]),
            ("open cap with a cap", |p| {
                p.rigs[0].cap = Some("Flip Flat".into());
                p.jobs[0].steps.insert(0, Step::new(StepKind::OpenCap));
            }, vec![]),
        ];
        for (name, edit, want) in cases {
            let mut p = plan(vec![light_job("m31")]);
            edit(&mut p);
            assert_eq!(codes(&p), want, "{name}");
        }
    }

    #[test]
    fn frames_to_esq_rows() {
        let light = Frame { filter: Some("Ha".into()), exposure: 300.0, count: 12, bin: (2, 2), gain: Some(100.0),
                            temp: Some(-10.0), delay_s: 2, ..Frame::default() };
        assert_eq!(light.to_esq_row("/caps/m31"), EsqRow {
            exposure: 300.0, filter: Some("Ha".into()), count: 12, bin_x: 2, bin_y: 2, gain: Some(100.0),
            temperature: Some(-10.0), delay: 2, fits_directory: "/caps/m31".into(), ..EsqRow::default()
        });
        let dark = Frame { kind: FrameKind::Dark, ..Frame::default() }.to_esq_row("");
        assert_eq!((dark.frame_type.as_str(), dark.guide_dither_per_job), ("Dark", -1));

        let flat = |source, adu| Frame { kind: FrameKind::Flat, flat: Some(Flat { source, adu, tol: 500.0 }),
                                         ..Frame::default() }.to_esq_row("");
        let panel = flat(FlatSource::Panel, 0.0);
        assert_eq!((panel.pre_action, panel.flat_duration), (None, FlatDuration::Manual));
        let wall = flat(FlatSource::Wall { az: 90.0, alt: 20.0 }, 25000.0);
        assert_eq!(wall.pre_action, Some(PreAction::Wall { az: 90.0, alt: 20.0 }));
        assert_eq!(wall.flat_duration, FlatDuration::Adu { value: 25000.0, tolerance: 500.0, sky_flat: false });
        let sky = flat(FlatSource::Sky { alt: 75.0, sun_from: -2.0, sun_to: -9.0, max_exp: 10.0 }, 25000.0);
        assert_eq!(sky.pre_action, None);
        assert_eq!(sky.flat_duration, FlatDuration::Adu { value: 25000.0, tolerance: 500.0, sky_flat: true });
    }

    #[test]
    fn a_calibration_job_needs_no_target() {
        let frames = vec![Frame { kind: FrameKind::Dark, exposure: 300.0, count: 20, ..Frame::default() }];
        let job = Job { id: "darks".into(), rig: "Sim".into(), steps: default_steps(&frames), frames, ..Job::default() };
        assert!(validate(&plan(vec![job])).is_empty());
    }

    #[test]
    fn issues_carry_the_job() {
        let mut p = plan(vec![light_job("m31"), light_job("m42")]);
        p.jobs[1].steps.clear();
        let issues = validate(&p);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].job.as_deref(), Some("m42"));
        assert_eq!(serde_json::to_value(&issues[0]).unwrap()["level"], "error");
    }
}
