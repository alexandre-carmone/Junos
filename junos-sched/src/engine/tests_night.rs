//! Selection and the night: constraints, condition stops, the end of the
//! night, the mount's safety, and a whole night against a simulated KStars.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::select::{constraint, jd_of};
use super::tests::{count_of, plan, types, H, T0};
use super::*;
use crate::astro::coords::JNow;
use crate::astro::ephemeris::moon;
use crate::astro::horizon::{HorizonMask, HorizonRegion};
use crate::model::{Constraints, Frame, FrameKind, Settings, Step, Target};

const PARIS: (f64, f64) = (48.85, 2.35);
const HOUR: i64 = 3_600_000;

fn target_job(id: &str, ra_h: f64, dec: f64, constraints: Constraints, exposure: f64) -> Job {
    let frames = vec![Frame { kind: FrameKind::Light, exposure, count: 500, ..Frame::default() }];
    let steps = [StepKind::Track, StepKind::Guide, StepKind::Capture].into_iter().map(Step::new).collect();
    let mut p = plan(frames, steps);
    let mut job = p.jobs.remove(0);
    job.id = id.into();
    job.name = id.into();
    job.target = Some(Target { name: id.into(), ra_h, dec_deg: dec, pa_deg: None });
    job.constraints = constraints;
    job
}

impl H {
    fn site(&mut self) {
        self.ks("astro_get_location", json!({"latitude": PARIS.0, "longitude": PARIS.1}));
    }
    fn logged_for(&self, job: &str, code: &str) -> bool {
        self.e.persisted().log.iter().any(|l| l.code == code && l.job.as_deref() == Some(job))
    }
}

#[test]
fn constraints_at_a_given_time() {
    let s = Settings::default();
    let c = |c: Constraints| target_job("t", 0.712, 41.27, c, 300.0);
    let at = |job: &Job, t: i64| constraint(job, t, Some(PARIS), None, &s);
    // M 31 at 21:00 UTC, 30 November, from Paris: high, the sky dark.
    let free = c(Constraints::default());
    assert_eq!(at(&free, T0), None);
    let dark = c(Constraints { dark: true, ..Constraints::default() });
    assert_eq!(at(&dark, T0), None);
    assert_eq!(at(&dark, T0 - 5 * HOUR), Some("daylight"));
    assert_eq!(constraint(&dark, T0, None, None, &s), Some("no_site"));
    let window = c(Constraints { start_after: Some(T0 + HOUR), end_before: Some(T0 + 2 * HOUR), ..Constraints::default() });
    assert_eq!(at(&window, T0), Some("too_early"));
    assert_eq!(at(&window, T0 + 90 * 60_000), None);
    assert_eq!(at(&window, T0 + 2 * HOUR), Some("too_late"));
    let high = c(Constraints { min_alt: Some(80.0), ..Constraints::default() });
    assert_eq!(at(&high, T0), Some("below_alt"));
    let south = target_job("t", 6.0, -60.0, Constraints { horizon: true, ..Constraints::default() }, 300.0);
    assert_eq!(at(&south, T0), Some("horizon"), "below the true horizon");
    let walls = HorizonMask { regions: vec![HorizonRegion {
        name: "Walls".into(), enabled: true, ceiling: false,
        points: vec![(0.0, 85.0), (120.0, 85.0), (240.0, 85.0), (359.9, 85.0)],
    }] };
    let masked = c(Constraints { horizon: true, ..Constraints::default() });
    assert_eq!(constraint(&masked, T0, Some(PARIS), Some(&walls), &s), Some("horizon"));
    assert_eq!(constraint(&masked, T0, Some(PARIS), None, &s), None);
    // A target where the Moon stands.
    let jd = jd_of(T0);
    let m = moon(jd).jnow;
    let m = JNow::new(m.ra_deg, m.dec_deg).to_j2000(jd);
    let near_moon = target_job("t", m.ra_deg / 15.0, m.dec_deg, Constraints { moon_sep: Some(10.0), ..Constraints::default() }, 300.0);
    assert_eq!(at(&near_moon, T0), Some("moon"));
    // A calibration job only minds the time window.
    let mut darks = c(Constraints { dark: true, min_alt: Some(80.0), ..Constraints::default() });
    darks.target = None;
    darks.frames[0].kind = FrameKind::Dark;
    assert_eq!(constraint(&darks, T0 - 5 * HOUR, None, None, &s), None);
}

