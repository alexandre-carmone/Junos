//! Junos mode: labels for the run states, job statuses and step kinds
//! junos-server sends, and the times its state carries.

use junos_sched::model::{FrameKind, StepKind};
use serde_json::Value;

use crate::i18n::Translations;

/// Label and badge class for `junos_sched_state.run`.
pub fn run_label(tr: &'static Translations, run: &str) -> (&'static str, &'static str) {
    match run {
        "running" => (tr.jsched_run_running, "badge badge--ok"),
        "waiting" => (tr.jsched_run_waiting, "badge badge--info"),
        "suspended" => (tr.jsched_run_suspended, "badge badge--warn"),
        "paused" => (tr.jsched_run_paused, "badge badge--warn"),
        "safe_parked" => (tr.jsched_run_safe_parked, "badge badge--err"),
        "stopped" => (tr.jsched_run_stopped, "badge"),
        _ => (tr.jsched_run_idle, "badge"),
    }
}

/// The run holds the rig: anything but idle or stopped.
pub fn run_active(run: &str) -> bool {
    !matches!(run, "" | "idle" | "stopped")
}

/// Label and text colour for a job's status; an unknown one as sent.
pub fn job_status_label(tr: &'static Translations, status: &str) -> (String, &'static str) {
    let (label, cls) = match status {
        "" | "idle" => (tr.jsched_job_idle, "text-text-muted"),
        "waiting" => (tr.jsched_job_waiting, "text-text"),
        "running" => (tr.jsched_job_running, "text-state-ok"),
        "paused" => (tr.jsched_job_paused, "text-state-warn"),
        "cooldown" | "cooling" => (tr.jsched_job_cooldown, "text-state-warn"),
        "aborted" => (tr.jsched_job_aborted, "text-state-warn"),
        "error" => (tr.jsched_job_error, "text-state-err"),
        "skipped" => (tr.jsched_job_skipped, "text-text-muted"),
        "done" | "complete" => (tr.jsched_job_done, "text-text-blue"),
        other => return (other.to_string(), "text-text"),
    };
    (label.to_string(), cls)
}

/// A step kind's `"type"` tag (`model::StepKind`'s serde name).
pub fn kind_tag(kind: &StepKind) -> &'static str {
    match kind {
        StepKind::Unpark => "unpark",
        StepKind::Track => "track",
        StepKind::Align => "align",
        StepKind::Focus => "focus",
        StepKind::Guide => "guide",
        StepKind::Capture => "capture",
        StepKind::Park => "park",
        StepKind::OpenCap => "open_cap",
        StepKind::Wait { .. } => "wait",
    }
}

/// A step kind by its tag, as the state's `active.kind` names it.
pub fn kind_label(tr: &'static Translations, tag: &str) -> &'static str {
    match tag {
        "unpark" => tr.jsched_step_unpark,
        "track" => tr.jsched_step_track,
        "align" => tr.jsched_step_align,
        "focus" => tr.jsched_step_focus,
        "guide" => tr.jsched_step_guide,
        "capture" => tr.jsched_step_capture,
        "park" => tr.jsched_step_park,
        "open_cap" => tr.jsched_step_open_cap,
        "wait" => tr.jsched_step_wait,
        _ => "?",
    }
}

pub fn frame_kind_label(kind: FrameKind) -> &'static str {
    match kind {
        FrameKind::Light => "Light",
        FrameKind::Dark => "Dark",
        FrameKind::Bias => "Bias",
        FrameKind::Flat => "Flat",
    }
}

/// A time from the state as Unix ms: the server's unix seconds, or ms
/// already (anything past 1e11 can't be seconds).
pub fn to_ms(v: &Value) -> Option<f64> {
    let x = v.as_f64().filter(|x| x.is_finite() && *x > 0.0)?;
    Some(if x < 1e11 { x * 1000.0 } else { x })
}

/// "HH:MM:SS", local time.
pub fn hms(ms: f64) -> String {
    let d = js_sys::Date::new(&ms.into());
    format!("{:02}:{:02}:{:02}", d.get_hours(), d.get_minutes(), d.get_seconds())
}

