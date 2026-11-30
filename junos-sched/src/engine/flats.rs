//! Wall and sky flats.
//!
//! Both point the mount through the row's `.esq` `<PreAction>` WALL
//! (`Frame::to_esq_row` writes a wall's own Az/Alt). What KStars does with it
//! (verified in the fork, sequencejobstate.cpp:444-700, 1120-1145): unpark
//! the mount if parked, slew to the Az/Alt (converted to RA/Dec at the slew),
//! turn tracking off once it tracks there, light a light box if the train
//! has one; then for a flat, a train with both a cap and a light box parks
//! the cap and lights the panel (the wall is then moot), a wall with neither
//! goes straight on — no "cover the telescope" question on that path, so
//! nothing for `Engine::on_dialog`. A sky flat (`<SkyFlat>true`) opens the
//! cap and turns the light off instead (`checkDustCapReady(FRAME_LIGHT)`).
//! The mount is left untracked: the next Track's `mount_goto_rade` slews
//! with `ON_COORD_SET` TRACK (indimount.cpp:970), which tracks again. A light
//! row loads with no Track before it, so `validate` refuses a wall flat row
//! followed by a light one in its job (`wall_flat_before_light`).
//!
//! A sky flat job is its one row (`validate`: alone in its job), one filter:
//! several filters are several jobs. It runs while the sun stands between
//! `sun_from` and `sun_to`, at dusk going down or at dawn coming up
//! ([`sky_constraint`]), whatever its `dark` and `min_alt` constraints say;
//! the night does not end at `dawn_sun_alt` while one can still run, now or
//! later in its dawn window (a window above `dawn_sun_alt` included), and
//! past `dawn_sun_alt` nothing else runs.
//! Several sky flat jobs run in list order at dusk, in reverse at dawn
//! (the sky brightening, the filter that needs the most light goes last)
//! ([`Engine::job_order`]). Each batch is all the row has left, pointed
//! opposite the sun at `alt` as computed when it loads.
//!
//! KStars' ADU loop for sky flats (cameraprocess.cpp:2480-2620, 2973):
//! each frame's exposure is refitted from the last two, clamped to the
//! camera's range, never stopped at a limit nor by the stall detector — it
//! would chase a sky too dark or too bright for ever. `new_capture_state`
//! carries the exposure it is taking as `expr` (`SJ_Exposure`,
//! manager.cpp:3452) with each countdown; frames out of tolerance don't
//! raise `seqv`. So [`SkyWatch`]:
//! - `expr` past `max_exp`: the sky is too dark. The job stops (not an
//!   abort) and waits (`JobProgress::sky_until`): at dusk for the next
//!   twilight (the end of this one's window), at dawn 5 min, since the sky
//!   only brightens.
//! - No frame for 3 min while `expr` sits at the lowest it reached: the sky
//!   is too bright. At dusk it only darkens, so the batch goes on; at dawn
//!   the job stops as above.

use crate::astro::twilight::{anti_sun_az, sun_alt, sun_crossing, Crossing};
use crate::esq::{EsqRow, PreAction};
use crate::model::{Flat, FlatSource, Frame, Job};

use super::persist::LogLevel;
use super::select::{is_dawn, jd_of, ms_of};
use super::steps::{Cx, Res};
use super::world::Ev;
use super::{Engine, JobStatus};

/// No frame this long with the exposure at its lowest: too bright.
const BRIGHT_MS: i64 = 3 * 60_000;
/// A dawn sky too dark is tried again after this.
const DARK_RETRY_MS: i64 = 5 * 60_000;

/// A sky flat row's (alt, sun_from, sun_to, max_exp).
fn sky(f: &Frame) -> Option<(f64, f64, f64, f64)> {
    match &f.flat {
        Some(Flat { source: FlatSource::Sky { alt, sun_from, sun_to, max_exp }, .. }) => {
            Some((*alt, *sun_from, *sun_to, *max_exp))
        }
        _ => None,
    }
}

