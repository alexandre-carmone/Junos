//! The run's state that outlives the process: `state.json`.
//!
//! Frame counts are junos-owned: KStars resets its own on every sequence
//! load, so `done` is the only record of what a job has shot.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::model::Frame;

/// The log keeps this many lines (the `junos_sched_log` sticky too).
pub const LOG_CAP: usize = 300;
/// And this many alerts, the oldest acked ones dropped first.
pub const ALERT_CAP: usize = 50;

/// What the user last asked of the run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Intent {
    #[default]
    Stopped,
    Running,
    Paused,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    #[default]
    Idle,
    Running,
    Done,
    /// Aborted too often, or skipped: not tonight any more.
    Aborted,
    /// A configuration problem (a sequence KStars refused): until a Start.
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    Critical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErrInfo {
    /// `step`, `config`, `user`, `link` or `safety`.
    pub class: String,
    pub code:  String,
    pub text:  String,
    /// Unix ms.
    pub t:     i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JobProgress {
    /// Frames shot per row.
    pub done:           Vec<u32>,
    /// Each row's signature (`row_sig`) when `done` was counted: a row
    /// edited into another keeps nothing.
    pub rows_sig:       Vec<u64>,
    pub status:         JobStatus,
    /// Aborts tonight.
    pub aborts:         u32,
    /// Unix ms.
    pub cooldown_until: Option<i64>,
    pub last_error:     Option<ErrInfo>,
    /// A sky flat job found the sky too dark or too bright: it waits for
    /// the next twilight, after this (unix ms).
    pub sky_until:      Option<i64>,
}

impl JobProgress {
    /// Match `done` to the job's rows: a row keeps its count when a row of
    /// the same signature had one, whatever its place.
    pub fn align(&mut self, frames: &[Frame]) {
        let sigs: Vec<u64> = frames.iter().map(row_sig).collect();
        if sigs == self.rows_sig && self.done.len() == sigs.len() {
            return;
        }
        let mut old: Vec<Option<(u64, u32)>> =
            self.rows_sig.iter().zip(&self.done).map(|(s, d)| Some((*s, *d))).collect();
        self.done = sigs
            .iter()
            .map(|s| {
                old.iter_mut()
                    .find(|o| o.is_some_and(|(sig, _)| sig == *s))
                    .and_then(Option::take)
                    .map_or(0, |(_, d)| d)
            })
            .collect();
        self.rows_sig = sigs;
    }

    pub fn complete(&self, frames: &[Frame]) -> bool {
        frames.iter().enumerate().all(|(i, f)| self.done.get(i).copied().unwrap_or(0) >= f.count)
    }
}

/// A row's identity, its count aside: FNV-1a over its JSON.
pub fn row_sig(f: &Frame) -> u64 {
    let text = serde_json::to_string(&Frame { count: 0, ..f.clone() }).unwrap_or_default();
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogLine {
    /// Unix ms.
    pub t:     i64,
    pub level: LogLevel,
    pub job:   Option<String>,
    /// The step's index in its job.
    pub step:  Option<usize>,
    pub code:  String,
    pub text:  String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alert {
    pub id:    u64,
    pub level: LogLevel,
    pub text:  String,
    /// Unix ms.
    pub t:     i64,
    pub acked: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Persisted {
    pub intent:             Intent,
    /// The local date at the night's start (noon to noon), `YYYY-MM-DD`.
    pub night:              String,
    /// The job the run was in.
    pub active:             Option<String>,
    pub jobs:               BTreeMap<String, JobProgress>,
    /// Job aborts in a row, whatever the job; a good batch of a job with
    /// lights or sky flats resets it.
    pub consecutive_aborts: u32,
    /// A park the run asked for (a safe park, the night's end) is not
    /// confirmed yet: a restart parks again.
    pub parking:            bool,
    pub log:                VecDeque<LogLine>,
    pub alerts:             Vec<Alert>,
    pub next_alert:         u64,
}

/// The night `now` belongs to: the local date, rolled over at local noon.
pub fn night_of(now_ms: i64, utc_offset_min: i32) -> String {
    let local = now_ms + utc_offset_min as i64 * 60_000 - 12 * 3_600_000;
    let (y, m, d) = civil_from_days(local.div_euclid(86_400_000));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Days since 1970-01-01 to (year, month, day) (Howard Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FrameKind;

    #[test]
    fn nights_roll_over_at_local_noon() {
        // 2026-11-30 11:00 UTC.
        let t = 1_796_036_400_000;
        assert_eq!(night_of(t, 0), "2026-11-29");
        assert_eq!(night_of(t, 60), "2026-11-30");
        assert_eq!(night_of(t + 3_600_000, 0), "2026-11-30");
        assert_eq!(night_of(0, 0), "1969-12-31");
    }

    #[test]
    fn counts_follow_their_rows() {
        let dark = Frame { kind: FrameKind::Dark, exposure: 300.0, count: 10, ..Frame::default() };
        let bias = Frame { kind: FrameKind::Bias, count: 50, ..Frame::default() };
        let mut p = JobProgress::default();
        p.align(&[dark.clone(), bias.clone()]);
        p.done = vec![4, 7];
        // Reordered, a count changed: the counts follow; an edited row restarts.
        p.align(&[Frame { count: 30, ..bias.clone() }, dark.clone()]);
        assert_eq!(p.done, vec![7, 4]);
        p.align(&[bias, Frame { exposure: 600.0, ..dark }]);
        assert_eq!(p.done, vec![7, 0]);
    }
}
