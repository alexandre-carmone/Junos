//! Guiding with junos-guider directly against a scripted daemon: the Guide
//! step's calls, replies and events, and the Capture step's dithers, lost
//! guiding and meridian flips.

use serde_json::{json, Value};

use super::tests::{count_of, job, plan, types, H};
use super::*;
use crate::model::{Frame, FrameKind, Guider, Settle, Step, Target};

/// A light job of `count` frames on a junos-guider rig dithering every
/// `every` frames.
fn junos_plan(kinds: Vec<StepKind>, count: u32, every: u32) -> Plan {
    let frames = vec![Frame { kind: FrameKind::Light, exposure: 10.0, count, ..Frame::default() }];
    let mut p = plan(frames, kinds.into_iter().map(Step::new).collect());
    p.jobs[0].target = Some(Target { name: "M 31".into(), ra_h: 0.712, dec_deg: 41.27, pa_deg: None });
    p.rigs[0].guider = Guider::Junos { dither_every: every, pixels: 4.0, ra_only: true, settle: Settle::default() };
    p
}

/// A junos-guider call: (id, method, params).
type Call = (String, String, Value);

impl H {
    fn gstate(&mut self, app: &str) {
        self.input(Input::Guider(json!({"type": "guider_state", "payload": {"attached": true, "app_state": app}}).to_string()));
    }
    fn gev(&mut self, name: &str, extra: Value) {
        let mut p = json!({"Event": name, "Timestamp": 1.0});
        if let (Some(p), Some(e)) = (p.as_object_mut(), extra.as_object()) {
            p.extend(e.clone());
        }
        self.input(Input::Guider(json!({"type": "guider_event", "payload": p}).to_string()));
    }
    fn settled(&mut self) {
        self.gev("SettleDone", json!({"Status": 0, "TotalFrames": 3, "DroppedFrames": 0}));
    }
    fn gok(&mut self, id: &str) {
        self.input(Input::GuiderReply { id: id.into(), result: Some(json!(0)), error: None });
    }
    fn gerr(&mut self, id: &str, code: i64, message: &str) {
        self.input(Input::GuiderReply { id: id.into(), result: None, error: Some(json!({"code": code, "message": message})) });
    }
    /// The junos-guider calls since the last take (the rest is dropped).
    fn calls(&mut self) -> Vec<Call> {
        self.take().into_iter().filter_map(|o| match o {
            Out::GuiderRpc { id, method, params } => Some((id, method, params)),
            _ => None,
        }).collect()
    }
    /// The one call since the last take, which must be `method`; its id.
    fn call(&mut self, method: &str) -> (String, Value) {
        let calls = self.calls();
        assert_eq!(calls.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), vec![method], "{calls:?}");
        let (id, _, params) = calls.into_iter().next().unwrap();
        (id, params)
    }
    fn step_kind(&self) -> Value {
        self.state()["active"]["kind"].clone()
    }
    fn start_run(&mut self) {
        self.take();
        assert_eq!(self.control("start", None)["ok"], true);
    }
}

/// Online, junos-guider attached and stopped, the run started on `p`.
fn running(p: Plan) -> H {
    let mut h = H::new(p);
    h.online();
    h.gstate("Stopped");
    h.start_run();
    h
}

