//! The sky steps against a scripted KStars: Track, Align, Focus, Guide, the
//! guide-lost recovery of Capture, the meridian flip and the cap.

use serde_json::{json, Value};

use super::tests::{count_of, job, plan, types, H};
use super::*;
use crate::model::{Frame, FrameKind, Guider, Step, Target};

/// M 31, J2000.
const RA_H: f64 = 0.712;
const DEC: f64 = 41.27;

fn light(kinds: Vec<StepKind>, count: u32) -> Plan {
    let frames = vec![Frame { kind: FrameKind::Light, exposure: 10.0, count, ..Frame::default() }];
    let mut p = plan(frames, kinds.into_iter().map(Step::new).collect());
    p.jobs[0].target = Some(Target { name: "M 31".into(), ra_h: RA_H, dec_deg: DEC, pa_deg: None });
    p
}

impl H {
    pub(super) fn mount(&mut self, status: &str) {
        self.ks("new_mount_state", json!({"status": status}));
    }
    fn at(&mut self, ra_deg: f64, de_deg: f64) {
        self.ks("new_mount_state", json!({"ra0": ra_deg, "de0": de_deg, "ra": ra_deg, "de": de_deg}));
    }
    fn flip(&mut self, n: i64) {
        self.ks("new_mount_state", json!({"meridianFlipStatus": n}));
    }
    fn guide(&mut self, status: &str) {
        self.ks("new_guide_state", json!({"status": status}));
    }
    fn focus(&mut self, status: &str) {
        self.ks("new_focus_state", json!({"status": status}));
    }
    fn align(&mut self, status: &str) {
        self.ks("new_align_state", json!({"status": status}));
    }
    fn kind(&self) -> Value {
        self.state()["active"]["kind"].clone()
    }
    fn attempt(&self) -> Value {
        self.state()["active"]["attempt"].clone()
    }
    fn logged(&self, code: &str) -> bool {
        self.e.persisted().log.iter().any(|l| l.code == code)
    }
    fn go(&mut self) {
        self.take();
        assert_eq!(self.control("start", None)["ok"], true);
    }
}

fn find<'a>(sent: &'a [Value], ty: &str) -> Option<&'a Value> {
    sent.iter().find(|m| m["type"] == ty)
}

#[test]
fn a_mount_already_there_arrives_through_its_coordinates() {
    let mut h = H::new(light(vec![StepKind::Track, StepKind::Capture], 2));
    h.online();
    h.mount("Tracking");
    h.at(RA_H * 15.0, DEC);
    h.go();
    let sent = h.sent();
    let goto = &find(&sent, "mount_goto_rade").expect("a goto")["payload"];
    assert_eq!(goto["isJ2000"], false);
    // Strings, in JNow: a quarter century of precession east of J2000.
    let ra: f64 = goto["ra"].as_str().unwrap().parse().unwrap();
    let de: f64 = goto["de"].as_str().unwrap().parse().unwrap();
    assert!(ra - RA_H > 0.01 && ra - RA_H < 0.04, "ra {ra}");
    assert!((de - DEC).abs() < 0.3, "de {de}");
    // KStars says nothing new of a mount that doesn't move: its position does.
    for _ in 0..4 {
        h.advance(1);
        h.at(RA_H * 15.0, DEC);
    }
    assert_eq!(h.kind(), "track");
    h.advance(1);
    // Arrived: 3 s to settle.
    assert_eq!(h.state()["active"]["detail"], "settling");
    h.advance(2);
    assert_eq!(h.kind(), "track");
    h.advance(1);
    assert_eq!(h.kind(), "capture");
    h.run_batch();
}

#[test]
fn a_slew_that_never_starts_is_rejected() {
    let mut h = H::new(light(vec![StepKind::Track, StepKind::Capture], 2));
    h.online();
    h.mount("Tracking");
    h.at(100.0, 10.0);
    h.go();
    h.take();
    h.advance(29);
    assert!(!types(&h.sent()).contains(&"get_states".to_string()));
    h.advance(1);
    assert!(types(&h.sent()).contains(&"get_states".to_string()));
    h.advance(9);
    assert_eq!(h.attempt(), 1);
    h.advance(1);
    assert_eq!(h.attempt(), 2);
    assert!(h.logged("slew_rejected"));
    // The retry slews again after its 5 s.
    h.take();
    h.advance(5);
    assert!(types(&h.sent()).contains(&"mount_goto_rade".to_string()));
    // A real slew this time.
    h.mount("Slewing");
    h.at(RA_H * 15.0, DEC);
    h.mount("Tracking");
    h.advance(3);
    assert_eq!(h.kind(), "capture");
}