/// A light job whose target (RA 22h, +30°, from Paris) sinks under 30°
/// around 22:20 UTC, its frames long enough for no stall meanwhile.
fn setting_plan() -> Plan {
    let mut p = plan(vec![], vec![]);
    let c = Constraints { min_alt: Some(30.0), ..Constraints::default() };
    p.jobs = vec![target_job("west", 22.0, 30.0, c, 6000.0)];
    p.jobs[0].steps = vec![Step::new(StepKind::Capture)];
    p
}

#[test]
fn a_job_whose_constraint_ends_stops_without_an_abort() {
    let mut h = H::new(setting_plan());
    h.online();
    h.site();
    h.take();
    h.control("start", None);
    assert_eq!(h.state()["active"]["job"], "west");
    h.run_batch();
    // Its target sinks under 30° within two hours.
    let mut stopped = None;
    for m in 0..120 {
        h.advance(60);
        if types(&h.sent()).contains(&"capture_stop".to_string()) {
            stopped = Some(m);
            break;
        }
    }
    assert!(stopped.is_some(), "stopped when the target went too low");
    let j = &h.state()["jobs"][0];
    assert_eq!((j["status"].as_str(), j["aborts"].as_u64(), j["why_not"].as_str()), (Some("idle"), Some(0), Some("below_alt")));
    assert!(h.logged_for("west", "condition"));
    // Our stop's Idle is no outside stop.
    h.capture("Idle");
    h.advance(5);
    assert_ne!(h.state()["run"], "paused");
    // Nothing else can run before dawn: the night is over.
    h.advance(60);
    assert_eq!(h.state()["run"], "stopped");
    assert_eq!(h.state()["reason"], "nothing left to run tonight");
}

#[test]
fn the_mount_parking_by_itself_parks_safely() {
    let start = |h: &mut H| {
        h.online();
        h.mount("Tracking");
        h.take();
        h.control("start", None);
        h.run_batch();
    };
    let light = || {
        let mut p = setting_plan();
        p.jobs[0].constraints = Constraints::default();
        p
    };
    let mut h = H::new(light());
    start(&mut h);
    h.mount("Parked");
    assert_eq!(h.state()["run"], "safe_parked");
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
    assert_eq!(h.state()["alerts"].as_array().unwrap().last().unwrap()["level"], "critical");

    // Parked from a browser: paused.
    let mut h = H::new(light());
    start(&mut h);
    h.input(Input::UserStop("mount_park".into()));
    h.mount("Parking");
    h.mount("Parked");
    assert_eq!(h.state()["run"], "paused");

    // An error outside a slew.
    let mut h = H::new(light());
    start(&mut h);
    h.mount("Error");
    assert_eq!(h.state()["run"], "safe_parked");

    // The engine's own park (on_fail: park_and_wait) is no surprise.
    let mut p = light();
    p.jobs[0].steps[0].policy = Some(crate::model::Policy {
        retries: 0, on_fail: OnFail::ParkAndWait { min: 5 }, ..Default::default()
    });
    let mut h = H::new(p);
    start(&mut h);
    h.capture("Aborted");
    assert!(types(&h.sent()).contains(&"mount_park".to_string()));
    h.mount("Parking");
    h.mount("Parked");
    assert_eq!(h.state()["run"], "running");
    assert_eq!(h.state()["active"]["detail"], "park_wait");

    // A calibration job doesn't mind a parked mount.
    let mut p = light();
    p.jobs[0].target = None;
    p.jobs[0].frames[0].kind = FrameKind::Dark;
    let mut h = H::new(p);
    start(&mut h);
    h.mount("Parked");
    assert_eq!(h.state()["run"], "running");
}

#[test]
fn alerts_are_acked_one_by_one() {
    let mut h = H::new(setting_plan());
    h.online();
    h.ks("dialog_get_info", json!({"title": "A", "message": "one", "buttons": ["OK"]}));
    h.ks("dialog_get_info", json!({"title": "B", "message": "two", "buttons": ["OK"]}));
    let ids: Vec<u64> = h.state()["alerts"].as_array().unwrap().iter().map(|a| a["id"].as_u64().unwrap()).collect();
    assert_eq!(ids.len(), 2);
    h.input(Input::Control { req: json!(1), action: "ack".into(), job: None, id: Some(ids[1]) });
    let acked: Vec<bool> = h.state()["alerts"].as_array().unwrap().iter().map(|a| a["acked"].as_bool().unwrap()).collect();
    assert_eq!(acked, vec![false, true]);
    h.control("ack", None);
    assert!(h.state()["alerts"].as_array().unwrap().iter().all(|a| a["acked"] == true));
}