pub fn is_sky_frame(f: &Frame) -> bool {
    sky(f).is_some()
}

/// A job of sky flats.
pub fn is_sky_job(job: &Job) -> bool {
    job.frames.first().is_some_and(is_sky_frame)
}

/// The sun is rising at `jd`.
fn rising(jd: f64, (lat, lon): (f64, f64)) -> bool {
    sun_alt(jd, lat, lon) > sun_alt(jd - 10.0 / 1440.0, lat, lon)
}

/// A sky flat job's constraint at `t` beyond its time window: `None` for
/// any other job (the usual ones apply), else why it can't run (`no_site`,
/// `sky_window`: the sun is not between `sun_from` and `sun_to`).
pub fn sky_constraint(job: &Job, t: i64, site: Option<(f64, f64)>) -> Option<Option<&'static str>> {
    let (_, from, to, _) = sky(job.frames.first()?)?;
    let Some((lat, lon)) = site else { return Some(Some("no_site")) };
    let alt = sun_alt(jd_of(t), lat, lon);
    Some((alt < from.min(to) || alt > from.max(to)).then_some("sky_window"))
}

/// When the twilight under way at `t` leaves the job's window: the sun
/// setting past its lower bound at dusk, rising past its upper one at dawn.
fn window_end(t: i64, site: (f64, f64), from: f64, to: f64) -> i64 {
    let jd = jd_of(t);
    let (alt, dir) = if rising(jd, site) { (from.max(to), Crossing::Rising) } else { (from.min(to), Crossing::Setting) };
    sun_crossing(jd, jd + 1.0, site.0, site.1, alt, dir)
        .map_or(t + 3_600_000, |end| ((end - 2_440_587.5) * 86_400_000.0) as i64)
}

/// A sky flat batch points opposite the sun, now.
pub fn point(esq: &mut EsqRow, f: &Frame, cx: &mut Cx) {
    let (Some((alt, ..)), Some((lat, lon))) = (sky(f), cx.world.site) else { return };
    let az = (anti_sun_az(jd_of(cx.wall), lat, lon) * 100.0).round() / 100.0;
    esq.pre_action = Some(PreAction::Wall { az, alt });
    cx.note(LogLevel::Info, "sky_flat", format!("sky flats opposite the sun: az {az}°, alt {alt}°"));
}

/// The watchdogs of a sky flat batch.
pub struct SkyWatch {
    max_exp:    f64,
    from:       f64,
    to:         f64,
    /// The lowest exposure KStars took in this batch.
    lowest:     Option<f64>,
    last_frame: i64,
    noted:      bool,
}

impl SkyWatch {
    pub fn new(f: &Frame, now: i64) -> Option<SkyWatch> {
        let (_, from, to, max_exp) = sky(f)?;
        Some(SkyWatch { max_exp, from, to, lowest: None, last_frame: now, noted: false })
    }

    /// Stop the job until the next twilight.
    fn wait(&self, cx: &mut Cx, code: &'static str, text: &str) -> Option<Res> {
        let site = cx.world.site?;
        let until = window_end(cx.wall, site, self.from, self.to);
        cx.prog.sky_until = Some(until);
        *cx.dirty = true;
        Some(Res::Condition(code, format!("{text}: the job waits for the next twilight")))
    }