#[test]
fn a_slew_that_stops_short_or_fails_is_retried() {
    for last in ["Idle", "Parking", "Error"] {
        let mut h = H::new(light(vec![StepKind::Track, StepKind::Capture], 2));
        h.online();
        h.mount("Tracking");
        h.at(100.0, 10.0);
        h.go();
        h.mount("Slewing");
        h.mount(last);
        assert_eq!(h.attempt(), 2, "{last}");
    }
}

#[test]
fn our_own_guide_stop_before_a_slew_is_no_failure() {
    let mut h = H::new(light(vec![StepKind::Track, StepKind::Guide, StepKind::Capture], 2));
    h.online();
    h.guide("Guiding");
    h.mount("Tracking");
    h.at(100.0, 10.0);
    h.go();
    let t = types(&h.sent());
    let stop = t.iter().position(|t| t == "guide_stop").expect("guiding stopped");
    assert!(stop < t.iter().position(|t| t == "mount_goto_rade").unwrap());
    h.guide("Aborted");
    assert_eq!(h.e.guide_lost, None);
    h.mount("Slewing");
    h.at(RA_H * 15.0, DEC);
    h.mount("Tracking");
    h.advance(3);
    // Guide starts again, then the capture.
    assert_eq!(h.kind(), "guide");
    assert!(types(&h.sent()).contains(&"guide_start".to_string()));
    h.guide("Capturing");
    h.guide("Guiding");
    assert_eq!(h.kind(), "capture");
    assert_eq!(h.attempt(), 1);
}

#[test]
fn align_first_slews_then_solves() {
    let mut h = H::new(light(vec![StepKind::Align, StepKind::Capture], 2));
    h.online();
    h.mount("Tracking");
    h.go();
    let sent = h.sent();
    assert!(find(&sent, "mount_goto_rade").is_some(), "unknown position: track first");
    assert!(find(&sent, "align_solve").is_none());
    h.mount("Slewing");
    h.at(RA_H * 15.0, DEC);
    h.mount("Tracking");
    h.advance(3);
    let sent: Vec<Value> = h.sent();
    let invokes: Vec<&Value> = sent.iter().filter(|m| m["type"] == "invoke_method").collect();
    assert_eq!(invokes[0]["payload"], json!({"object": "Align", "name": "setSolverAction", "args": [{"type": 2, "value": 1}]}));
    assert_eq!(invokes[1]["payload"]["name"], "setTargetCoords");
    assert_eq!(invokes[1]["payload"]["args"][0]["type"], 6);
    assert!((invokes[1]["payload"]["args"][0]["value"].as_f64().unwrap() - RA_H).abs() < 1e-9);
    assert_eq!(invokes.len(), 2, "no position angle set");
    assert_eq!(types(&sent).last().unwrap(), "align_solve");
    // A stale Complete from get_states before the solve starts counts for nothing.
    h.align("Complete");
    assert_eq!(h.kind(), "align");
    h.align("In Progress");
    h.align("Complete");
    assert_eq!(h.kind(), "capture");
}

#[test]
fn align_failures_retry() {
    let mut h = H::new(light(vec![StepKind::Align, StepKind::Capture], 2));
    h.online();
    h.mount("Tracking");
    h.at(RA_H * 15.0, DEC);
    h.go();
    assert!(types(&h.sent()).contains(&"align_solve".to_string()), "on target: no slew");
    h.align("In Progress");
    h.align("Failed");
    assert_eq!(h.attempt(), 2);
    assert!(h.logged("align_failed"));
    // The retry first runs the Track recovery, after its 10 s.
    h.advance(10);
    assert_eq!(h.state()["active"]["recovering"], true);
    // Quiet for 3 minutes: no response.
    let mut h = H::new(light(vec![StepKind::Align, StepKind::Capture], 2));
    h.online();
    h.mount("Tracking");
    h.at(RA_H * 15.0, DEC);
    h.go();
    h.align("In Progress");
    h.advance(179);
    assert_eq!(h.attempt(), 1);
    h.take();
    h.advance(1);
    assert_eq!(h.attempt(), 2);
    assert!(types(&h.sent()).contains(&"align_stop".to_string()), "the busy module is stopped");
}

