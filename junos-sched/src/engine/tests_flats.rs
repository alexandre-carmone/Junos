//! Wall and sky flats at fixed dates from Paris: the sun window, the
//! anti-sun pointing, the watchdogs, the dusk and dawn order.

use serde_json::json;

use super::select::{constraint, jd_of};
use super::tests::{plan, types, H, T0};
use super::*;
use crate::astro::twilight::{anti_sun_az, sun_alt, sun_crossing, Crossing};
use crate::model::{Constraints, Flat, FlatSource, Frame, Settings, Step};

const PARIS: (f64, f64) = (48.85, 2.35);
const MIN: i64 = 60_000;

/// When the sun crosses `alt` the `dir` way in the 24 h after `from`.
fn sun_at(from: i64, alt: f64, dir: Crossing) -> i64 {
    let jd = jd_of(from);
    let c = sun_crossing(jd, jd + 1.0, PARIS.0, PARIS.1, alt, dir).unwrap();
    ((c - 2_440_587.5) * 86_400_000.0) as i64
}

/// 2026-11-30, the sun at −5° going down (about 16:30 UTC).
fn dusk() -> i64 {
    sun_at(T0 - 12 * 60 * MIN, -5.0, Crossing::Setting)
}

/// 2026-12-01, the sun at −5° coming up (about 07:10 UTC).
fn dawn() -> i64 {
    sun_at(T0, -5.0, Crossing::Rising)
}

fn sky_flat(filter: &str) -> Frame {
    Frame {
        kind: FrameKind::Flat,
        filter: Some(filter.into()),
        exposure: 1.0,
        count: 10,
        flat: Some(Flat {
            source: FlatSource::Sky { alt: 75.0, sun_from: -2.0, sun_to: -9.0, max_exp: 10.0 },
            adu: 25000.0,
            tol: 1000.0,
        }),
        ..Frame::default()
    }
}

/// One sky flat job per filter, in this order.
fn sky_plan(filters: &[&str]) -> Plan {
    let mut p = plan(vec![], vec![]);
    let proto = p.jobs.remove(0);
    p.jobs = filters.iter().map(|f| Job {
        id: format!("sky-{f}"),
        frames: vec![sky_flat(f)],
        steps: vec![Step::new(StepKind::Capture)],
        ..proto.clone()
    }).collect();
    p
}

fn at(t: i64) -> H {
    let mut h = H::new(sky_plan(&["L"]));
    h.now = t;
    h
}

impl H {
    fn flats_site(&mut self) {
        self.ks("astro_get_location", json!({"latitude": PARIS.0, "longitude": PARIS.1}));
    }
    fn flats_go(&mut self) {
        self.online();
        self.flats_site();
        self.take();
        assert_eq!(self.control("start", None)["ok"], true);
    }
    fn flats_expr(&mut self, s: f64) {
        self.ks("new_capture_state", json!({"expv": s, "expr": s}));
    }
    fn flats_active(&self) -> Value {
        self.state()["active"]["job"].clone()
    }
}

/// The `<PreAction>` WALL's (Az, Alt).
fn wall_of(xml: &str) -> (f64, f64) {
    let tag = |t: &str| {
        let a = xml.find(&format!("<{t}>")).unwrap() + t.len() + 2;
        xml[a..a + xml[a..].find('<').unwrap()].parse::<f64>().unwrap()
    };
    assert!(xml.contains("<PreAction><Type>2</Type>"), "{xml}");
    (tag("Az"), tag("Alt"))
}

#[test]
fn a_sky_flat_runs_in_its_twilight_window_only() {
    let s = Settings::default();
    // Its dark and altitude constraints don't apply.
    let mut job = sky_plan(&["L"]).jobs.remove(0);
    job.constraints = Constraints { dark: true, min_alt: Some(80.0), ..Constraints::default() };
    let why = |t: i64| constraint(&job, t, Some(PARIS), None, &s);
    assert_eq!(why(dusk()), None);
    assert_eq!(why(dawn()), None);
    // Before and after the dusk window, and at night.
    assert_eq!(why(sun_at(T0 - 12 * 60 * MIN, -1.0, Crossing::Setting)), Some("sky_window"));
    assert_eq!(why(sun_at(T0 - 12 * 60 * MIN, -10.0, Crossing::Setting)), Some("sky_window"));
    assert_eq!(why(T0), Some("sky_window"));
    assert_eq!(why(sun_at(T0, -1.0, Crossing::Rising)), Some("sky_window"));
    assert_eq!(constraint(&job, dusk(), None, None, &s), Some("no_site"));
    // Its time window still does.
    job.constraints.end_before = Some(dusk() - MIN);
    assert_eq!(constraint(&job, dusk(), Some(PARIS), None, &s), Some("too_late"));
}