#[test]
fn guide_then_capture_with_junos_guider() {
    let mut h = running(junos_plan(vec![StepKind::Guide, StepKind::Capture], 5, 2));
    let (id, params) = h.call("guide");
    assert!(id.starts_with('s'));
    assert_eq!(params, json!({"settle": {"pixels": 1.5, "time": 10, "timeout": 60}, "recalibrate": false}));
    h.gok(&id);
    h.gstate("Calibrating");
    assert_eq!(h.step_kind(), "guide");
    assert_eq!(h.state()["active"]["status"], "Calibrating");
    h.gstate("Guiding");
    h.gev("SettleDone", json!({"Status": 1, "Error": "timed-out waiting for guider to settle"}));
    assert!(h.has_log("settle_failed"));
    assert_eq!(h.state()["active"]["attempt"], 2);
    h.take();
    h.advance(10);
    let (id, params) = h.call("guide");
    assert_eq!(params["recalibrate"], false);
    // A SettleDone before the reply is not this call's.
    h.settled();
    assert_eq!(h.step_kind(), "guide");
    h.gok(&id);
    h.settled();
    assert_eq!(h.step_kind(), "capture");
    // Capture neither dithers nor watches the drift: junos-guider does.
    let xml = h.run_batch();
    assert_eq!(count_of(&xml), 2);
    assert!(xml.contains("<GuideDitherPerJob>-1</GuideDitherPerJob>"));
    assert!(xml.contains("<GuideDeviation enabled='false'>") && xml.contains("<GuideStartDeviation enabled='false'>"));
}

#[test]
fn a_failed_calibration_is_stopped_then_retried_with_a_recalibration() {
    let mut h = running(junos_plan(vec![StepKind::Guide, StepKind::Capture], 2, 1));
    let (id, _) = h.call("guide");
    h.gok(&id);
    h.gev("CalibrationFailed", json!({"Mount": "Mount", "Reason": "star did not move enough"}));
    // No SettleDone will come: the step stops the daemon itself.
    h.call("stop_capture");
    assert!(h.has_log("calibration_failed"));
    h.advance(10);
    let (id, params) = h.call("guide");
    assert_eq!(params["recalibrate"], false);
    h.gok(&id);
    h.gev("CalibrationFailed", json!({"Mount": "Mount", "Reason": "again"}));
    h.call("stop_capture");
    // Before the last retry: Guide{recalibrate} first.
    h.advance(20);
    let (id, params) = h.call("guide");
    assert_eq!(params["recalibrate"], true);
    assert_eq!(h.state()["active"]["recovering"], true);
    h.gok(&id);
    // The `GuidingStopped` of our stop is no loss.
    h.gev("GuidingStopped", json!({}));
    h.settled();
    let (id, params) = h.call("guide");
    assert_eq!(params["recalibrate"], false);
    h.gok(&id);
    h.settled();
    assert_eq!(h.step_kind(), "capture");
}

#[test]
fn unconnected_gear_is_connected_and_a_busy_guider_stopped_once() {
    let mut h = running(junos_plan(vec![StepKind::Guide, StepKind::Capture], 2, 1));
    let (id, _) = h.call("guide");
    h.gerr(&id, 1, "all equipment must be connected first");
    let (id, params) = h.call("set_connected");
    assert_eq!(params, json!({"connected": true}));
    assert_eq!(h.state()["active"]["detail"], "guider_connecting");
    h.advance(120);
    h.gok(&id);
    let (id, _) = h.call("guide");
    h.gerr(&id, 1, "Cannot initiate guide while dither is in progress");
    let (id, _) = h.call("stop_capture");
    h.gok(&id);
    let (id, _) = h.call("guide");
    h.gok(&id);
    h.settled();
    assert_eq!(h.step_kind(), "capture");

    // Asked once each: the second refusal fails the attempt.
    let mut h = running(junos_plan(vec![StepKind::Guide, StepKind::Capture], 2, 1));
    let (id, _) = h.call("guide");
    h.gerr(&id, 1, "all equipment must be connected first");
    let (id, _) = h.call("set_connected");
    h.gok(&id);
    let (id, _) = h.call("guide");
    h.gerr(&id, 1, "all equipment must be connected first");
    assert!(h.has_log("guide_refused"));
    assert_eq!(h.state()["active"]["attempt"], 2);

    // The relay answering for an absent daemon is a link failure.
    let mut h = running(junos_plan(vec![StepKind::Guide, StepKind::Capture], 2, 1));
    let (id, _) = h.call("guide");
    h.gerr(&id, -32603, "junos-guider is not answering");
    assert!(h.has_log("guider_link"));
}

