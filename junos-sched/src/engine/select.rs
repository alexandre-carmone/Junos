//! Which job runs, and when the night is over.
//!
//! List order is priority. A job is eligible when it is enabled, not done,
//! aborted or in error, valid, not cooling down, on the running KStars
//! profile, with junos-guider attached when it guides the job, and its
//! constraints hold ([`constraint`]): the time window, the
//! sun below `light_sun_alt` for a light job with `dark`, the target above
//! `min_alt`, above the horizon and KStars' artificial one
//! (`artificial_horizon_get`, asked on each online edge and Start), and far
//! enough from the Moon. A Library job also waits for a library index
//! (`filler.rs`); with nothing eligible, the dark filler may run there.
//!
//! The running job's constraints are checked again after each batch, after
//! a plan save and every minute: one that stops holding, or the job turned
//! off, stops the job (`capture_stop`, the engine's own, and junos-guider's
//! `stop_capture`) and leaves it idle — a condition, not an abort, so it may
//! run again when it holds. The night ends at dawn (the sun rising past
//! `dawn_sun_alt`), or once nothing could run before it: guiding stops, the
//! mount parks with `park_at_end`, the run is stopped. The mount parking or
//! reporting an error on its own during the run parks the rig safely.

use super::flats;
use super::sky::sep_deg;
use super::steps::StepRun;
use super::{night_of, Engine, JobStatus, LogLevel, Phase, RunState};
use crate::astro::astro::{eq_to_altaz, gmst_deg, lst_deg};
use crate::astro::coords::J2000;
use crate::astro::ephemeris::moon;
use crate::astro::horizon::HorizonMask;
use crate::astro::twilight::{sun_alt, sun_crossing, Crossing};
use crate::model::{FrameKind, Job, JobKind, Settings, StepKind};

/// The running job and the night are checked this often.
pub const CHECK_MS: i64 = 60_000;
/// Looking for a later window, the night is sampled this often.
const SAMPLE_MS: i64 = 600_000;

pub fn jd_of(ms: i64) -> f64 {
    ms as f64 / 86_400_000.0 + 2_440_587.5
}

pub fn ms_of(jd: f64) -> i64 {
    ((jd - 2_440_587.5) * 86_400_000.0) as i64
}

/// Why `job`'s constraints keep it from running at `t` (unix ms), or `None`
/// when they hold. `site` is (latitude, longitude east).
pub fn constraint(
    job: &Job,
    t: i64,
    site: Option<(f64, f64)>,
    horizon: Option<&HorizonMask>,
    settings: &Settings,
) -> Option<&'static str> {
    let c = &job.constraints;
    if c.end_before.is_some_and(|e| t >= e) {
        return Some("too_late");
    }
    if c.start_after.is_some_and(|s| t < s) {
        return Some("too_early");
    }
    if let Some(why) = flats::sky_constraint(job, t, site) {
        return why;
    }
    let dark = c.dark && job.frames.iter().any(|f| f.kind == FrameKind::Light);
    let target = job.target.as_ref().filter(|_| c.min_alt.is_some() || c.horizon || c.moon_sep.is_some());
    if !dark && target.is_none() {
        return None;
    }
    let Some((lat, lon)) = site else { return Some("no_site") };
    let jd = jd_of(t);
    if dark && sun_alt(jd, lat, lon) > settings.light_sun_alt {
        return Some("daylight");
    }
    let target = target?;
    let pos = J2000::new(target.ra_h * 15.0, target.dec_deg).to_jnow(jd);
    let (alt, az) = eq_to_altaz(pos.ra_deg, pos.dec_deg, lst_deg(gmst_deg(jd), lon), lat);
    if c.min_alt.is_some_and(|m| alt < m) {
        return Some("below_alt");
    }
    if c.horizon && (alt < 0.0 || horizon.is_some_and(|h| h.blocks(az, alt))) {
        return Some("horizon");
    }
    if let Some(min) = c.moon_sep {
        let m = moon(jd).jnow;
        if sep_deg((m.ra_deg, m.dec_deg), (pos.ra_deg, pos.dec_deg)) < min {
            return Some("moon");
        }
    }
    None
}

