//! Library jobs and the dark filler against a scripted KStars, the library
//! index fed as the server would.

use serde_json::json;

use super::tests::{count_of, plan, types, H, T0};
use super::*;
use crate::calib::{CalKind, BIAS_EXPOSURE};
use crate::model::{Constraints, Filler, Frame, Step};

const LIB: &str = "/caps/Calibration";
const MIN: i64 = 60_000;

/// A light job, `m31` (300 s frames), that may run from `start_after`;
/// the rig has a cap; the filler needs `gap` min.
fn light_plan(start_after: i64, gap: u32) -> Plan {
    let frames = vec![Frame { exposure: 300.0, count: 10, ..Frame::default() }];
    let mut p = plan(frames, vec![Step::new(StepKind::Capture)]);
    p.jobs[0].id = "m31".into();
    p.jobs[0].constraints = Constraints { start_after: Some(start_after), ..Constraints::default() };
    p.rigs[0].cap = Some("Flip Flat".into());
    p.settings.filler = Some(Filler { min_gap_min: gap });
    p
}

fn cal(kind: CalKind, exposure: Option<f64>) -> CalFrame {
    CalFrame {
        path: "/caps/Calibration/x.fits".into(),
        mtime: 0,
        size: 0,
        kind,
        camera: "CCD Simulator".into(),
        exposure,
        gain: None,
        offset: None,
        bin: (1, 1),
        dims: (1280, 1024),
        temp: None,
        filter: None,
        date_obs: Some(T0 - 86_400_000),
    }
}

fn frames(bias: usize, darks: usize, exposure: f64) -> Vec<CalFrame> {
    let mut v = vec![cal(CalKind::Bias, Some(0.0)); bias];
    v.extend(vec![cal(CalKind::Dark, Some(exposure)); darks]);
    v
}

impl H {
    fn library(&mut self, frames: Vec<CalFrame>) {
        let since = self.now;
        self.input(Input::Library { dir: LIB.into(), frames, since });
    }

    fn rescans(&mut self) -> usize {
        self.out.iter().filter(|o| **o == Out::LibraryRescan).count()
    }

}

/// Online, the library known, the run started.
fn run(p: Plan, lib: Vec<CalFrame>) -> H {
    let mut h = H::new(p);
    h.online();
    h.library(lib);
    h.take();
    assert_eq!(h.control("start", None)["ok"], true);
    h
}

#[test]
fn the_filler_shoots_the_bias_in_a_gap() {
    let mut h = run(light_plan(T0 + 2 * 60 * MIN, 15), vec![]);
    let s = h.state();
    assert_eq!((s["run"].as_str(), s["reason_code"].as_str()), (Some("running"), Some("filler")));
    assert_eq!(s["active"]["job"], FILLER);
    assert_eq!(s["jobs"][0]["why_not"], "too_early");
    assert!(h.has_log("filler"));
    let xml = h.run_batch();
    // The bias first, all 50 in one batch, into the library.
    assert!(xml.contains("<Type>Bias</Type>"), "{xml}");
    assert_eq!(count_of(&xml), 50);
    assert!(xml.contains(&format!("<Exposure>{BIAS_EXPOSURE}</Exposure>")));
    assert!(xml.contains(&format!("<FITSDirectory>{LIB}</FITSDirectory>")));
}

#[test]
fn no_filler_in_a_short_gap() {
    // m31 may run in 10 min: too soon for a 15 min gap.
    let mut h = run(light_plan(T0 + 10 * MIN, 15), vec![]);
    assert_eq!(h.state()["run"], "waiting");
    assert!(h.state()["active"].is_null());
    h.advance(60);
    assert!(!types(&h.sent()).contains(&"capture_load_sequence_file".to_string()));
    // A 5 min gap is long enough.
    let h = run(light_plan(T0 + 10 * MIN, 5), vec![]);
    assert_eq!(h.state()["active"]["job"], FILLER);
}

#[test]
fn no_filler_without_a_cap_or_a_shutter() {
    let mut p = light_plan(T0 + 2 * 60 * MIN, 15);
    p.rigs[0].cap = None;
    let mut h = run(p.clone(), vec![]);
    h.advance(30);
    assert_eq!(h.state()["run"], "waiting");
    assert!(h.state()["active"].is_null());
    // An unknown shutter is no shutter; a shutter is enough.
    p.rigs[0].camera_has_shutter = Some(false);
    assert!(run(p.clone(), vec![]).state()["active"].is_null());
    p.rigs[0].camera_has_shutter = Some(true);
    assert_eq!(run(p.clone(), vec![]).state()["active"]["job"], FILLER);
    // Nor when it is off, or nothing is missing.
    p.settings.filler = None;
    assert!(run(p.clone(), vec![]).state()["active"].is_null());
    p.settings.filler = Some(Filler::default());
    assert!(run(p, frames(50, 20, 300.0)).state()["active"].is_null());
}