#[test]
fn a_busy_guider_is_guided_again_once_it_says_stopped() {
    // stop_capture answers at once; the dither in progress ends with the
    // exposure that was out.
    let mut h = running(junos_plan(vec![StepKind::Guide, StepKind::Capture], 2, 1));
    h.gstate("Guiding");
    let (id, _) = h.call("guide");
    h.gerr(&id, 1, "Cannot initiate guide while dither is in progress");
    let (id, _) = h.call("stop_capture");
    h.gok(&id);
    assert!(h.calls().is_empty(), "not before it stopped");
    assert_eq!(h.state()["active"]["detail"], "guider_stopping");
    h.gstate("Stopped");
    let (id, _) = h.call("guide");
    h.gok(&id);
    h.settled();
    assert_eq!(h.step_kind(), "capture");

    // A daemon that never says it stopped is asked again after 15 s.
    let mut h = running(junos_plan(vec![StepKind::Guide, StepKind::Capture], 2, 1));
    h.gstate("Guiding");
    let (id, _) = h.call("guide");
    h.gerr(&id, 1, "Cannot initiate guide while dither is in progress");
    let (id, _) = h.call("stop_capture");
    h.gok(&id);
    h.advance(14);
    assert!(h.calls().is_empty());
    h.advance(1);
    h.call("guide");
}

#[test]
fn a_guide_that_never_settles_times_out() {
    let mut p = junos_plan(vec![StepKind::Guide, StepKind::Capture], 2, 1);
    p.jobs[0].steps[0].policy = Some(Policy { retries: 0, timeout_s: 0, ..Policy::default_for(&StepKind::Guide) });
    let mut h = running(p);
    let (id, _) = h.call("guide");
    h.gok(&id);
    // settle.timeout (60 s) + 600 s.
    h.advance(659);
    assert_eq!(h.step_kind(), "guide");
    h.take();
    h.advance(1);
    assert!(h.has_log("timeout") && h.has_log("job_cooldown"));
    // Leaving stops the guide under way.
    assert!(h.calls().iter().any(|c| c.1 == "stop_capture"));
}

#[test]
fn a_busy_ekos_guide_refuses_the_job() {
    let mut h = H::new(junos_plan(vec![StepKind::Guide, StepKind::Capture], 2, 1));
    h.online();
    h.gstate("Stopped");
    h.ks("new_guide_state", json!({"status": "Guiding"}));
    h.start_run();
    assert!(h.calls().is_empty());
    assert_eq!(job(&h)["status"], "error");
    assert_eq!(job(&h)["last_error"]["code"], "ekos_guiding");
    assert!(h.e.persisted().alerts.iter().any(|a| a.text.contains("Ekos' Guide module")));

    // What KStars sends of an idle Guide module (get_states gives Idle; it
    // never sends Connected / Disconnected) is fine.
    for status in ["Idle", "Aborted", "Calibration error", "Dithering successful"] {
        let mut h = H::new(junos_plan(vec![StepKind::Guide, StepKind::Capture], 2, 1));
        h.online();
        h.gstate("Stopped");
        h.ks("new_guide_state", json!({"status": status}));
        h.start_run();
        h.call("guide");
    }
}

#[test]
fn a_slew_stops_junos_guider_not_ekos() {
    let mut h = H::new(junos_plan(vec![StepKind::Track, StepKind::Capture], 2, 1));
    h.online();
    h.gstate("Guiding");
    h.mount("Tracking");
    h.start_run();
    let outs = h.take();
    let ks: Vec<String> = outs.iter().filter_map(|o| match o {
        Out::Ks(t) => Some(serde_json::from_str::<Value>(t).unwrap()["type"].as_str().unwrap().to_string()),
        _ => None,
    }).collect();
    assert!(ks.contains(&"mount_goto_rade".to_string()) && !ks.contains(&"guide_stop".to_string()), "{ks:?}");
    assert!(outs.iter().any(|o| matches!(o, Out::GuiderRpc { method, .. } if method == "stop_capture")));
}

// ── Capture with junos-guider ──────────────────────────────────────────