#[test]
fn a_sky_flat_batch_points_opposite_the_sun() {
    let mut h = at(dusk());
    h.flats_go();
    assert_eq!(h.flats_active(), "sky-L");
    let xml = h.run_batch();
    let (az, alt) = wall_of(&xml);
    let want = anti_sun_az(jd_of(h.now), PARIS.0, PARIS.1);
    assert!((az - want).abs() < 0.01 && alt == 75.0, "az {az} vs {want}, alt {alt}");
    assert!((40.0..90.0).contains(&az), "north-east at a November dusk: {az}");
    assert!(xml.contains("<SkyFlat>true</SkyFlat>") && xml.contains("<Count>10</Count>"));
    // Frames counted, then done.
    for n in 1..=10 {
        h.flats_expr(2.0);
        h.seqv(n, 10);
    }
    h.capture("Complete");
    assert_eq!(h.state()["jobs"][0]["status"], "done");
}

#[test]
fn a_sky_too_dark_stops_the_job_until_the_next_twilight() {
    let mut h = at(dusk());
    h.flats_go();
    h.run_batch();
    h.flats_expr(3.0);
    h.seqv(1, 10);
    h.flats_expr(6.0);
    h.seqv(2, 10);
    h.flats_expr(12.0);
    let sent = h.sent();
    assert!(types(&sent).contains(&"capture_stop".to_string()));
    let j = &h.state()["jobs"][0];
    assert_eq!((j["status"].as_str(), j["aborts"].as_u64(), j["done"].clone()), (Some("idle"), Some(0), json!([2])));
    assert_eq!(j["why_not"], "sky_wait");
    // It waits for the end of this dusk's window, then for the dawn one.
    let until = h.e.persisted().jobs["sky-L"].sky_until.unwrap();
    let end = sun_at(dusk(), -9.0, Crossing::Setting);
    assert!((until - end).abs() < 1000, "until {until} vs {end}");
    assert_eq!(h.state()["run"], "waiting");
    h.capture("Idle");
    h.advance(5);
    assert_eq!(h.state()["run"], "waiting", "our stop's Idle pauses nothing");
    assert!(h.e.why_not(&h.e.plan().jobs[0].clone()).is_some());
    let job = h.e.plan().jobs[0].clone();
    h.e.now = dawn();
    assert_eq!(h.e.why_not(&job), None, "eligible again at dawn");
}

#[test]
fn a_sky_too_bright_waits_at_dusk_and_stops_at_dawn() {
    let bright = |h: &mut H| {
        h.flats_go();
        h.run_batch();
        for e in [1.0, 0.1, 0.01, 0.001, 0.001, 0.001] {
            h.flats_expr(e);
        }
        for _ in 0..4 {
            h.advance(60);
            h.flats_expr(0.001);
        }
    };
    let mut h = at(dusk());
    bright(&mut h);
    assert_eq!(h.flats_active(), "sky-L", "dusk: the sky darkens, the batch goes on");
    assert!(!types(&h.sent()).contains(&"capture_stop".to_string()));
    assert!(h.e.persisted().log.iter().any(|l| l.code == "sky_bright"));
    let mut h = at(dawn());
    bright(&mut h);
    assert_eq!(h.flats_active(), Value::Null, "dawn: it only gets brighter");
    let j = &h.state()["jobs"][0];
    assert_eq!((j["status"].as_str(), j["aborts"].as_u64(), j["why_not"].as_str()), (Some("idle"), Some(0), Some("sky_wait")));
}