/// A KStars whose mount slews at once, whose guiding starts at once and
/// whose camera takes `exp_ms` a frame.
struct Sim {
    targets:   BTreeMap<String, (f64, f64)>,
    exp_ms:    i64,
    planned:   u32,
    /// (started, planned, frames told).
    capturing: Option<(i64, u32, u32)>,
}

impl Sim {
    fn answer(&mut self, h: &mut H) {
        loop {
            let mut cmds = vec![];
            for o in h.take() {
                match o {
                    Out::WriteFile { contents, .. } => self.planned = count_of(&contents),
                    Out::Ks(t) => cmds.push(serde_json::from_str::<Value>(&t).unwrap()),
                    _ => {}
                }
            }
            if cmds.is_empty() {
                return;
            }
            for c in cmds {
                match c["type"].as_str().unwrap() {
                    "mount_goto_rade" => {
                        let job = h.state()["active"]["job"].as_str().unwrap().to_string();
                        let (ra, de) = self.targets[&job];
                        h.ks("new_mount_state", json!({"status": "Slewing"}));
                        h.ks("new_mount_state", json!({"ra0": ra, "de0": de}));
                        h.ks("new_mount_state", json!({"status": "Tracking"}));
                    }
                    "mount_unpark" => h.ks("new_mount_state", json!({"status": "Idle"})),
                    "mount_park" => {
                        h.ks("new_mount_state", json!({"status": "Parking"}));
                        h.ks("new_mount_state", json!({"status": "Parked"}));
                    }
                    "guide_start" => {
                        h.ks("new_guide_state", json!({"status": "Capturing"}));
                        h.ks("new_guide_state", json!({"status": "Guiding"}));
                    }
                    "guide_stop" => h.ks("new_guide_state", json!({"status": "Aborted"})),
                    "capture_load_sequence_file" => {
                        let path = c["payload"]["filepath"].clone();
                        h.ks("capture_load_sequence_file", json!({"result": true, "path": path}));
                    }
                    "capture_start" => {
                        self.capturing = Some((h.now, self.planned, 0));
                        h.capture("Capturing");
                    }
                    "capture_stop" => {
                        self.capturing = None;
                        h.capture("Idle");
                    }
                    "artificial_horizon_get" => h.ks("artificial_horizon_get", json!([])),
                    _ => {}
                }
            }
        }
    }

    fn frames(&mut self, h: &mut H) {
        let Some((start, planned, told)) = self.capturing else { return };
        let n = (((h.now - start) / self.exp_ms) as u32).min(planned);
        if n > told {
            self.capturing = Some((start, planned, n));
            h.seqv(n, planned);
            if n == planned {
                self.capturing = None;
                h.capture("Idle");
                h.capture("Complete");
            }
        }
    }
}

/// Hours since `T0` (21:00 UTC), as a log line's time.
fn hours(t: i64) -> f64 {
    (t - T0) as f64 / HOUR as f64
}