impl H {
    fn meridian(&mut self, n: i64) {
        self.ks("new_mount_state", json!({"meridianFlipStatus": n}));
    }
    /// Shoot the batch loaded since the last take to its end.
    fn shoot(&mut self) -> u32 {
        let n = count_of(&self.run_batch());
        for i in 1..=n {
            self.seqv(i, n);
        }
        self.capture("Complete");
        n
    }
}

/// Guiding settled, the job's Capture step on.
fn guided(p: Plan) -> H {
    let mut h = running(p);
    let (id, _) = h.call("guide");
    h.gok(&id);
    h.gstate("Guiding");
    h.settled();
    assert_eq!(h.step_kind(), "capture");
    h
}

#[test]
fn light_batches_of_dither_every_with_a_dither_between() {
    let mut h = guided(junos_plan(vec![StepKind::Guide, StepKind::Capture], 5, 2));
    assert_eq!(h.shoot(), 2);
    let (id, params) = h.call("dither");
    assert_eq!(params, json!({"amount": 4.0, "raOnly": true, "settle": {"pixels": 1.5, "time": 10, "timeout": 60}}));
    assert_eq!(h.state()["active"]["detail"], "capture_dithering");
    h.gok(&id);
    h.gev("GuidingDithered", json!({"dx": 1.0, "dy": 2.0}));
    h.settled();
    assert_eq!(h.shoot(), 2);
    let (id, _) = h.call("dither");
    h.gok(&id);
    h.settled();
    assert_eq!(h.shoot(), 1);
    // Nothing left: no dither after the last batch.
    assert_eq!(job(&h)["status"], "done");
    assert!(h.calls().iter().all(|c| c.1 != "dither"));
}

#[test]
fn a_browser_stopping_or_pausing_junos_guider_pauses_the_run() {
    for event in ["GuidingStopped", "Paused"] {
        let mut h = guided(junos_plan(vec![StepKind::Guide, StepKind::Capture], 5, 5));
        h.run_batch();
        h.seqv(1, 5);
        h.input(Input::UserStop("junos-guider stop_capture".into()));
        h.gev(event, json!({}));
        assert_eq!(h.state()["run"], "paused", "{event}");
        assert_eq!(h.state()["reason_code"], "browser_stop");
    }
}

#[test]
fn a_job_without_a_track_step_stops_the_guiding_left_on() {
    let mut p = junos_plan(vec![StepKind::Guide, StepKind::Capture], 1, 1);
    let mut darks = p.jobs[0].clone();
    darks.id = "darks".into();
    darks.target = None;
    darks.steps = vec![Step::new(StepKind::Capture)];
    darks.frames = vec![Frame { kind: FrameKind::Dark, exposure: 10.0, count: 1, ..Frame::default() }];
    p.jobs.push(darks);
    let mut h = guided(p);
    assert_eq!(h.shoot(), 1);
    assert_eq!(h.state()["active"]["job"], "darks");
    assert!(h.calls().iter().any(|c| c.1 == "stop_capture"));
}

#[test]
fn three_failed_dithers_in_a_row_guide_again() {
    let mut h = guided(junos_plan(vec![StepKind::Guide, StepKind::Capture], 6, 1));
    h.shoot();
    let (id, _) = h.call("dither");
    h.gok(&id);
    h.gev("SettleDone", json!({"Status": 1, "Error": "timed-out waiting for guider to settle"}));
    assert!(h.has_log("dither_failed"));
    // A warning only: the next batch loads.
    h.shoot();
    let (id, _) = h.call("dither");
    h.gerr(&id, 1, "Dither error");
    h.shoot();
    let (id, _) = h.call("dither");
    h.gok(&id);
    // No SettleDone within settle.timeout + 30 s.
    h.advance(90);
    let (id, params) = h.call("guide");
    assert_eq!(params["recalibrate"], false);
    assert!(h.has_log("reguide"));
    assert_eq!(h.state()["active"]["detail"], "capture_reguiding");
    h.gok(&id);
    h.settled();
    assert_eq!(h.shoot(), 1);
    // The streak starts over.
    let (id, _) = h.call("dither");
    h.gok(&id);
    h.settled();
    assert_eq!(job(&h)["done"], json!([4]));
}