#[test]
fn a_focus_abort_followed_by_a_restart_is_no_failure() {
    let mut h = H::new(light(vec![StepKind::Focus, StepKind::Capture], 2));
    h.online();
    h.go();
    assert!(types(&h.sent()).contains(&"focus_start".to_string()));
    h.focus("In Progress");
    h.focus("Aborted");
    h.advance(60);
    h.focus("In Progress");
    h.advance(100);
    h.focus("Complete");
    assert_eq!(h.kind(), "capture");
    assert_eq!(h.attempt(), 1);

    // An abort nothing follows fails after 90 s, any focus message extending it.
    let mut h = H::new(light(vec![StepKind::Focus, StepKind::Capture], 2));
    h.online();
    h.go();
    h.focus("In Progress");
    h.focus("Aborted");
    h.advance(80);
    h.ks("new_focus_state", json!({"hfr": 2.1, "pos": 12000}));
    h.advance(89);
    assert_eq!(h.attempt(), 1);
    h.advance(1);
    assert_eq!(h.attempt(), 2);
    assert!(h.logged("focus_aborted"));
}

#[test]
fn guide_calibration_errors_then_guiding() {
    let mut h = H::new(light(vec![StepKind::Guide, StepKind::Capture], 2));
    h.online();
    h.go();
    assert!(types(&h.sent()).contains(&"guide_start".to_string()));
    h.guide("Calibrating");
    h.guide("Calibration error");
    assert_eq!(h.attempt(), 2);
    h.advance(9);
    assert!(h.sent().is_empty());
    h.advance(1);
    // No recalibration before the last retry.
    assert_eq!(types(&h.sent()), vec!["guide_start"]);
    h.guide("Calibrating");
    h.guide("Calibration error");
    assert_eq!(h.attempt(), 3);
    h.advance(19);
    assert!(h.sent().is_empty(), "the backoff doubles the delay");
    h.advance(1);
    assert_eq!(types(&h.sent()), vec!["guide_clear", "guide_start"]);
    assert_eq!(h.state()["active"]["recovering"], true);
    h.guide("Calibrating");
    h.guide("Guiding");
    // Guiding already: the retry is over at once.
    assert_eq!(h.kind(), "capture");
}

#[test]
fn guide_refuses_a_parked_mount_and_junos_guider() {
    let mut h = H::new(light(vec![StepKind::Guide, StepKind::Capture], 2));
    h.online();
    h.mount("Parked");
    h.go();
    assert!(!types(&h.sent()).contains(&"guide_start".to_string()));
    assert!(h.logged("mount_parked"));

    let mut p = light(vec![StepKind::Guide, StepKind::Capture], 2);
    p.rigs[0].guider = Guider::Junos { dither_every: 1, pixels: 3.0, ra_only: false, settle: Default::default() };
    let mut h = H::new(p);
    h.online();
    h.go();
    assert_eq!(job(&h)["status"], "error");
    assert_eq!(job(&h)["last_error"]["code"], "not_implemented");
}

/// A light job guiding then capturing 5 frames, 2 shot.
fn guiding_capture() -> H {
    let mut h = H::new(light(vec![StepKind::Guide, StepKind::Capture], 5));
    h.online();
    h.guide("Guiding");
    h.go();
    assert_eq!(h.kind(), "capture");
    h.run_batch();
    h.seqv(1, 5);
    h.seqv(2, 5);
    h
}