#[test]
fn a_whole_night() {
    // Paris, 30 November 2026. "west" (RA 22h, +30°) is high at dusk and
    // sinks under 30° around 22:20 UTC; "east" (RA 6h, +40°) climbs over 30°
    // around 20:15 UTC and stays up past dawn. "west" wants the dark (the
    // sun under −12°); "east" doesn't, so it runs until dawn.
    let c = Constraints { min_alt: Some(30.0), ..Constraints::default() };
    let dark = Constraints { dark: true, ..c.clone() };
    let mut p = plan(vec![], vec![]);
    p.jobs = vec![target_job("west", 22.0, 30.0, dark, 300.0), target_job("east", 6.0, 40.0, c, 300.0)];
    let mut sim = Sim {
        targets: [("west".to_string(), (330.0, 30.0)), ("east".to_string(), (90.0, 40.0))].into(),
        exp_ms: 300_000,
        planned: 0,
        capturing: None,
    };
    let mut h = H::new(p);
    h.now = T0 - 5 * HOUR; // 16:00 UTC, the sun just set.
    h.online();
    h.site();
    h.mount("Parked");
    h.take();
    assert_eq!(h.control("start", None)["ok"], true);
    sim.answer(&mut h);
    assert_eq!(h.state()["run"], "waiting");
    assert_eq!(h.state()["jobs"][0]["why_not"], "daylight");
    assert!(h.state()["sun_alt"].as_f64().unwrap() > -12.0);

    let mut ended = None;
    while h.now < T0 + 12 * HOUR {
        h.now += 10_000;
        h.input(Input::Tick);
        sim.frames(&mut h);
        sim.answer(&mut h);
        if ended.is_none() && h.state()["run"] == "stopped" {
            ended = Some(h.now);
        }
    }
    let log = h.e.persisted().log.clone();
    let when = |job: &str, code: &str| log.iter().find(|l| l.code == code && l.job.as_deref() == Some(job)).map(|l| hours(l.t));
    // "west" starts once the sky is dark (the sun at −12° about 17:15 UTC)…
    let west = when("west", "job_start").expect("west ran");
    assert!((-4.0..-3.3).contains(&west), "west started at {west} h");
    // …stops when it sinks, not as an abort…
    let west_stop = when("west", "condition").expect("west stopped");
    assert!((1.0..1.8).contains(&west_stop), "west stopped at {west_stop} h");
    // …and "east", up for a while, takes over.
    let east = when("east", "job_start").expect("east ran");
    assert!(east >= west_stop && east - west_stop < 0.1, "east started at {east} h");
    // Dawn (the sun past −6°, about 06:55 UTC) ends the night: guiding
    // stops, the mount parks.
    let ended = hours(ended.expect("the night ended"));
    assert!((9.5..10.2).contains(&ended), "ended at {ended} h");
    assert_eq!(h.state()["reason"], "dawn");
    assert_eq!(h.e.world.mount, "Parked");
    assert_eq!(h.e.world.guide, "Aborted");
    assert_eq!(h.e.persisted().intent, Intent::Stopped);
    for j in h.state()["jobs"].as_array().unwrap() {
        assert_eq!((j["status"].as_str(), j["aborts"].as_u64()), (Some("idle"), Some(0)), "{j}");
        assert!(j["done"][0].as_u64().unwrap() > 10, "{j}");
    }
    assert!(log.iter().all(|l| l.level < LogLevel::Warn), "a clean night");
}

/// When the sun rises past `alt` from Paris, the first time after `from`.
fn sun_rising(from: i64, alt: f64) -> i64 {
    use crate::astro::twilight::{sun_crossing, Crossing};
    let jd = jd_of(from);
    let c = sun_crossing(jd, jd + 1.0, PARIS.0, PARIS.1, alt, Crossing::Rising).unwrap();
    ((c - 2_440_587.5) * 86_400_000.0) as i64
}

#[test]
fn a_run_suspended_at_dawn_ends_with_the_night() {
    let mut p = setting_plan();
    p.jobs[0].constraints = Constraints::default();
    let mut h = H::new(p);
    h.now = sun_rising(T0, -6.0) - 10 * 60_000;
    h.online();
    h.site();
    h.take();
    h.control("start", None);
    h.run_batch();
    h.input(Input::KsAttached(false));
    assert_eq!(h.state()["run"], "suspended");
    h.advance(9 * 60);
    assert_eq!(h.state()["run"], "suspended");
    h.advance(2 * 60);
    assert_eq!((h.state()["run"].as_str(), h.state()["reason_code"].as_str()), (Some("stopped"), Some("night_over")));
    // KStars back: nothing resumes.
    h.take();
    h.online();
    assert!(!types(&h.sent()).contains(&"capture_load_sequence_file".to_string()));
    assert_eq!(h.state()["run"], "stopped");
}

#[test]
fn kstars_back_on_another_night_pauses_the_run() {
    let mut p = setting_plan();
    p.jobs[0].constraints = Constraints::default();
    let mut h = H::new(p);
    h.online();
    h.take();
    h.control("start", None);
    h.run_batch();
    h.input(Input::KsAttached(false));
    // Back the next afternoon, no tick between (no site: no dawn known).
    h.now += 18 * HOUR;
    h.take();
    h.online();
    let s = h.state();
    assert_eq!((s["run"].as_str(), s["reason_code"].as_str()), (Some("paused"), Some("night_over_while_away")));
    assert_eq!(h.e.persisted().intent, Intent::Paused);
    assert!(!types(&h.sent()).contains(&"mount_goto_rade".to_string()));
    // Resume starts the new night.
    assert_eq!(h.control("resume", None)["ok"], true);
    assert_eq!(h.e.persisted().night, night_of(h.now, 0));
}