#[test]
fn guiding_lost_mid_batch_stops_capture_guides_again_and_resumes() {
    let mut h = guided(junos_plan(vec![StepKind::Guide, StepKind::Capture], 5, 5));
    h.run_batch();
    h.seqv(1, 5);
    h.seqv(2, 5);
    h.gev("GuidingStopped", json!({}));
    assert!(h.has_log("guide_lost"));
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
    assert_eq!(h.state()["active"]["attempt"], 2);
    h.capture("Idle");
    h.advance(5);
    // on_guide_lost: Guide, then the frames left.
    let (id, _) = h.call("guide");
    h.gok(&id);
    h.settled();
    assert_eq!(count_of(&h.run_batch()), 3);
    assert_eq!(job(&h)["done"], json!([2]));

    // Not guiding for 30 s (a lost star, LostLock) is lost too; a guide
    // step in time is not.
    let mut h = guided(junos_plan(vec![StepKind::Guide, StepKind::Capture], 5, 5));
    h.run_batch();
    h.gev("StarLost", json!({"Status": -1}));
    h.advance(20);
    h.gev("GuideStep", json!({"dx": 0.1}));
    h.advance(20);
    assert!(!h.has_log("guide_lost"));
    h.gev("StarLost", json!({"Status": -1}));
    h.gstate("LostLock");
    h.advance(29);
    assert!(!h.has_log("guide_lost"));
    h.advance(1);
    assert!(h.has_log("guide_lost"));
}

#[test]
fn a_meridian_flip_stops_the_guider_then_guides_again() {
    let mut h = guided(junos_plan(vec![StepKind::Guide, StepKind::Capture], 5, 5));
    h.run_batch();
    h.seqv(1, 5);
    h.meridian(1);
    h.meridian(4);
    let (id, _) = h.call("stop_capture");
    h.gok(&id);
    // Our own stop: no loss.
    h.gev("GuidingStopped", json!({}));
    h.gstate("Stopped");
    h.advance(60);
    assert!(!h.has_log("guide_lost"));
    h.seqv(2, 5);
    h.meridian(5);
    let outs = h.take();
    assert!(outs.iter().any(|o| matches!(o, Out::Ks(t) if t.contains("capture_stop"))));
    let id = outs.iter().find_map(|o| match o {
        Out::GuiderRpc { id, method, .. } if method == "guide" => Some(id.clone()),
        _ => None,
    }).expect("guiding again");
    h.capture("Idle");
    h.meridian(0);
    h.gok(&id);
    h.gstate("Guiding");
    h.settled();
    assert_eq!(count_of(&h.run_batch()), 3);
    assert_eq!(job(&h)["done"], json!([2]));
}

// ── junos-guider away ──────────────────────────────────────────────────

impl H {
    fn gdetach(&mut self) {
        self.input(Input::Guider(json!({"type": "guider_state", "payload": {"attached": false}}).to_string()));
    }
}

/// Focus, Guide, then 2 of 5 frames shot.
fn focused_guided_capture() -> H {
    let mut h = running(junos_plan(vec![StepKind::Focus, StepKind::Guide, StepKind::Capture], 5, 5));
    h.ks("new_focus_state", json!({"status": "In Progress"}));
    h.ks("new_focus_state", json!({"status": "Complete"}));
    let (id, _) = h.call("guide");
    h.gok(&id);
    h.gstate("Guiding");
    h.settled();
    h.run_batch();
    h.seqv(1, 5);
    h.seqv(2, 5);
    h
}