/// Time left as "m:ss", or "h:mm:ss" past the hour; "0:00" once over.
pub fn countdown(ms_left: f64) -> String {
    let s = (ms_left / 1000.0).max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// A reason the server gives — a string, a list of them, or an object with a
/// `text` — as one line.
pub fn reason_text(v: &Value) -> Option<String> {
    let s = match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(reason_text).collect::<Vec<_>>().join(" \u{00b7} "),
        Value::Object(o) => o.get("text").and_then(reason_text).unwrap_or_else(|| v.to_string()),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    Some(s).filter(|s| !s.is_empty())
}

/// Why a job doesn't run (`junos_sched_state.jobs[].why_not`, a code) in
/// the page's language; `None` when the card already says it — its status
/// (done, aborted, error) or its unticked box (disabled). An unknown code
/// shows as sent.
pub fn why_not_text(tr: &'static Translations, v: &Value) -> Option<String> {
    let label = match v.as_str()? {
        "" | "disabled" | "done" | "aborted" | "error" => return None,
        "invalid" => tr.jsched_why_invalid,
        "library_scan" => tr.jsched_why_library_scan,
        "cooling" => tr.jsched_why_cooling,
        "kstars_away" => tr.jsched_why_kstars_away,
        "ekos_offline" => tr.jsched_why_ekos_offline,
        "profile_unknown" => tr.jsched_why_profile_unknown,
        "other_profile" => tr.jsched_why_other_profile,
        "too_late" => tr.jsched_why_too_late,
        "too_early" => tr.jsched_why_too_early,
        "no_site" => tr.jsched_why_no_site,
        "daylight" => tr.jsched_why_daylight,
        "below_alt" => tr.jsched_why_below_alt,
        "horizon" => tr.jsched_why_horizon,
        "moon" => tr.jsched_why_moon,
        "guider_away" => tr.jsched_why_guider_away,
        "sky_window" => tr.jsched_why_sky_window,
        "sky_wait" => tr.jsched_why_sky_wait,
        "dawn" => tr.jsched_why_dawn,
        other => return Some(other.to_string()),
    };
    Some(label.to_string())
}

/// Why the run is in its state (`junos_sched_state.reason_code`) in the
/// page's language; the English `reason` for a code it doesn't know. A
/// failed step or park keeps the English detail (the job, the failure).
pub fn run_reason(tr: &'static Translations, state: &Value) -> Option<String> {
    let text = reason_text(&state["reason"]);
    let label = match state["reason_code"].as_str().unwrap_or_default() {
        "restart_wait" => tr.jsched_reason_restart_wait,
        "restart_paused" => tr.jsched_reason_restart_paused,
        "restart_timeout" => tr.jsched_reason_restart_timeout,
        "kstars_away" => tr.jsched_why_kstars_away,
        "ekos_offline" => tr.jsched_why_ekos_offline,
        "kstars_scheduler" => tr.jsched_reason_kstars_scheduler,
        "user_stop" => tr.jsched_reason_user_stop,
        "user_pause" => tr.jsched_reason_user_pause,
        "wait_online" => tr.jsched_reason_wait_online,
        "browser_stop" => tr.jsched_reason_browser_stop,
        "outside_stop" => tr.jsched_reason_outside_stop,
        "abort_streak" => tr.jsched_reason_abort_streak,
        "browser_park" => tr.jsched_reason_browser_park,
        "mount_parked" => tr.jsched_reason_mount_parked,
        "mount_error" => tr.jsched_reason_mount_error,
        "dialog" => tr.jsched_reason_dialog,
        "all_done" => tr.jsched_reason_all_done,
        "dawn" => tr.jsched_reason_dawn,
        "night_over" => tr.jsched_reason_night_over,
        "waiting" => tr.jsched_reason_waiting,
        "filler" => tr.jsched_reason_filler,
        code @ ("park_failed" | "step_failed") => {
            let label = if code == "park_failed" { tr.jsched_reason_park_failed } else { tr.jsched_reason_step_failed };
            return Some(match text {
                Some(t) => format!("{label} \u{00b7} {t}"),
                None => label.to_string(),
            });
        }
        _ => return text,
    };
    Some(label.to_string())
}

/// What the active step is doing (`active.detail`, a code) in the page's
/// language: a module's own KStars status (`active.status`) as sent, a
/// recovery by its kind, an unknown code as sent.
pub fn detail_text(tr: &'static Translations, active: &Value) -> Option<String> {
    let status = active["status"].as_str().unwrap_or_default();
    let label = match active["detail"].as_str()? {
        "" => return None,
        "mount" | "capture" | "align" | "focus" | "guide" => return Some(status.to_string()).filter(|s| !s.is_empty()),
        "recovery" => return Some(kind_label(tr, status)).filter(|l| *l != "?").map(str::to_string),
        "retry_wait" => tr.jsched_detail_retry_wait,
        "parking" => tr.jsched_detail_parking,
        "park_wait" => tr.jsched_detail_park_wait,
        "waiting" => tr.jsched_detail_waiting,
        "cap_opening" => tr.jsched_detail_cap_opening,
        "capture_stopping" => tr.jsched_detail_capture_stopping,
        "capture_loading" => tr.jsched_detail_capture_loading,
        "capture_starting" => tr.jsched_detail_capture_starting,
        "capture_aborted" => tr.jsched_detail_capture_aborted,
        "done" => tr.jsched_detail_done,
        "unparking" => tr.jsched_detail_unparking,
        "settling" => tr.jsched_detail_settling,
        "slewing" => tr.jsched_detail_slewing,
        "goto_sent" => tr.jsched_detail_goto_sent,
        "align_slewing" => tr.jsched_detail_align_slewing,
        "guide_stopping" => tr.jsched_detail_guide_stopping,
        "guide_clearing" => tr.jsched_detail_guide_clearing,
        "guider_away" => tr.jsched_detail_guider_away,
        "guider_connecting" => tr.jsched_detail_guider_connecting,
        "guider_stopping" => tr.jsched_detail_guider_stopping,
        "capture_dithering" => tr.jsched_detail_capture_dithering,
        "capture_reguiding" => tr.jsched_detail_capture_reguiding,
        other => return Some(other.to_string()),
    };
    Some(label.to_string())
}

/// A validation issue (`model::validate`'s `code`) in the page's language,
/// with the row or step its English text names.
pub fn issue_text(tr: &'static Translations, code: &str, text: &str) -> String {
    let label = match code {
        "job_id" => tr.jsched_issue_job_id,
        "job_id_duplicate" => tr.jsched_issue_job_id_duplicate,
        "job_id_reserved" => tr.jsched_issue_job_id_reserved,
        "rig_missing" => tr.jsched_issue_rig_missing,
        "rig_duplicate" => tr.jsched_issue_rig_duplicate,
        "no_capture" => tr.jsched_issue_no_capture,
        "needs_target" => tr.jsched_issue_needs_target,
        "no_frames" => tr.jsched_issue_no_frames,
        "frame_count" => tr.jsched_issue_frame_count,
        "frame_exposure" => tr.jsched_issue_frame_exposure,
        "sky_flat_alone" => tr.jsched_issue_sky_flat_alone,
        "sky_flat_adu" => tr.jsched_issue_sky_flat_adu,
        "after_guide" => tr.jsched_issue_after_guide,
        "open_cap_no_cap" => tr.jsched_issue_open_cap_no_cap,
        _ => return text.to_string(),
    };
    // "row 3: …" names a frame row; "Track needs a target" / "Align after
    // Guide …" a step.
    if let Some(row) = text.strip_prefix("row ").and_then(|r| r.split(':').next()) {
        return format!("#{row} \u{00b7} {label}");
    }
    match code {
        "needs_target" | "after_guide" => {
            let step = text.split_whitespace().next().unwrap_or_default().to_lowercase();
            format!("{} \u{00b7} {label}", kind_label(tr, &step))
        }
        _ => label.to_string(),
    }
}

/// One error from a `junos_sched_reply`: a string, or an issue object.
pub fn reply_error(tr: &'static Translations, e: &Value) -> String {
    match e {
        Value::String(s) => s.clone(),
        Value::Object(o) => {
            let text = o.get("text").and_then(Value::as_str).unwrap_or_default();
            let msg = match o.get("code").and_then(Value::as_str) {
                Some(code) => issue_text(tr, code, text),
                None => text.to_string(),
            };
            match o.get("job").and_then(Value::as_str) {
                Some(job) => format!("{job}: {msg}"),
                None => msg,
            }
        }
        other => other.to_string(),
    }
}