#[test]
fn the_filler_can_be_skipped_and_brought_back() {
    let mut h = run(light_plan(T0 + 2 * 60 * MIN, 15), vec![]);
    h.run_batch();
    // Not reset while it runs; skipped, it stops and stays off tonight.
    assert_eq!(h.control("reset_job", Some(FILLER))["errors"][0]["code"], "job_active");
    assert_eq!(h.control("skip_job", Some(FILLER))["ok"], true);
    assert!(types(&h.sent()).contains(&"capture_stop".to_string()));
    assert!(h.state()["active"].is_null());
    h.capture("Idle");
    h.library(vec![]);
    h.advance(30);
    assert!(h.state()["active"].is_null());
    assert_eq!(h.state()["filler_off"], true);
    // Unskip turns it on again.
    assert_eq!(h.control("unskip", Some(FILLER))["ok"], true);
    assert_eq!(h.state()["filler_off"], false);
    assert_eq!(h.control("unskip", Some(FILLER))["errors"][0]["code"], "not_aborted");
    h.advance(11);
    assert_eq!(h.state()["active"]["job"], FILLER);
}

#[test]
fn darks_after_the_bias_in_batches_of_ten_minutes() {
    let mut h = run(light_plan(T0 + 2 * 60 * MIN, 15), vec![]);
    h.run_batch();
    h.seqv(50, 50);
    h.capture("Idle");
    h.capture("Complete");
    // The batch is the filler's whole job: the library is scanned again,
    // and nothing starts before an index from after that.
    assert_eq!(h.e.persisted().jobs[FILLER].status, JobStatus::Done);
    assert_eq!(h.rescans(), 1);
    assert_eq!(h.state()["run"], "waiting");
    assert!(h.state()["active"].is_null());
    h.take();
    h.advance(20);
    h.input(Input::Library { dir: LIB.into(), frames: frames(50, 0, 0.0), since: h.now - 30_000 });
    h.advance(20);
    assert!(h.state()["active"].is_null(), "an index from before the rescan");
    // Then the dark set: 300 s frames, two to a batch.
    h.library(frames(50, 0, 0.0));
    assert_eq!(h.state()["active"]["job"], FILLER);
    let xml = h.run_batch();
    assert!(xml.contains("<Type>Dark</Type>") && xml.contains("<Exposure>300</Exposure>"), "{xml}");
    assert_eq!(count_of(&xml), 2);
    assert_eq!(h.e.persisted().consecutive_aborts, 0);

    // That batch's frames never reach the library: no more filler tonight.
    h.seqv(2, 2);
    h.capture("Complete");
    h.take();
    h.advance(1);
    h.library(frames(50, 0, 0.0));
    assert!(h.has_log("library_no_progress"));
    h.advance(30);
    assert!(h.state()["active"].is_null());
    assert!(!types(&h.sent()).contains(&"capture_load_sequence_file".to_string()));
}

#[test]
fn a_long_dark_is_a_batch_of_one() {
    let mut p = light_plan(T0 + 2 * 60 * MIN, 15);
    p.jobs[0].frames[0].exposure = 900.0;
    let mut h = run(p, frames(50, 0, 0.0));
    let xml = h.run_batch();
    assert!(xml.contains("<Exposure>900</Exposure>"));
    assert_eq!(count_of(&xml), 1);
}

#[test]
fn a_rising_target_stops_the_filler_without_an_abort() {
    // 600 s darks, m31 from 16 min on.
    let mut p = light_plan(T0 + 16 * MIN, 15);
    p.jobs[0].frames[0].exposure = 600.0;
    let mut h = run(p, frames(50, 0, 0.0));
    assert_eq!(h.state()["active"]["job"], FILLER);
    h.run_batch();
    h.advance(10 * 60);
    h.ks("new_capture_state", json!({"expv": 10.0, "expr": 600.0}));
    h.take();
    h.advance(6 * 60);
    let sent = types(&h.sent());
    assert!(sent.contains(&"capture_stop".to_string()), "{sent:?}");
    let s = h.state();
    assert_eq!(s["active"]["job"], "m31");
    assert_eq!(s["reason_code"], "");
    assert!(h.has_log("filler_yield"));
    let p = &h.e.persisted().jobs[FILLER];
    assert_eq!((p.status, p.aborts, p.cooldown_until), (JobStatus::Idle, 0, None));
    assert_eq!(h.e.persisted().consecutive_aborts, 0);
    // Our stop's Idle is no outside stop.
    h.capture("Idle");
    h.advance(10);
    assert_eq!(h.state()["run"], "running");
}