#[test]
fn a_capture_lost_with_its_guiding_guides_again_and_resumes() {
    let mut h = guiding_capture();
    h.guide("Aborted");
    h.capture("Aborted");
    assert!(h.logged("guide_lost"));
    assert_eq!(h.attempt(), 2);
    h.take();
    h.advance(5);
    // on_guide_lost: Guide again, then the frames left.
    assert_eq!(types(&h.sent()), vec!["guide_start"]);
    h.guide("Capturing");
    h.guide("Guiding");
    assert_eq!(count_of(&h.run_batch()), 3);
    assert_eq!(job(&h)["done"], json!([2]));

    // The guide abort may come a little after the capture's.
    let mut h = guiding_capture();
    h.capture("Aborted");
    h.advance(3);
    h.guide("Aborted");
    assert!(h.logged("guide_lost"));

    // No guide abort within 10 s: a plain capture failure, plain retry.
    let mut h = guiding_capture();
    h.capture("Aborted");
    h.advance(9);
    assert_eq!(h.attempt(), 1);
    h.advance(1);
    assert!(h.logged("capture_aborted") && !h.logged("guide_lost"));
    h.take();
    h.advance(5);
    assert_eq!(count_of(&h.run_batch()), 3);
}

#[test]
fn a_meridian_flip_freezes_the_watchdogs() {
    let mut h = H::new(light(vec![StepKind::Capture], 3));
    h.online();
    h.go();
    h.run_batch();
    h.ks("new_capture_state", json!({"expv": 9.0, "expr": 10.0}));
    h.advance(100);
    for n in 1..=4 {
        h.flip(n);
        h.advance(100);
    }
    h.flip(5);
    h.flip(0);
    h.take();
    h.advance(29);
    assert!(!types(&h.sent()).contains(&"capture_stop".to_string()), "130 s of unfrozen time not reached");
    h.advance(1);
    assert!(h.logged("camera_stall"));

    // A failed flip fails the batch.
    let mut h = H::new(light(vec![StepKind::Capture], 3));
    h.online();
    h.go();
    h.run_batch();
    h.flip(1);
    h.flip(6);
    assert!(h.logged("flip_failed"));
    assert_eq!(h.attempt(), 2);
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
}

#[test]
fn a_meridian_flip_hides_align_terminal_states() {
    let mut h = H::new(light(vec![StepKind::Align, StepKind::Capture], 2));
    h.online();
    h.mount("Tracking");
    h.at(RA_H * 15.0, DEC);
    h.go();
    h.align("In Progress");
    h.flip(1);
    h.align("Aborted");
    h.advance(400);
    assert_eq!((h.kind(), h.attempt()), (json!("align"), json!(1)));
    h.flip(0);
    h.align("In Progress");
    h.align("Complete");
    assert_eq!(h.kind(), "capture");
}

#[test]
fn a_flip_that_never_ends_fails_the_step() {
    let mut h = H::new(light(vec![StepKind::Capture], 3));
    h.online();
    h.go();
    h.run_batch();
    h.ks("new_capture_state", json!({"expv": 9.0, "expr": 10.0}));
    h.flip(3);
    h.advance(30 * 60 - 1);
    assert_eq!(h.attempt(), 1);
    h.advance(1);
    assert!(h.logged("flip_stuck"));
    assert_eq!(h.attempt(), 2);
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
    // The clock runs again though KStars still says flipping: the retry
    // goes after its 5 s.
    h.capture("Idle");
    h.advance(5);
    h.run_batch();
}

#[test]
fn the_caps_are_asked_on_each_online_edge() {
    let mut p = light(vec![StepKind::Capture], 2);
    p.rigs[0].cap = Some("Flip Flat".into());
    let mut h = H::new(p);
    h.online();
    let sent = h.sent();
    let get = find(&sent, "device_property_get").expect("the cap asked");
    assert_eq!(get["payload"], json!({"device": "Flip Flat", "property": "CAP_PARK"}));
}

#[test]
fn a_closed_cap_opens_before_the_sky() {
    let mut p = light(vec![StepKind::Focus, StepKind::Capture], 2);
    p.rigs[0].cap = Some("Flip Flat".into());
    let mut h = H::new(p);
    h.online();
    let cap = |state: i64, unpark: i64| json!({"device": "Flip Flat", "name": "CAP_PARK", "state": state,
        "switches": [{"name": "PARK", "state": 1 - unpark}, {"name": "UNPARK", "state": unpark}]});
    h.ks("device_property_get", cap(1, 0));
    h.go();
    let sent = h.sent();
    assert!(find(&sent, "device_property_set").is_some());
    assert!(find(&sent, "focus_start").is_none());
    h.ks("device_property_get", cap(1, 1));
    assert!(types(&h.sent()).contains(&"focus_start".to_string()));
    assert_eq!(h.kind(), "focus");
}