#[test]
fn filters_go_in_list_order_at_dusk_and_reversed_at_dawn() {
    let run = |t: i64| {
        let mut h = H::new(sky_plan(&["Ha", "L"]));
        h.now = t;
        h.flats_go();
        let first = h.flats_active();
        h.run_batch();
        h.capture("Complete");
        (first, h.flats_active())
    };
    assert_eq!(run(dusk()), (json!("sky-Ha"), json!("sky-L")));
    assert_eq!(run(dawn()), (json!("sky-L"), json!("sky-Ha")));
}

#[test]
fn dawn_flats_hold_the_night_then_end_it() {
    // Past dawn_sun_alt (−6°) a light job without a dark constraint stops
    // for the sky flats; once they are done the night ends.
    let mut p = sky_plan(&["L"]);
    let mut lights = p.jobs[0].clone();
    lights.id = "lights".into();
    lights.frames = vec![Frame { exposure: 6000.0, count: 50, ..Frame::default() }];
    p.jobs.insert(0, lights);
    let mut h = H::new(p);
    h.now = sun_at(T0, -7.0, Crossing::Rising);
    h.flats_go();
    assert_eq!(h.flats_active(), "lights");
    h.run_batch();
    let mut stopped = false;
    for _ in 0..1800 {
        h.advance(1);
        if h.flats_active() == "sky-L" {
            stopped = true;
            break;
        }
    }
    assert!(stopped, "the light job gave way to the flats");
    assert!(sun_alt(jd_of(h.now), PARIS.0, PARIS.1) > -6.0);
    h.capture("Idle");
    h.run_batch();
    h.capture("Complete");
    h.advance(61);
    assert_eq!(h.state()["run"], "stopped");
    assert_eq!(h.state()["reason"], "dawn");
}

#[test]
fn a_wall_flat_points_the_mount_through_its_pre_action() {
    let mut flat = sky_flat("L");
    flat.flat.as_mut().unwrap().source = FlatSource::Wall { az: 123.5, alt: 20.0 };
    let mut h = H::new(plan(vec![flat], vec![Step::new(StepKind::Capture)]));
    h.flats_go();
    let xml = h.run_batch();
    assert_eq!(wall_of(&xml), (123.5, 20.0));
    assert!(xml.contains("<SkyFlat>") == false && xml.contains("<Type>ADU</Type>"));
    // Night or not: a wall flat minds no sun.
    assert_eq!(h.state()["active"]["job"], "cal");
}

#[test]
fn a_dawn_sky_too_dark_is_tried_again_minutes_later() {
    let mut h = at(dawn());
    h.flats_go();
    h.run_batch();
    h.flats_expr(12.0);
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
    let until = h.e.persisted().jobs["sky-L"].sky_until.unwrap();
    assert_eq!(until, h.now + 5 * MIN, "not the end of the window: the sky brightens");
    h.capture("Idle");
    // The night goes on for it, and the job comes back.
    h.advance(5 * 60);
    assert_eq!(h.state()["run"], "running");
    assert_eq!(h.flats_active(), "sky-L");
    h.run_batch();
}

#[test]
fn dawn_waits_for_a_sky_flat_window_above_dawn_sun_alt() {
    // dawn_sun_alt −6°, the window −4°..0°: the sun at −5.9° rising.
    let mut p = sky_plan(&["L"]);
    if let Some(Flat { source: FlatSource::Sky { sun_from, sun_to, .. }, .. }) = &mut p.jobs[0].frames[0].flat {
        (*sun_from, *sun_to) = (0.0, -4.0);
    }
    let mut h = H::new(p);
    h.now = sun_at(T0, -5.9, Crossing::Rising);
    h.flats_go();
    assert_eq!(h.state()["jobs"][0]["why_not"], "sky_window");
    let mut started = false;
    for _ in 0..360 {
        h.advance(10);
        assert_ne!(h.state()["run"], "stopped");
        if h.flats_active() == "sky-L" {
            started = true;
            break;
        }
    }
    assert!(started, "the flats ran once the sun reached −4°");
    assert!(sun_alt(jd_of(h.now), PARIS.0, PARIS.1) >= -4.1);
}