    pub fn on(&mut self, cx: &mut Cx, ev: Option<&Ev>) -> Option<Res> {
        match ev {
            Some(Ev::CaptureProgress) => self.last_frame = cx.now,
            Some(Ev::Exposure) => {
                let expr = cx.world.expr?;
                self.lowest = Some(self.lowest.map_or(expr, |l| l.min(expr)));
                if expr > self.max_exp {
                    let text = format!("the sky is too dark ({expr} s > {} s)", self.max_exp);
                    if cx.world.site.is_some_and(|s| rising(jd_of(cx.wall), s)) {
                        cx.prog.sky_until = Some(cx.wall + DARK_RETRY_MS);
                        *cx.dirty = true;
                        return Some(Res::Condition("sky_dark", format!("{text}: the job tries again in 5 min")));
                    }
                    return self.wait(cx, "sky_dark", &text);
                }
            }
            _ => {}
        }
        let at_lowest = matches!((cx.world.expr, self.lowest), (Some(e), Some(l)) if e <= l);
        if at_lowest && cx.now - self.last_frame >= BRIGHT_MS {
            let dawn = cx.world.site.is_some_and(|s| rising(jd_of(cx.wall), s));
            if dawn {
                return self.wait(cx, "sky_bright", "the sky is too bright");
            }
            if !self.noted {
                self.noted = true;
                cx.note(LogLevel::Info, "sky_bright", "the sky is still too bright: waiting for it to darken");
            }
        }
        None
    }
}

impl Engine {
    /// The jobs in the order they are picked: list order, sky flat jobs
    /// reversed among themselves while the sun rises.
    pub(super) fn job_order(&self) -> Vec<&Job> {
        let mut jobs: Vec<&Job> = self.plan.jobs.iter().collect();
        let dawn = self.world.site.is_some_and(|s| rising(jd_of(self.now), s));
        if dawn {
            let slots: Vec<usize> = (0..jobs.len()).filter(|&i| is_sky_job(jobs[i])).collect();
            let sky: Vec<&Job> = slots.iter().rev().map(|&i| jobs[i]).collect();
            for (&i, j) in slots.iter().zip(sky) {
                jobs[i] = j;
            }
        }
        jobs
    }

    /// Past `dawn_sun_alt` only sky flats run.
    pub(super) fn after_dawn(&self, job: &Job, t: i64) -> bool {
        !is_sky_job(job) && self.world.site.is_some_and(|s| is_dawn(t, s, &self.plan.settings))
    }

    /// At dawn: whether sky flats keep the night going. A job other than
    /// sky flats still running stops for them.
    pub(super) fn dawn_flats(&mut self) -> bool {
        let running = self.active_job().map(is_sky_job);
        if running == Some(true) {
            return true;
        }
        let any = self.dawn_flats_ahead();
        if any && running == Some(false) {
            let id = self.active.as_ref().map(|a| a.job.clone());
            self.log(LogLevel::Info, id.as_deref(), None, "dawn", "dawn: stopped for the sky flats");
            self.deactivate(JobStatus::Idle, true);
            self.stop_capture();
            self.stop_guider();
        }
        any
    }

    /// A sky flat job can run now, or later in this dawn's window (sampled
    /// each minute until the sun passes the highest window top), KStars'
    /// link aside.
    pub(super) fn dawn_flats_ahead(&self) -> bool {
        let Some((lat, lon)) = self.world.site else { return false };
        let (jd, top) = (jd_of(self.now), self.dawn_alt());
        if sun_alt(jd, lat, lon) > top {
            return false;
        }
        let end = sun_crossing(jd, jd + 0.5, lat, lon, top, Crossing::Rising).map_or(self.now, ms_of);
        let mut t = self.now;
        loop {
            let open = self.plan.jobs.iter().any(|j| {
                is_sky_job(j) && matches!(self.why_not_at(j, t), None | Some("profile_unknown" | "kstars_away" | "ekos_offline"))
            });
            if open {
                return true;
            }
            if t >= end {
                return false;
            }
            t = (t + 60_000).min(end);
        }
    }

    /// The sun altitude the night's last window closes at: `dawn_sun_alt`,
    /// or a dawn sky flat window's top when higher.
    pub(super) fn dawn_alt(&self) -> f64 {
        self.plan.jobs.iter()
            .filter(|j| j.enabled)
            .filter_map(|j| j.frames.first().and_then(sky))
            .map(|(_, from, to, _)| from.max(to))
            .fold(self.plan.settings.dawn_sun_alt, f64::max)
    }
}