/// The sun has risen past `dawn_sun_alt` and is still rising: the night is
/// over.
pub fn is_dawn(t: i64, (lat, lon): (f64, f64), settings: &Settings) -> bool {
    let jd = jd_of(t);
    let alt = sun_alt(jd, lat, lon);
    alt > settings.dawn_sun_alt && alt > sun_alt(jd - 10.0 / 1440.0, lat, lon)
}

impl Engine {
    /// Why a job can't run now; `None` when it can.
    pub(super) fn why_not(&self, job: &Job) -> Option<&'static str> {
        self.why_not_at(job, self.now)
    }

    pub(super) fn why_not_at(&self, job: &Job, t: i64) -> Option<&'static str> {
        let prog = self.st.jobs.get(&job.id);
        if !job.enabled {
            return Some("disabled");
        }
        match prog.map(|p| p.status) {
            Some(JobStatus::Done) => return Some("done"),
            Some(JobStatus::Aborted) => return Some("aborted"),
            Some(JobStatus::Error) => return Some("error"),
            _ => {}
        }
        if self.invalid.contains(&job.id) {
            return Some("invalid");
        }
        // Its rows come from the library index (`filler.rs`).
        if job.kind == JobKind::Library && self.library_wait() {
            return Some("library_scan");
        }
        if prog.and_then(|p| p.cooldown_until).is_some_and(|c| c > t) {
            return Some("cooling");
        }
        if prog.and_then(|p| p.sky_until).is_some_and(|u| u > t) {
            return Some("sky_wait");
        }
        if self.after_dawn(job, t) {
            return Some("dawn");
        }
        if !self.world.attached {
            return Some("kstars_away");
        }
        if !self.world.online {
            return Some("ekos_offline");
        }
        match &self.world.profile {
            None => return Some("profile_unknown"),
            Some(p) if *p != job.rig => return Some("other_profile"),
            _ => {}
        }
        if self.guider_away(job) {
            return Some("guider_away");
        }
        self.constraints(job, t)
    }

    fn constraints(&self, job: &Job, t: i64) -> Option<&'static str> {
        constraint(job, t, self.world.site, self.world.horizon.as_ref(), &self.plan.settings)
    }

    fn finished(why: Option<&str>) -> bool {
        matches!(why, Some("disabled" | "done" | "aborted" | "error" | "invalid"))
    }

    /// Start a job when the run has none.
    pub(super) fn pump(&mut self) {
        self.filler_yield();
        if !matches!(self.run, RunState::Running | RunState::Waiting) || self.active.is_some() {
            return;
        }
        let prefer = self.st.active.clone();
        let pick = prefer
            .and_then(|id| self.plan.jobs.iter().find(|j| j.id == id))
            .filter(|j| self.why_not(j).is_none())
            .or_else(|| self.job_order().into_iter().find(|j| self.why_not(j).is_none()))
            .map(|j| j.id.clone());
        match pick {
            Some(id) => {
                self.start_job(&id);
                // A step may be over at once (a mount already unparked).
                self.drive(None);
            }
            None if self.plan.jobs.iter().all(|j| Self::finished(self.why_not(j))) => {
                self.end_night("all_done", "all jobs are finished");
            }
            // KStars' profile is asked on each online edge: no job is known
            // to be unable to run before its answer.
            None if self.world.profile.is_none() => {}
            None if self.try_filler() => {}
            None => {
                if self.run != RunState::Waiting {
                    self.log(LogLevel::Info, None, None, "waiting", "no job can run now");
                }
                self.set_run(RunState::Waiting, "waiting", "no job can run now");
            }
        }
    }

    /// The minute's checks: the running job's constraints, then the night.
    pub(super) fn check(&mut self) {
        self.check_active();
        // A run suspended by a link loss ends with its night (a restart's
        // wait has its own deadline).
        if self.run == RunState::Suspended && self.susp.as_ref().is_some_and(|s| !s.restart) && self.night_ended() {
            self.susp = None;
            return self.end_night("night_over", "the night ended while KStars was away");
        }
        if !matches!(self.run, RunState::Running | RunState::Waiting) {
            return;
        }
        if self.world.site.is_some_and(|s| is_dawn(self.now, s, &self.plan.settings)) && !self.dawn_flats() {
            return self.end_night("dawn", "dawn");
        }
        if self.run == RunState::Waiting && self.active.is_none() && !self.later_window() {
            self.end_night("night_over", "nothing left to run tonight");
        }
    }

    /// Stop the running job when it was turned off or its constraints no
    /// longer hold.
    pub(super) fn check_active(&mut self) {
        let Some(job) = self.active_job() else { return };
        let off = self.plan.jobs.iter().any(|j| j.id == job.id && !j.enabled);
        let Some(code) = (if off { Some("disabled") } else { self.constraints(job, self.now) }) else { return };
        let id = job.id.clone();
        self.log(LogLevel::Info, Some(&id), None, "condition", format!("stopped: {code}; it runs again once its constraints hold"));
        self.deactivate(JobStatus::Idle, true);
        self.stop_capture();
        self.stop_guider();
    }

    /// While suspended: another night began, or dawn came with no sky flats
    /// ahead. (Before dawn the jobs can't be judged: KStars is away.)
    fn night_ended(&self) -> bool {
        if night_of(self.now, self.cfg.utc_offset_min) != self.st.night {
            return true;
        }
        self.world.site.is_some_and(|s| is_dawn(self.now, s, &self.plan.settings)) && !self.dawn_flats_ahead()
    }

    /// Some job could still run before dawn.
    pub(super) fn later_window(&self) -> bool {
        let Some((lat, lon)) = self.world.site else { return true };
        let jd = jd_of(self.now);
        let dawn = sun_crossing(jd, jd + 1.0, lat, lon, self.dawn_alt(), Crossing::Rising)
            .map_or(self.now + 86_400_000, ms_of);
        let mut t = self.now + SAMPLE_MS;
        while t < dawn {
            let open = self.plan.jobs.iter().any(|j| {
                matches!(self.why_not_at(j, t), None | Some("profile_unknown" | "kstars_away" | "ekos_offline" | "guider_away"))
            });
            if open {
                return true;
            }
            t += SAMPLE_MS;
        }
        false
    }

    /// The night is over: stop everything, park with `park_at_end`.
    fn end_night(&mut self, code: &'static str, reason: &str) {
        self.deactivate(JobStatus::Idle, true);
        self.stop_all();
        self.end_run(code, reason);
    }

    /// The mount parking during a sky step, or reporting an error outside a
    /// slew, without the engine asking: park the rig safely (a park tapped
    /// in a browser pauses the run instead).
    pub(super) fn mount_safety(&mut self, status: &str) {
        if !matches!(self.run, RunState::Running | RunState::Waiting) {
            return;
        }
        let (sky, slewing) = self.mount_use();
        match status.split_whitespace().next().unwrap_or("") {
            "Parked" if sky => {
                if self.user_stop.is_some_and(|t| self.now - t <= super::USER_STOP_MS) {
                    self.pause("browser_park", "the mount was parked from a browser", LogLevel::Warn);
                } else {
                    self.safe_park("mount_parked", "the mount parked by itself");
                }
            }
            "Error" if !slewing => self.safe_park("mount_error", "the mount reports an error"),
            _ => {}
        }
    }

    /// (the active step looks at the sky, the active step moves the mount).
    fn mount_use(&self) -> (bool, bool) {
        let (Some(a), Some(job), Some(kind)) = (&self.active, self.active_job(), self.step_kind()) else {
            return (false, false);
        };
        // `on_fail: park_and_wait` parks the mount itself.
        if matches!(a.phase, Phase::ParkWait { .. }) {
            return (false, true);
        }
        let light_left = job.frames.iter().enumerate().any(|(i, f)| {
            f.kind == FrameKind::Light && self.st.jobs.get(&job.id).is_none_or(|p| p.done.get(i).copied().unwrap_or(0) < f.count)
        });
        let sky = match kind {
            StepKind::Track | StepKind::Align | StepKind::Focus | StepKind::Guide => true,
            StepKind::Capture => light_left,
            _ => false,
        };
        let run_moves = match &a.phase {
            Phase::Run(run) | Phase::Recover { run, .. } => run.moves_mount(),
            _ => false,
        };
        let slewing = run_moves || matches!(kind, StepKind::Track | StepKind::Park | StepKind::Unpark);
        (sky, slewing)
    }
}

impl StepRun {
    /// The attempt slews, parks or unparks the mount.
    pub fn moves_mount(&self) -> bool {
        match self {
            StepRun::Track(_) | StepRun::Mount(_) => true,
            StepRun::Align(a) => a.tracking(),
            _ => false,
        }
    }
}
