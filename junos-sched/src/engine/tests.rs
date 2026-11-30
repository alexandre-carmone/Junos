//! The engine against a scripted KStars and a fake clock.

use serde_json::{json, Value};

use super::*;
use crate::model::{Frame, FrameKind, Job, Policy, Rig, Step};

/// 2026-11-30 21:00 UTC.
pub(super) const T0: i64 = 1_796_036_400_000 + 10 * 3_600_000;

pub(super) struct H {
    pub(super) e:   Engine,
    pub(super) now: i64,
    pub(super) out: Vec<Out>,
}

impl H {
    /// A log line with this code was written.
    pub(super) fn has_log(&self, code: &str) -> bool {
        self.e.persisted().log.iter().any(|l| l.code == code)
    }

    pub(super) fn new(plan: Plan) -> H {
        H::with(plan, None)
    }

    pub(super) fn with(plan: Plan, persisted: Option<Persisted>) -> H {
        let cfg = EngineCfg { utc_offset_min: 0, esq_dir: "/q/esq".into() };
        H { e: Engine::new(plan, persisted, cfg), now: T0, out: Vec::new() }
    }

    pub(super) fn input(&mut self, i: Input) {
        let o = self.e.handle(self.now, i);
        self.out.extend(o);
    }

    pub(super) fn ks(&mut self, ty: &str, payload: Value) {
        self.input(Input::Ks(json!({"type": ty, "payload": payload}).to_string()));
    }

    pub(super) fn capture(&mut self, status: &str) {
        self.ks("new_capture_state", json!({"status": status, "train": "Main"}));
    }

    pub(super) fn seqv(&mut self, n: u32, of: u32) {
        self.ks("new_capture_state", json!({"seqv": n, "seqr": of, "seql": ""}));
    }

    /// KStars attached, Ekos online with the "Sim" profile, Capture idle.
    pub(super) fn online(&mut self) {
        self.input(Input::KsAttached(true));
        self.ks("new_connection_state", json!({"connected": true, "online": true}));
        self.ks("get_profiles", json!({"selectedProfile": "Sim", "profiles": []}));
        self.capture("Idle");
    }

    /// Advance the clock `secs` seconds, one tick a second.
    pub(super) fn advance(&mut self, secs: i64) {
        for _ in 0..secs {
            self.now += 1000;
            self.input(Input::Tick);
        }
    }

    pub(super) fn control(&mut self, action: &str, job: Option<&str>) -> Value {
        self.input(Input::Control { req: json!("r1"), action: action.into(), job: job.map(str::to_string), id: None });
        self.reply()
    }

    /// The last `junos_sched_reply` payload sent.
    pub(super) fn reply(&self) -> Value {
        self.out.iter().rev().find_map(|o| match o {
            Out::Publish { text } => {
                let v: Value = serde_json::from_str(text).unwrap();
                (v["type"] == "junos_sched_reply").then(|| v["payload"].clone())
            }
            _ => None,
        }).expect("a reply")
    }