#[test]
fn no_filler_in_a_paused_run() {
    let mut h = run(light_plan(T0 + 2 * 60 * MIN, 15), vec![]);
    assert_eq!(h.control("pause", None)["ok"], true);
    assert!(h.state()["active"].is_null());
    h.library(vec![]);
    h.advance(30);
    assert_eq!(h.state()["run"], "paused");
    assert!(h.state()["active"].is_null());
}

/// `m31` never runs tonight (too early); a Library job `lib` after it,
/// its saved rows out of date.
fn library_plan() -> Plan {
    let mut p = light_plan(T0 + 20 * 60 * MIN, 15);
    p.settings.filler = None;
    p.jobs.push(Job {
        id: "lib".into(),
        rig: "Sim".into(),
        kind: JobKind::Library,
        steps: vec![Step::new(StepKind::Capture)],
        frames: vec![Frame { kind: FrameKind::Dark, exposure: 60.0, count: 3, ..Frame::default() }],
        fits_dir: "/elsewhere".into(),
        ..Job::default()
    });
    p
}

#[test]
fn a_library_job_shoots_what_is_missing() {
    let mut h = H::new(library_plan());
    h.online();
    h.take();
    h.control("start", None);
    // No index yet.
    assert_eq!(h.state()["jobs"][1]["why_not"], "library_scan");
    assert!(h.state()["active"].is_null());
    h.library(frames(45, 18, 300.0));
    let s = h.state();
    assert_eq!(s["active"]["job"], "lib");
    assert_eq!(s["jobs"][1]["total"], json!([5, 2]));
    let xml = h.run_batch();
    assert!(xml.contains("<Type>Bias</Type>") && xml.contains(&format!("<FITSDirectory>{LIB}</FITSDirectory>")));
    assert_eq!(count_of(&xml), 5);
    h.seqv(5, 5);
    h.capture("Complete");
    let xml = h.run_batch();
    assert!(xml.contains("<Type>Dark</Type>") && xml.contains("<Exposure>300</Exposure>"));
    assert_eq!(count_of(&xml), 2);
    h.seqv(2, 2);
    h.capture("Complete");
    assert_eq!(h.state()["jobs"][1]["status"], "done");
    assert_eq!(h.rescans(), 1);
    // The library has them: done it stays.
    h.library(frames(50, 20, 300.0));
    assert_eq!(h.state()["jobs"][1]["status"], "done");
    assert!(!h.has_log("library_no_progress"));
}

#[test]
fn a_library_job_with_nothing_missing_is_done() {
    let mut h = H::new(library_plan());
    h.online();
    h.library(frames(50, 20, 300.0));
    h.take();
    h.control("start", None);
    let j = &h.state()["jobs"][1];
    assert_eq!((j["status"].as_str(), j["why_not"].as_str()), (Some("done"), Some("done")));
    assert_eq!(h.state()["run"], "waiting");
    assert!(!types(&h.sent()).contains(&"capture_load_sequence_file".to_string()));
    // Old frames no longer count: it runs again.
    let mut old = frames(50, 20, 300.0);
    for f in &mut old {
        f.date_obs = Some(T0 - 200 * 86_400_000);
    }
    h.library(old);
    assert_eq!(h.state()["active"]["job"], "lib");
}

#[test]
fn a_library_job_whose_frames_go_astray_stops_for_the_night() {
    let mut h = H::new(library_plan());
    h.online();
    h.library(frames(50, 19, 300.0));
    h.take();
    h.control("start", None);
    let xml = h.run_batch();
    assert_eq!(count_of(&xml), 1);
    h.seqv(1, 1);
    h.capture("Complete");
    h.library(frames(50, 19, 300.0));
    let j = &h.state()["jobs"][1];
    assert_eq!((j["status"].as_str(), j["last_error"]["code"].as_str()), (Some("aborted"), Some("library_no_progress")));
}

#[test]
fn a_plan_save_keeps_the_running_filler() {
    let mut h = run(light_plan(T0 + 2 * 60 * MIN, 15), vec![]);
    h.run_batch();
    // A plan saved while the filler runs keeps it and its counts.
    let mut p = h.e.plan().clone();
    p.jobs[0].name = "Andromeda".into();
    let plan = serde_json::to_value(&p).unwrap();
    h.input(Input::PlanSave { req: json!("s"), base_rev: p.rev, plan });
    assert_eq!(h.reply()["ok"], true);
    assert_eq!(h.state()["active"]["job"], FILLER);
    assert!(h.e.persisted().jobs.contains_key(FILLER));
}