#[test]
fn junos_guider_away_mid_batch_then_back_guides_again() {
    let mut h = focused_guided_capture();
    h.gdetach();
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
    assert!(h.has_log("guider_away"));
    assert_eq!(h.state()["run"], "waiting");
    assert_eq!(job(&h)["why_not"], "guider_away");
    h.capture("Idle");
    h.advance(240);
    assert_eq!(h.state()["run"], "waiting");
    h.take();
    h.gstate("Stopped");
    // Back at the Guide step, not the Focus one; the counts kept.
    assert_eq!(h.step_kind(), "guide");
    let outs = h.take();
    assert!(!outs.iter().any(|o| matches!(o, Out::Ks(t) if t.contains("focus_start"))));
    let id = outs.iter().find_map(|o| match o {
        Out::GuiderRpc { id, method, .. } if method == "guide" => Some(id.clone()),
        _ => None,
    }).expect("guiding again");
    h.gok(&id);
    h.gstate("Guiding");
    h.settled();
    assert_eq!(count_of(&h.run_batch()), 3);
    assert_eq!(job(&h)["done"], json!([2]));
}

#[test]
fn junos_guider_away_five_minutes_aborts_the_job() {
    let mut h = focused_guided_capture();
    h.gdetach();
    h.capture("Idle");
    h.advance(299);
    assert_eq!(job(&h)["aborts"], 0);
    h.advance(1);
    assert_eq!(job(&h)["aborts"], 1);
    assert_eq!(job(&h)["last_error"]["code"], "guider_gone");
    assert!(job(&h)["cooldown_until"].is_number());
    // Back later: the job cools down, then starts over from its first step.
    h.gstate("Stopped");
    assert_eq!(h.state()["run"], "waiting");
    assert_eq!(job(&h)["why_not"], "cooling");
}

#[test]
fn a_job_guided_by_an_absent_junos_guider_waits_for_it() {
    let mut h = H::new(junos_plan(vec![StepKind::Guide, StepKind::Capture], 2, 1));
    h.online();
    h.start_run();
    assert_eq!(h.state()["run"], "waiting");
    assert_eq!(job(&h)["why_not"], "guider_away");
    // The night is not over for it.
    h.advance(120);
    assert_eq!(h.state()["run"], "waiting");
    h.gstate("Stopped");
    h.call("guide");
}

#[test]
fn a_job_stopped_by_its_constraints_stops_junos_guider() {
    let mut p = junos_plan(vec![StepKind::Guide, StepKind::Capture], 5, 5);
    p.jobs[0].constraints.end_before = Some(super::tests::T0 + 120_000);
    let mut h = guided(p);
    h.run_batch();
    h.advance(150);
    assert!(h.has_log("condition"));
    assert!(h.calls().iter().any(|c| c.1 == "stop_capture"));
}

#[test]
fn a_kstars_drop_while_held_restarts_the_job_from_its_first_step() {
    let mut h = focused_guided_capture();
    h.gdetach();
    h.capture("Idle");
    h.input(Input::KsAttached(false));
    h.gstate("Stopped");
    h.advance(60);
    h.take();
    h.online();
    // get_states' answer.
    h.ks("new_guide_state", json!({"status": "Idle"}));
    // The pointing is unknown after the drop: Focus first, not Guide.
    assert_eq!(h.step_kind(), "focus");
    assert!(types(&h.sent()).contains(&"focus_start".to_string()));
    h.advance(300);
    assert_eq!(job(&h)["aborts"], 0);
}