    pub(super) fn take(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    /// The KStars commands sent since the last take, parsed.
    pub(super) fn sent(&mut self) -> Vec<Value> {
        self.take().into_iter().filter_map(|o| match o {
            Out::Ks(t) => Some(serde_json::from_str(&t).unwrap()),
            _ => None,
        }).collect()
    }

    pub(super) fn state(&self) -> Value {
        self.e.state_json()
    }

    /// Expect a batch load since the last take; answer it, start Capture.
    /// Returns the batch's `.esq`.
    pub(super) fn run_batch(&mut self) -> String {
        let outs = self.take();
        let (path, xml) = outs.iter().find_map(|o| match o {
            Out::WriteFile { path, contents } => Some((path.clone(), contents.clone())),
            _ => None,
        }).expect("a batch written");
        assert!(outs.iter().any(|o| matches!(o, Out::Ks(t) if t.contains("capture_load_sequence_file") && t.contains(&path))));
        self.ks("capture_load_sequence_file", json!({"result": true, "path": path}));
        assert!(types(&self.sent()).contains(&"capture_start".to_string()));
        self.capture("Capturing");
        xml
    }
}

pub(super) fn types(v: &[Value]) -> Vec<String> {
    v.iter().map(|m| m["type"].as_str().unwrap().to_string()).collect()
}

pub(super) fn count_of(xml: &str) -> u32 {
    let a = xml.find("<Count>").unwrap() + 7;
    xml[a..a + xml[a..].find('<').unwrap()].parse().unwrap()
}

pub(super) fn frame(kind: FrameKind, count: u32) -> Frame {
    Frame { kind, exposure: if kind == FrameKind::Bias { 0.0 } else { 10.0 }, count, ..Frame::default() }
}

pub(super) fn plan(frames: Vec<Frame>, steps: Vec<Step>) -> Plan {
    let job = Job { id: "cal".into(), name: "Calibration".into(), rig: "Sim".into(), steps, frames, ..Job::default() };
    let rig = Rig { profile: "Sim".into(), camera: "CCD Simulator".into(), ..Rig::default() };
    Plan { rigs: vec![rig], jobs: vec![job], ..Plan::default() }
}

fn darks(count: u32) -> Plan {
    plan(vec![frame(FrameKind::Dark, count)], vec![Step::new(StepKind::Capture)])
}

/// A plan whose Capture step has its own policy.
fn darks_with(count: u32, policy: Policy) -> Plan {
    plan(vec![frame(FrameKind::Dark, count)], vec![Step { kind: StepKind::Capture, policy: Some(policy) }])
}

pub(super) fn job(h: &H) -> Value {
    h.state()["jobs"][0].clone()
}

pub(super) fn started(h: &mut H) {
    h.online();
    h.take();
    assert_eq!(h.control("start", None)["ok"], true);
}

#[test]
fn darks_run_end_to_end() {
    let mut h = H::new(darks(3));
    started(&mut h);
    assert_eq!(h.state()["run"], "running");
    let xml = h.run_batch();
    assert_eq!(count_of(&xml), 3);
    assert!(xml.contains("<Type>Dark</Type>") && xml.contains("<GuideDitherPerJob>-1</GuideDitherPerJob>"));
    assert_eq!(h.state()["batch"]["planned"], 3);
    for n in 1..=3 {
        h.ks("new_capture_state", json!({"expv": 5.0, "expr": 10.0}));
        h.seqv(n, 3);
    }
    assert_eq!(job(&h)["done"], json!([3]));
    h.capture("Idle");
    h.advance(1);
    h.capture("Complete");
    assert_eq!(job(&h)["status"], "done");
    assert_eq!(h.state()["run"], "stopped");
    assert_eq!(h.e.persisted().jobs["cal"].done, vec![3]);
    // The state and the log went to the browsers and to disk.
    let outs = h.take();
    assert!(outs.iter().any(|o| matches!(o, Out::Persist { file: PersistFile::State, .. })));
    assert!(outs.iter().any(|o| matches!(o, Out::Publish { text } if text.contains("junos_sched_log"))));
}

#[test]
fn idle_then_complete_moves_to_the_next_row() {
    let mut h = H::new(plan(vec![frame(FrameKind::Dark, 2), frame(FrameKind::Bias, 4)], vec![Step::new(StepKind::Capture)]));
    started(&mut h);
    h.run_batch();
    h.seqv(1, 2);
    h.seqv(2, 2);
    h.capture("Idle");
    h.advance(3);
    h.capture("Complete");
    assert_eq!(h.state()["run"], "running");
    let outs = h.out.clone();
    assert!(!outs.iter().any(|o| matches!(o, Out::Ks(t) if t.contains("capture_stop"))), "Complete is idle enough");
    let xml = h.run_batch();
    assert!(xml.contains("<Type>Bias</Type>"));
    assert_eq!(count_of(&xml), 4);
    assert_eq!(job(&h)["done"], json!([2, 0]));
}

#[test]
fn an_outside_idle_pauses_the_run() {
    let mut h = H::new(darks(3));
    started(&mut h);
    h.run_batch();
    h.seqv(1, 3);
    h.capture("Idle");
    h.advance(6);
    assert_eq!(h.state()["run"], "paused");
    assert_eq!(h.e.persisted().intent, Intent::Paused);
    assert!(!types(&h.sent()).contains(&"capture_start".to_string()));
    // Resume picks the job up with what is left.
    assert_eq!(h.control("resume", None)["ok"], true);
    assert_eq!(count_of(&h.run_batch()), 2);
}

#[test]
fn an_abort_retries_with_the_frames_left() {
    let mut h = H::new(darks(5));
    started(&mut h);
    h.run_batch();
    h.seqv(1, 5);
    h.seqv(2, 5);
    h.capture("Aborted");
    assert_eq!(h.state()["active"]["attempt"], 2);
    assert_eq!(h.state()["active"]["detail"], "retry_wait");
    h.take();
    h.advance(4);
    assert!(!h.take().iter().any(|o| matches!(o, Out::WriteFile { .. })), "the retry waits its 5 s");
    h.advance(1);
    assert_eq!(count_of(&h.run_batch()), 3);
    assert_eq!(job(&h)["done"], json!([2]));
}

#[test]
fn a_refused_load_puts_the_job_in_error() {
    let mut h = H::new(darks(3));
    started(&mut h);
    h.take();
    h.ks("capture_load_sequence_file", json!({"result": false, "path": "/q/esq/cal.esq"}));
    assert_eq!(job(&h)["status"], "error");
    assert_eq!(job(&h)["last_error"]["code"], "load_failed");
    assert_eq!(h.state()["run"], "stopped");
    // A Start clears the error.
    h.control("start", None);
    assert_eq!(job(&h)["status"], "running");
}

#[test]
fn a_stalled_camera_is_stopped_and_retried() {
    let mut h = H::new(darks(3));
    started(&mut h);
    h.run_batch();
    h.ks("new_capture_state", json!({"expv": 9.0, "expr": 10.0}));
    h.take();
    h.advance(129);
    assert!(!types(&h.sent()).contains(&"capture_stop".to_string()));
    h.advance(1);
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
    assert_eq!(h.e.persisted().log.back().unwrap().code, "camera_stall");
    // Our own stop's Idle is not an outside stop.
    h.capture("Idle");
    h.advance(5);
    assert_eq!(h.state()["run"], "running");
    assert_eq!(count_of(&h.run_batch()), 3);
}

#[test]
fn a_cooler_that_never_settles_times_out() {
    let mut h = H::new(darks(3));
    started(&mut h);
    h.run_batch();
    h.capture("Setting Temperature");
    h.take();
    h.advance(20 * 60 - 1);
    assert_eq!(h.state()["active"]["attempt"], 1, "no stall while cooling");
    h.advance(1);
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
    assert!(h.e.persisted().log.iter().any(|l| l.code == "cooler_timeout"));
    assert_eq!(h.state()["active"]["attempt"], 2);
}

#[test]
fn the_shutter_question_is_answered_from_the_rig() {
    let ask = json!({"title": "Dark Exposure", "message": "Does CCD Simulator have a shutter?",
                     "icon": 4, "timeout": 0, "buttons": ["&Yes", "&No"], "default": "&Yes"});
    let mut p = darks(3);
    p.rigs[0].camera_has_shutter = Some(false);
    let mut h = H::new(p);
    started(&mut h);
    h.run_batch();
    h.ks("dialog_get_info", ask.clone());
    let sent = h.sent();
    assert_eq!(sent.last().unwrap(), &json!({"type": "dialog_get_response", "payload": {"button": "No"}}));

    // Translated: told by its shape and the camera's name.
    let mut p = darks(3);
    p.rigs[0].camera_has_shutter = Some(true);
    let mut h = H::new(p);
    started(&mut h);
    h.run_batch();
    h.ks("dialog_get_info", json!({"title": "Exposition de noir", "message": "CCD Simulator a-t-il un obturateur ?",
                                   "icon": 4, "timeout": 0, "buttons": ["&Oui", "&Non"], "default": "&Oui"}));
    assert_eq!(h.sent().last().unwrap()["payload"]["button"], "Oui");
    // Another question during the batch is the user's: alert and pause.
    h.ks("dialog_get_info", json!({"title": "Question", "message": "Image transfer is disabled for this camera. Would you like to enable it?",
                                   "icon": 4, "buttons": ["Yes", "No"]}));
    assert!(!types(&h.sent()).contains(&"dialog_get_response".to_string()));
    assert_eq!(h.state()["run"], "paused");

    // Unknown: the user is asked through an alert, and the run waits.
    let mut h = H::new(darks(3));
    started(&mut h);
    h.run_batch();
    h.ks("dialog_get_info", ask);
    assert!(!types(&h.sent()).contains(&"dialog_get_response".to_string()));
    assert_eq!(h.state()["alerts"][0]["level"], "warn");
    assert_eq!(h.state()["run"], "paused");
}

#[test]
fn the_dark_cover_prompt_goes_on_only_for_a_covered_rig() {
    let cover = |title: &str, buttons: [&str; 2]| json!({"title": title, "icon": 2, "timeout": 0, "buttons": buttons,
        "message": "Cover the telescope in order to take a dark exposure.", "default": buttons[0]});
    // A rig with a cap: "Continue", whatever the language.
    let mut p = darks(3);
    p.rigs[0].cap = Some("Flip Flat".into());
    let mut h = H::new(p);
    started(&mut h);
    h.run_batch();
    h.ks("dialog_get_info", cover("Exposition de noir", ["Continuer", "Annuler"]));
    assert_eq!(h.sent().last().unwrap()["payload"]["button"], "Continuer");
    assert_eq!(h.state()["run"], "running");

    // Neither a cap nor a shutter: the scope would stay open.
    let mut h = H::new(darks(3));
    started(&mut h);
    h.run_batch();
    h.ks("dialog_get_info", cover("Dark Exposure", ["Continue", "Cancel"]));
    assert!(!types(&h.sent()).contains(&"dialog_get_response".to_string()));
    assert_eq!(h.state()["run"], "paused");
}

#[test]
fn a_kstars_drop_suspends_and_resumes_with_the_counts() {
    let mut h = H::new(darks(5));
    started(&mut h);
    h.run_batch();
    h.seqv(2, 5);
    h.input(Input::KsAttached(false));
    assert_eq!(h.state()["run"], "suspended");
    assert_eq!(h.state()["links"]["kstars"], false);
    h.take();
    h.advance(400);
    assert!(h.sent().is_empty(), "no command while suspended");
    assert!(h.e.persisted().log.iter().any(|l| l.code == "link_lost"));
    h.input(Input::KsAttached(true));
    h.ks("new_connection_state", json!({"connected": true, "online": true}));
    let t = types(&h.sent());
    assert!(t.contains(&"get_states".to_string()) && t.contains(&"capture_stop".to_string()));
    assert_eq!(h.state()["jobs"][0]["why_not"], "profile_unknown");
    h.ks("get_profiles", json!({"selectedProfile": "Sim"}));
    assert_eq!(h.state()["active"]["step"], 0);
    assert_eq!(count_of(&h.run_batch()), 3);
}

#[test]
fn a_restart_rebuilds_the_run() {
    let mut h = H::new(darks(5));
    started(&mut h);
    h.run_batch();
    h.seqv(2, 5);
    let saved = h.e.persisted().clone();
    assert_eq!(saved.intent, Intent::Running);

    // Same night: resume once KStars is online.
    let mut h2 = H::with(darks(5), Some(saved.clone()));
    h2.now = h.now + 60_000;
    h2.input(Input::Tick);
    assert_eq!(h2.state()["run"], "suspended");
    h2.online();
    assert_eq!(h2.state()["run"], "running");
    assert_eq!(count_of(&h2.run_batch()), 3);

    // KStars not back in 15 min: paused.
    let mut h3 = H::with(darks(5), Some(saved.clone()));
    h3.now = h.now;
    h3.advance(15 * 60 + 1);
    assert_eq!(h3.state()["run"], "paused");

    // Another night: paused with an alert.
    let mut h4 = H::with(darks(5), Some(Persisted { night: "2026-11-28".into(), ..saved }));
    h4.input(Input::Tick);
    assert_eq!(h4.state()["run"], "paused");
    assert_eq!(h4.state()["alerts"].as_array().unwrap().last().unwrap()["acked"], false);
    assert_eq!(h4.state()["jobs"][0]["done"], json!([2]));
}

/// A Capture policy with no retry and this `on_fail`.
fn final_fail(on_fail: OnFail) -> Policy {
    Policy { retries: 0, on_fail, ..Policy::default() }
}

#[test]
fn on_fail_continue_skips_the_step() {
    let unpark = Step { kind: StepKind::Unpark, policy: Some(Policy { retries: 0, on_fail: OnFail::Continue, ..Policy::default() }) };
    let mut h = H::new(plan(vec![frame(FrameKind::Dark, 2)], vec![unpark, Step::new(StepKind::Capture)]));
    h.online();
    h.ks("new_mount_state", json!({"status": "Error"}));
    h.take();
    h.control("start", None);
    assert_eq!(h.state()["active"]["kind"], "capture");
    assert!(h.e.persisted().log.iter().any(|l| l.code == "step_skipped"));
    h.run_batch();
}

#[test]
fn on_fail_abort_job_cools_down() {
    let mut h = H::new(darks_with(3, final_fail(OnFail::AbortJob { cooldown_min: 10 })));
    started(&mut h);
    h.run_batch();
    h.capture("Aborted");
    let j = job(&h);
    assert_eq!((j["status"].as_str(), j["aborts"].as_u64(), j["why_not"].as_str()), (Some("idle"), Some(1), Some("cooling")));
    assert_eq!(j["cooldown_until"], h.now + 600_000);
    assert_eq!(h.state()["run"], "waiting");
    h.take();
    h.advance(600);
    assert_eq!(h.state()["run"], "running");
    h.run_batch();
}

#[test]
fn on_fail_park_and_wait_reruns_the_job() {
    let mut h = H::new(darks_with(3, final_fail(OnFail::ParkAndWait { min: 1 })));
    started(&mut h);
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.run_batch();
    h.capture("Aborted");
    assert!(types(&h.sent()).contains(&"mount_park".to_string()));
    h.ks("new_mount_state", json!({"status": "Parking"}));
    h.ks("new_mount_state", json!({"status": "Parked"}));
    assert_eq!(h.state()["active"]["detail"], "park_wait");
    h.advance(59);
    assert!(!h.out.iter().any(|o| matches!(o, Out::WriteFile { .. })));
    h.advance(1);
    h.run_batch();
    assert_eq!(job(&h)["aborts"], 1);
}

#[test]
fn on_fail_stop_safe_parks() {
    let mut h = H::new(darks_with(3, final_fail(OnFail::Stop)));
    started(&mut h);
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.run_batch();
    h.capture("Aborted");
    assert_eq!(h.state()["run"], "safe_parked");
    assert!(types(&h.sent()).contains(&"mount_park".to_string()));
    assert_eq!(h.state()["alerts"].as_array().unwrap().last().unwrap()["level"], "critical");
    // Not parked 2 min later: parked again.
    h.advance(120);
    assert!(types(&h.sent()).contains(&"mount_park".to_string()));
    h.ks("new_mount_state", json!({"status": "Parked"}));
    h.advance(200);
    assert!(!types(&h.sent()).contains(&"mount_park".to_string()));
}

#[test]
fn aborts_in_a_row_safe_park() {
    let mut p = darks_with(3, final_fail(OnFail::AbortJob { cooldown_min: 0 }));
    p.settings.max_consecutive_aborts = 2;
    let mut h = H::new(p);
    started(&mut h);
    h.run_batch();
    h.capture("Aborted");
    assert_eq!(h.state()["run"], "running");
    h.run_batch();
    h.capture("Aborted");
    assert_eq!(h.state()["run"], "safe_parked");
    assert_eq!(h.e.persisted().consecutive_aborts, 2);
}

#[test]
fn a_calibration_batch_does_not_end_the_abort_streak() {
    let mut p = darks_with(3, final_fail(OnFail::AbortJob { cooldown_min: 20 }));
    p.jobs[0].frames[0].kind = FrameKind::Light;
    let mut darks = darks(1).jobs.remove(0);
    darks.id = "darks".into();
    p.jobs.push(darks);
    let mut h = H::new(p);
    started(&mut h);
    h.run_batch();
    h.capture("Aborted");
    assert_eq!(h.e.persisted().consecutive_aborts, 1);
    assert_eq!(h.state()["active"]["job"], "darks");
    h.run_batch();
    h.seqv(1, 1);
    h.capture("Complete");
    assert_eq!(h.e.persisted().jobs["darks"].status, JobStatus::Done);
    assert_eq!(h.e.persisted().consecutive_aborts, 1, "darks shoot under clouds too");
}

#[test]
fn retries_wait_their_delay_with_backoff_and_recover() {
    let unpark = |recovery| Step {
        kind: StepKind::Unpark,
        policy: Some(Policy { retries: 2, retry_delay_s: 10, backoff: true, recovery, on_fail: OnFail::Continue, ..Policy::default() }),
    };
    // (recovery, the unpark times after the first, in s)
    let cases = [
        (vec![], vec![10, 30]),
        (vec![Recovery::Wait { s: 5 }], vec![15, 40]),
        // A recovery that can't run (Track without a target) fails its retry: no unpark again.
        (vec![Recovery::Track], vec![]),
    ];
    for (recovery, want) in cases {
        let mut h = H::new(plan(vec![frame(FrameKind::Dark, 1)], vec![unpark(recovery.clone()), Step::new(StepKind::Capture)]));
        h.online();
        h.ks("new_mount_state", json!({"status": "Error"}));
        h.take();
        h.control("start", None);
        assert!(types(&h.sent()).contains(&"mount_unpark".to_string()));
        let t0 = h.now;
        let mut at = vec![];
        for _ in 0..60 {
            h.advance(1);
            if types(&h.sent()).contains(&"mount_unpark".to_string()) {
                at.push((h.now - t0) / 1000);
            }
        }
        assert_eq!(at, want, "{recovery:?}");
        assert!(h.e.persisted().log.iter().any(|l| l.code == "step_skipped"), "{recovery:?}");
    }
}

#[test]
fn start_is_refused_while_kstars_schedules() {
    let mut h = H::new(darks(3));
    h.online();
    h.ks("new_scheduler_state", json!({"status": 2}));
    let r = h.control("start", None);
    assert_eq!(r["ok"], false);
    assert_eq!(r["errors"][0]["code"], "kstars_scheduler");
    assert_eq!(h.state()["run"], "idle");
    h.ks("new_scheduler_state", json!({"status": 0}));
    assert_eq!(h.control("start", None)["ok"], true);
}

#[test]
fn a_browser_stop_pauses_without_a_retry() {
    let mut h = H::new(darks(3));
    started(&mut h);
    h.run_batch();
    h.input(Input::UserStop("mount_abort".into()));
    h.advance(3);
    h.capture("Aborted");
    assert_eq!(h.state()["run"], "paused");
    h.take();
    h.advance(30);
    assert!(!types(&h.sent()).contains(&"capture_load_sequence_file".to_string()));
}

#[test]
fn plan_saves_check_the_revision_and_the_running_job() {
    let mut h = H::new(darks(3));
    h.online();
    let save = |h: &mut H, base_rev: u64, p: &Plan| {
        h.input(Input::PlanSave { req: json!(7), base_rev, plan: serde_json::to_value(p).unwrap() });
        h.reply()
    };
    let mut p = darks(4);
    let r = save(&mut h, 3, &p);
    assert_eq!((r["ok"].as_bool(), r["errors"][0]["code"].as_str(), r["req"].as_i64()), (Some(false), Some("stale_rev"), Some(7)));
    let r = save(&mut h, 0, &p);
    assert_eq!((r["ok"].as_bool(), r["rev"].as_u64()), (Some(true), Some(1)));
    let outs = h.take();
    assert!(outs.iter().any(|o| matches!(o, Out::Persist { file: PersistFile::Plan, json } if json.contains("\"rev\":1"))));
    assert!(outs.iter().any(|o| matches!(o, Out::Publish { text } if text.contains("junos_sched_plan"))));

    p.jobs[0].steps.clear();
    assert_eq!(save(&mut h, 1, &p)["errors"][0]["code"], "no_capture");

    h.control("start", None);
    h.run_batch();
    let mut q = darks(6);
    q.rev = 1;
    assert_eq!(save(&mut h, 1, &q)["errors"][0]["code"], "running_job");
    // Settings may change mid-run.
    let mut q = darks(4);
    q.settings.max_aborts_per_job = 9;
    assert_eq!(save(&mut h, 1, &q)["ok"], true);
    assert_eq!(h.e.plan().rev, 2);
    // Not the job's rig, nor who guides on it.
    let mut r = q.clone();
    r.rigs.push(crate::model::Rig { profile: "Other".into(), ..r.rigs[0].clone() });
    r.jobs[0].rig = "Other".into();
    assert_eq!(save(&mut h, 2, &r)["errors"][0]["code"], "running_job");
    let mut r = q.clone();
    r.rigs[0].guider = crate::model::Guider::Junos { dither_every: 1, pixels: 3.0, ra_only: false, settle: Default::default() };
    assert_eq!(save(&mut h, 2, &r)["errors"][0]["code"], "running_job");
}

#[test]
fn skip_and_reset_a_job() {
    let mut h = H::new(darks(3));
    started(&mut h);
    h.run_batch();
    h.seqv(1, 3);
    h.take();
    // Not reset while it runs.
    assert_eq!(h.control("reset_job", Some("cal"))["errors"][0]["code"], "job_active");
    assert_eq!(h.control("skip_job", Some("cal"))["ok"], true);
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
    assert_eq!((job(&h)["status"].as_str(), job(&h)["skipped"].as_bool()), (Some("aborted"), Some(true)));
    assert_eq!(h.state()["run"], "stopped");
    // Unskip: idle again, its count kept.
    assert_eq!(h.control("unskip", Some("cal"))["ok"], true);
    let j = job(&h);
    assert_eq!((j["status"].as_str(), j["skipped"].as_bool(), j["done"].clone()), (Some("idle"), Some(false), json!([1])));
    assert!(j["last_error"].is_null() && j["cooldown_until"].is_null());
    assert_eq!(h.control("unskip", Some("cal"))["errors"][0]["code"], "not_aborted");
    assert_eq!(h.control("reset_job", Some("cal"))["ok"], true);
    assert_eq!(job(&h)["done"], json!([0]));
    assert_eq!(h.control("reset_job", Some("nope"))["errors"][0]["code"], "no_job");
    assert_eq!(h.control("ack", None)["ok"], true);
}

#[test]
fn unticking_the_running_job_stops_it() {
    let mut h = H::new(darks(3));
    started(&mut h);
    h.run_batch();
    h.seqv(1, 3);
    h.take();
    let mut p = darks(3);
    p.rev = 0;
    p.jobs[0].enabled = false;
    h.input(Input::PlanSave { req: json!(1), base_rev: 0, plan: serde_json::to_value(&p).unwrap() });
    assert_eq!(h.reply()["ok"], true);
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
    let j = job(&h);
    assert_eq!((j["status"].as_str(), j["aborts"].as_u64(), j["why_not"].as_str()), (Some("idle"), Some(0), Some("disabled")));
    assert!(h.state()["active"].is_null());
    // Our stop's Idle is no outside stop.
    h.capture("Idle");
    h.advance(6);
    assert_ne!(h.state()["run"], "paused");
}

#[test]
fn wait_and_open_cap_steps() {
    let steps = vec![Step::new(StepKind::Wait { s: 30 }), Step::new(StepKind::OpenCap), Step::new(StepKind::Capture)];
    let mut p = plan(vec![frame(FrameKind::Dark, 1)], steps);
    p.rigs[0].cap = Some("Flip Flat".into());
    let mut h = H::new(p);
    started(&mut h);
    assert_eq!(h.state()["active"]["deadline"], h.now + 30_000);
    h.take();
    h.advance(29);
    assert!(h.sent().is_empty());
    h.advance(1);
    let sent = h.sent();
    assert_eq!(sent[0], json!({"type": "device_property_set", "payload": {"device": "Flip Flat", "property": "CAP_PARK",
        "elements": [{"name": "UNPARK", "state": 1}, {"name": "PARK", "state": 0}]}}));
    // Unanswered: asked again every 3 s.
    h.advance(3);
    assert_eq!(types(&h.sent()), vec!["device_property_set", "device_property_get"]);
    let cap = |state: i64, unpark: i64| json!({"device": "Flip Flat", "name": "CAP_PARK", "state": state,
        "switches": [{"name": "PARK", "state": 1 - unpark}, {"name": "UNPARK", "state": unpark}]});
    h.ks("device_property_get", cap(2, 0));
    assert_eq!(h.state()["active"]["kind"], "open_cap");
    h.ks("device_property_get", cap(1, 1));
    assert_eq!(h.state()["active"]["kind"], "capture");
    h.run_batch();
}

#[test]
fn a_stop_is_kept_over_a_restart() {
    let mut h = H::new(darks(5));
    started(&mut h);
    h.run_batch();
    h.control("stop", None);
    assert_eq!(h.e.persisted().intent, Intent::Stopped);
    let mut h2 = H::with(darks(5), Some(h.e.persisted().clone()));
    h2.now = h.now + 60_000;
    h2.online();
    h2.advance(5);
    assert_eq!(h2.state()["run"], "idle");
    assert!(!types(&h2.sent()).contains(&"capture_stop".to_string()), "the user's own capture is left alone");

    // From Paused too.
    let mut h = H::new(darks(5));
    started(&mut h);
    h.control("pause", None);
    h.control("stop", None);
    assert_eq!(h.e.persisted().intent, Intent::Stopped);
}

#[test]
fn a_park_under_way_is_kept_over_a_restart() {
    let mut h = H::new(darks(5));
    started(&mut h);
    h.run_batch();
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.ks("new_mount_state", json!({"status": "Error"}));
    assert_eq!(h.state()["run"], "safe_parked");
    assert!(h.e.persisted().parking);
    // The server restarts before the mount says Parked.
    let mut h2 = H::with(darks(5), Some(h.e.persisted().clone()));
    h2.now = h.now + 60_000;
    h2.online();
    assert_eq!((h2.state()["run"].as_str(), h2.state()["reason_code"].as_str()), (Some("safe_parked"), Some("restart_park")));
    // Not before get_states' answer says where the mount is.
    h2.advance(1);
    assert!(!types(&h2.sent()).contains(&"mount_park".to_string()));
    h2.ks("new_mount_state", json!({"status": "Tracking"}));
    assert!(types(&h2.sent()).contains(&"mount_park".to_string()));
    h2.ks("new_mount_state", json!({"status": "Parked"}));
    h2.advance(1);
    assert!(!h2.e.persisted().parking);
    assert_eq!(h2.state()["run"], "stopped");
}

/// A run safe parked, the server restarted before the mount said Parked.
fn restarted_while_parking(after_ms: i64) -> H {
    let mut h = H::new(darks(5));
    started(&mut h);
    h.run_batch();
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.ks("new_mount_state", json!({"status": "Error"}));
    let mut h2 = H::with(darks(5), Some(h.e.persisted().clone()));
    h2.now = h.now + after_ms;
    h2
}

#[test]
fn a_restored_park_without_a_mount_status_parks_after_10_s() {
    let mut h = restarted_while_parking(60_000);
    h.online();
    h.advance(9);
    assert!(!types(&h.sent()).contains(&"mount_park".to_string()));
    h.advance(1);
    assert!(types(&h.sent()).contains(&"mount_park".to_string()));
}

#[test]
fn stop_calls_off_a_restored_park() {
    let mut h = restarted_while_parking(60_000);
    h.input(Input::Tick);
    assert_eq!(h.state()["run"], "safe_parked");
    h.control("stop", None);
    assert_eq!(h.state()["run"], "stopped");
    h.online();
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.advance(15);
    assert!(!types(&h.sent()).contains(&"mount_park".to_string()));
    assert!(!h.e.persisted().parking);
}

#[test]
fn a_restored_park_expires_with_the_night() {
    // Back the next afternoon: another night, no park.
    let mut h = restarted_while_parking(18 * 3_600_000);
    h.online();
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.advance(15);
    assert!(!types(&h.sent()).contains(&"mount_park".to_string()));
    assert!(h.has_log("restart_park_dropped"));
    assert_eq!(h.state()["run"], "idle");
    assert!(!h.e.persisted().parking);

    // Restored tonight, KStars only online after the night is over.
    let mut h = restarted_while_parking(60_000);
    h.input(Input::Tick);
    assert_eq!(h.state()["run"], "safe_parked");
    h.now += 18 * 3_600_000;
    h.online();
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.advance(15);
    assert!(!types(&h.sent()).contains(&"mount_park".to_string()));
    assert!(h.has_log("restart_park_dropped"));
    assert_eq!(h.state()["run"], "stopped");
    assert!(!h.e.persisted().parking);
}

#[test]
fn a_safe_park_starts_over_after_a_kstars_drop() {
    let mut h = H::new(darks_with(3, final_fail(OnFail::Stop)));
    started(&mut h);
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.run_batch();
    h.capture("Aborted");
    assert!(types(&h.sent()).contains(&"mount_park".to_string()));
    h.advance(15);
    h.input(Input::KsAttached(false));
    h.advance(45);
    h.take();
    h.input(Input::KsAttached(true));
    h.ks("new_connection_state", json!({"connected": true, "online": true}));
    assert!(types(&h.sent()).contains(&"mount_park".to_string()), "parked again on the new session");
    h.advance(15);
    h.ks("new_mount_state", json!({"status": "Parked"}));
    assert!(!h.e.persisted().log.iter().any(|l| l.code == "no_mount"));
    assert!(h.e.persisted().log.iter().any(|l| l.code == "parked"));
}

#[test]
fn a_stop_while_safe_parked_still_parks() {
    let mut h = H::new(darks_with(3, final_fail(OnFail::Stop)));
    started(&mut h);
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.run_batch();
    h.capture("Aborted");
    h.take();
    h.control("stop", None);
    assert_eq!(h.state()["run"], "stopped");
    h.advance(120);
    assert!(types(&h.sent()).contains(&"mount_park".to_string()));
}

#[test]
fn park_and_wait_respects_the_abort_limit() {
    let mut p = darks_with(3, final_fail(OnFail::ParkAndWait { min: 1 }));
    p.settings.max_aborts_per_job = 1;
    let mut h = H::new(p);
    started(&mut h);
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.run_batch();
    h.capture("Aborted");
    assert_eq!(job(&h)["status"], "aborted");
    assert!(h.state()["active"].is_null());
    assert!(!h.e.persisted().log.iter().any(|l| l.code == "park_and_wait"));
    // Nothing left: the night ends (with its own park).
    assert_eq!(h.state()["run"], "stopped");
}

#[test]
fn a_park_that_never_ends_safe_parks() {
    let mut h = H::new(darks_with(3, final_fail(OnFail::ParkAndWait { min: 1 })));
    started(&mut h);
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.run_batch();
    h.capture("Aborted");
    h.ks("new_mount_state", json!({"status": "Parking"}));
    h.ks("new_mount_state", json!({"status": "Idle"}));
    h.advance(299);
    assert!(h.state()["active"].is_object());
    h.advance(1);
    assert_eq!(h.state()["run"], "safe_parked");
}

#[test]
fn park_and_wait_outlives_a_kstars_drop() {
    let mut h = H::new(darks_with(3, final_fail(OnFail::ParkAndWait { min: 30 })));
    started(&mut h);
    h.ks("new_mount_state", json!({"status": "Tracking"}));
    h.run_batch();
    h.capture("Aborted");
    h.ks("new_mount_state", json!({"status": "Parked"}));
    h.advance(60);
    h.input(Input::KsAttached(false));
    h.advance(60);
    h.online();
    h.take();
    h.advance(5);
    assert_eq!(job(&h)["why_not"], "cooling");
    assert!(!h.take().iter().any(|o| matches!(o, Out::WriteFile { .. })));
    h.advance(28 * 60);
    h.run_batch();
}

#[test]
fn a_start_forgets_the_abort_streak() {
    let mut p = darks_with(3, final_fail(OnFail::AbortJob { cooldown_min: 0 }));
    p.settings.max_consecutive_aborts = 2;
    p.settings.max_aborts_per_job = 9;
    let mut h = H::new(p);
    started(&mut h);
    for _ in 0..2 {
        h.run_batch();
        h.capture("Aborted");
    }
    assert_eq!(h.state()["run"], "safe_parked");
    assert_eq!(h.control("start", None)["ok"], true);
    assert_eq!(h.e.persisted().consecutive_aborts, 0);
    h.run_batch();
    h.capture("Aborted");
    assert_eq!(h.state()["run"], "running", "one abort is not a streak");
}

#[test]
fn a_plan_that_failed_to_load_keeps_the_progress() {
    let mut saved = Persisted::default();
    saved.jobs.insert("cal".into(), JobProgress { done: vec![2], ..JobProgress::default() });
    let mut h = H::with(Plan::default(), Some(saved));
    h.input(Input::Tick);
    assert_eq!(h.e.persisted().jobs["cal"].done, vec![2]);
}

/// Running, then KStars dropped and came back: the engine's `capture_stop`
/// on the way back, and the job's batch running again.
fn back_from_a_drop() -> H {
    let mut h = H::new(darks(5));
    started(&mut h);
    h.run_batch();
    h.input(Input::KsAttached(false));
    h.online();
    assert_eq!(count_of(&h.run_batch()), 5);
    h
}

#[test]
fn a_reattach_waits_quietly_for_the_profile() {
    let mut h = H::new(darks(5));
    started(&mut h);
    h.run_batch();
    h.input(Input::KsAttached(false));
    assert_eq!(job(&h)["why_not"], "kstars_away");
    h.input(Input::KsAttached(true));
    assert_eq!(job(&h)["why_not"], "ekos_offline");
    h.ks("new_connection_state", json!({"connected": true, "online": true}));
    h.advance(2);
    assert!(!h.e.persisted().log.iter().any(|l| l.code == "waiting"));
    assert_ne!(h.state()["run"], "waiting");
    h.ks("get_profiles", json!({"selectedProfile": "Sim"}));
    assert_eq!(h.state()["active"]["kind"], "capture");
}

#[test]
fn a_browser_stop_right_after_a_reattach_pauses() {
    let mut h = back_from_a_drop();
    h.advance(5);
    h.input(Input::UserStop("capture_stop".into()));
    h.capture("Idle");
    assert_eq!(h.state()["run"], "paused");
    assert_eq!(h.state()["reason"], "Capture was stopped from a browser");
    assert_eq!(h.state()["reason_code"], "browser_stop");
}

#[test]
fn a_resume_forgets_the_browser_stop() {
    let mut h = H::new(darks(3));
    started(&mut h);
    h.run_batch();
    h.capture("Capturing");
    h.seqv(1, 3);
    h.input(Input::UserStop("capture_stop".into()));
    h.capture("Idle");
    assert_eq!(h.state()["run"], "paused");
    h.advance(3);
    h.control("resume", None);
    h.advance(1);
    h.run_batch();
    h.capture("Capturing");
    h.seqv(1, 2);
    h.seqv(2, 2);
    // The batch's own end, within 15 s of the stop: not the user's.
    h.capture("Idle");
    h.capture("Complete");
    assert_eq!(h.state()["run"], "stopped");
}

#[test]
fn the_state_speaks_in_codes() {
    let mut h = H::new(darks(3));
    started(&mut h);
    assert_eq!(h.state()["active"]["detail"], "capture_loading");
    h.run_batch();
    let a = h.state()["active"].clone();
    assert_eq!((a["detail"].as_str(), a["status"].as_str()), (Some("capture"), Some("Capturing")));
    h.input(Input::KsAttached(false));
    let s = h.state();
    assert_eq!((s["reason_code"].as_str(), s["jobs"][0]["why_not"].as_str()), (Some("kstars_away"), Some("kstars_away")));
    h.control("stop", None);
    assert_eq!(h.state()["reason_code"], "user_stop");
}

#[test]
fn a_save_reply_follows_its_plan() {
    let mut h = H::new(darks(3));
    h.take();
    h.input(Input::PlanSave { req: json!(1), base_rev: 0, plan: serde_json::to_value(darks(4)).unwrap() });
    let order: Vec<String> = h.take().into_iter().filter_map(|o| match o {
        Out::Publish { text } => serde_json::from_str::<Value>(&text).ok().map(|v| v["type"].as_str().unwrap().to_string()),
        _ => None,
    }).collect();
    let at = |t: &str| order.iter().position(|x| x == t).unwrap();
    assert!(at("junos_sched_plan") < at("junos_sched_reply"), "{order:?}");
}

#[test]
fn an_outside_stop_right_after_a_reattach_pauses() {
    let mut h = back_from_a_drop();
    h.advance(5);
    h.capture("Idle");
    h.advance(6);
    assert_eq!(h.state()["run"], "paused");
}

#[test]
fn a_stale_complete_does_not_count_a_batch() {
    let mut h = H::new(darks(3));
    started(&mut h);
    let outs = h.take();
    let path = outs.iter().find_map(|o| match o {
        Out::WriteFile { path, .. } => Some(path.clone()),
        _ => None,
    }).unwrap();
    h.ks("capture_load_sequence_file", json!({"result": true, "path": path}));
    // The probe's answer repeats the last batch's status.
    h.advance(20);
    h.capture("Complete");
    assert_eq!(job(&h)["done"], json!([0]));
    h.advance(10);
    assert_eq!(h.state()["active"]["attempt"], 2);
    assert!(h.e.persisted().log.iter().any(|l| l.code == "no_response"));
}

#[test]
fn a_new_batch_shows_no_old_count() {
    let mut h = H::new(plan(vec![frame(FrameKind::Dark, 2), frame(FrameKind::Bias, 4)], vec![Step::new(StepKind::Capture)]));
    started(&mut h);
    h.run_batch();
    h.ks("new_capture_state", json!({"expv": 5.0, "expr": 10.0}));
    h.seqv(2, 2);
    assert_eq!(h.state()["batch"]["seqv"], 2);
    h.capture("Complete");
    h.run_batch();
    let b = h.state()["batch"].clone();
    assert_eq!((b["row"].as_u64(), b["seqv"].as_u64(), b["expv"].as_f64()), (Some(1), None, None));
    h.seqv(1, 4);
    assert_eq!(h.state()["batch"]["seqv"], 1);
}

#[test]
fn a_refused_load_after_a_browser_stop_is_still_an_error() {
    let mut h = H::new(darks(3));
    started(&mut h);
    h.take();
    h.input(Input::UserStop("align_stop".into()));
    h.ks("capture_load_sequence_file", json!({"result": false, "path": "/q/esq/cal.esq"}));
    assert_eq!(job(&h)["status"], "error");
}

#[test]
fn kstars_own_scheduler_pauses_the_run() {
    let mut h = H::new(darks(3));
    started(&mut h);
    h.run_batch();
    h.ks("new_scheduler_state", json!({"status": 1}));
    assert_eq!(h.state()["run"], "paused");
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
}