#[test]
fn another_job_starting_drops_the_hold() {
    let mut p = junos_plan(vec![StepKind::Track, StepKind::Guide, StepKind::Capture], 5, 5);
    let mut b = p.jobs[0].clone();
    b.id = "b".into();
    b.target = Some(Target { name: "M 42".into(), ra_h: 5.588, dec_deg: -5.39, pa_deg: None });
    b.steps = vec![Step::new(StepKind::Track), Step::new(StepKind::Capture)];
    b.frames = vec![Frame { kind: FrameKind::Light, exposure: 10.0, count: 1, ..Frame::default() }];
    p.jobs.push(b);
    let mut h = running(p);
    h.ks("new_mount_state", json!({"status": "Slewing"}));
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.advance(3);
    let (id, _) = h.call("guide");
    h.gok(&id);
    h.gstate("Guiding");
    h.settled();
    h.run_batch();
    h.seqv(1, 5);
    h.gdetach();
    h.capture("Idle");
    // B runs meanwhile, slewing to its own target: A's hold goes.
    assert_eq!(h.state()["active"]["job"], "b");
    assert!(h.has_log("hold_dropped"));
    h.gstate("Stopped");
    h.ks("new_mount_state", json!({"status": "Slewing"}));
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.advance(3);
    assert_eq!(h.shoot(), 1);
    // A starts over from its Track step, its count kept and no abort.
    assert_eq!(h.state()["active"]["job"], "cal");
    assert_eq!(h.step_kind(), "track");
    assert!(types(&h.sent()).contains(&"mount_goto_rade".to_string()));
    let j = job(&h);
    assert_eq!((j["aborts"].as_u64(), j["done"].clone()), (Some(0), json!([1])));
    h.ks("new_mount_state", json!({"status": "Slewing"}));
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.advance(3);
    h.call("guide");
}

#[test]
fn a_held_job_skipped_or_deleted_is_not_charged() {
    let mut h = focused_guided_capture();
    h.gdetach();
    h.capture("Idle");
    assert_eq!(h.control("skip_job", Some("cal"))["ok"], true);
    h.advance(300);
    let j = job(&h);
    assert_eq!((j["aborts"].as_u64(), j["last_error"]["code"].as_str()), (Some(0), Some("skipped")));
    assert_eq!(h.e.persisted().consecutive_aborts, 0);

    let mut h = focused_guided_capture();
    h.gdetach();
    h.capture("Idle");
    let mut p = h.e.plan().clone();
    p.jobs.clear();
    let rev = p.rev;
    h.input(Input::PlanSave { req: json!(1), base_rev: rev, plan: serde_json::to_value(&p).unwrap() });
    assert_eq!(h.reply()["ok"], true);
    h.advance(300);
    assert!(!h.e.persisted().jobs.contains_key("cal"));
    assert_eq!(h.e.persisted().consecutive_aborts, 0);
}

#[test]
fn a_held_job_turned_off_is_not_charged() {
    // A second job guided by junos-guider keeps the run waiting.
    let mut p = junos_plan(vec![StepKind::Focus, StepKind::Guide, StepKind::Capture], 5, 5);
    let mut b = p.jobs[0].clone();
    b.id = "b".into();
    p.jobs.push(b);
    let mut h = running(p);
    h.ks("new_focus_state", json!({"status": "In Progress"}));
    h.ks("new_focus_state", json!({"status": "Complete"}));
    let (id, _) = h.call("guide");
    h.gok(&id);
    h.gstate("Guiding");
    h.settled();
    h.run_batch();
    h.seqv(1, 5);
    h.gdetach();
    h.capture("Idle");
    let mut p = h.e.plan().clone();
    p.jobs[0].enabled = false;
    let rev = p.rev;
    h.input(Input::PlanSave { req: json!(1), base_rev: rev, plan: serde_json::to_value(&p).unwrap() });
    assert_eq!(h.reply()["ok"], true);
    h.advance(300);
    assert_eq!(h.state()["run"], "waiting");
    let j = job(&h);
    assert_eq!((j["aborts"].as_u64(), j["last_error"].is_null()), (Some(0), true));
    assert_eq!(h.e.persisted().consecutive_aborts, 0);
}

#[test]
fn no_hold_during_a_park_and_wait() {
    let mut p = junos_plan(vec![StepKind::Guide, StepKind::Capture], 5, 5);
    p.jobs[0].steps[1].policy = Some(Policy {
        retries: 0, on_fail: OnFail::ParkAndWait { min: 10 }, ..Policy::default_for(&StepKind::Capture)
    });
    let mut h = guided(p);
    h.run_batch();
    h.capture("Aborted");
    h.advance(10);
    assert!(h.has_log("park_and_wait"));
    h.gdetach();
    assert!(!h.has_log("guider_away"), "the job reruns from its first step anyway");
    assert_eq!(h.state()["active"]["detail"], "parking");
}
