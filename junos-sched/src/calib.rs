//! The calibration library: the darks and bias the plan's light frames
//! need, and which of them the library folder already holds.
//!
//! The server reads the folder's FITS headers into `CalFrame`s
//! (`CalFrame::from_header`); `requirements` lists the sets the enabled jobs
//! need, `missing` counts how far the library is from one, and `summary` is
//! the `junos_sched_library` payload. Flats are not library sets: they are
//! explicit jobs, shot with the night's optics.
//!
//! A frame matches a set when it is the same kind, camera (`INSTRUME`) and
//! binning, its gain and offset are within ±0.5, its sensor temperature
//! within `LibraryRules::temp_tol` of the set's (any, for a set without a
//! setpoint: an uncooled camera matches by age only), a dark's exposure
//! within ±max(0.5 %, 10 ms), and it is younger than `max_age_days`. A gain
//! or offset the set leaves to the camera (`None`) matches any.

use serde::{Deserialize, Serialize};

use crate::model::{Frame, FrameKind, JobKind, LibraryRules, Plan};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalKind {
    Bias,
    Dark,
    Flat,
}

impl CalKind {
    /// `IMAGETYP` / `FRAME` as cameras and capture programs write it:
    /// "Dark Frame", "Bias Frame", "Flat Field", "DARK", "Offset", … Lights,
    /// dark flats and anything else are `None`.
    pub fn parse(s: &str) -> Option<CalKind> {
        let s = s.trim().to_ascii_lowercase();
        let dark = s.contains("dark");
        let flat = s.contains("flat");
        match (dark, flat) {
            (true, true) => None,
            (true, false) => Some(CalKind::Dark),
            (false, true) => Some(CalKind::Flat),
            _ if s.contains("bias") || s.contains("offset") || s.contains("zero") => Some(CalKind::Bias),
            _ => None,
        }
    }
}

/// One calibration frame of the library, from its FITS header.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalFrame {
    pub path:     String,
    /// Unix seconds.
    pub mtime:    i64,
    pub size:     u64,
    pub kind:     CalKind,
    /// `INSTRUME`; empty when the header has none.
    pub camera:   String,
    /// Seconds.
    pub exposure: Option<f64>,
    pub gain:     Option<f64>,
    pub offset:   Option<f64>,
    pub bin:      (u32, u32),
    pub dims:     (u32, u32),
    /// The sensor temperature, °C.
    pub temp:     Option<f64>,
    pub filter:   Option<String>,
    /// `DATE-OBS`, unix ms.
    pub date_obs: Option<i64>,
}

impl CalFrame {
    /// The frame a FITS header describes; `None` for a light, a dark flat, a
    /// master (`NCOMBINE` > 1) or a frame of unknown kind. `get` returns a
    /// card's value, string quotes already removed. The kind comes from
    /// `IMAGETYP`, else `FRAME`.
    pub fn from_header(path: String, mtime: i64, size: u64, get: impl Fn(&str) -> Option<String>) -> Option<CalFrame> {
        let kind = CalKind::parse(&get("IMAGETYP").or_else(|| get("FRAME"))?)?;
        let num = |k: &str| get(k).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
        if num("NCOMBINE").is_some_and(|n| n > 1.0) {
            return None;
        }
        let whole = |k: &str, default: u32| num(k).map_or(default, |v| v.round().max(0.0) as u32);
        let text = |k: &str| get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        Some(CalFrame {
            path,
            mtime,
            size,
            kind,
            camera: text("INSTRUME").unwrap_or_default(),
            exposure: num("EXPTIME").or_else(|| num("EXPOSURE")),
            gain: num("GAIN"),
            offset: num("OFFSET"),
            bin: (whole("XBINNING", 1), whole("YBINNING", 1)),
            dims: (whole("NAXIS1", 0), whole("NAXIS2", 0)),
            temp: num("CCD-TEMP"),
            filter: text("FILTER"),
            date_obs: get("DATE-OBS").and_then(|d| parse_iso_ms(&d)),
        })
    }

    /// When it was shot, unix ms: `DATE-OBS`, else the file's mtime.
    pub fn time_ms(&self) -> i64 {
        self.date_obs.unwrap_or(self.mtime * 1000)
    }
}

/// A set the library holds or the plan needs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalKey {
    pub kind:     CalKind,
    pub camera:   String,
    pub bin:      (u32, u32),
    pub gain:     Option<f64>,
    pub offset:   Option<f64>,
    /// The sensor setpoint, °C; `None`: uncooled, any temperature.
    pub temp:     Option<f64>,
    /// Darks only, s.
    pub exposure: Option<f64>,
}

/// A bias frame's exposure, s: the shortest most drivers accept.
pub const BIAS_EXPOSURE: f64 = 0.001;

impl CalKey {
    /// A Library job's row shooting `count` frames of this set.
    pub fn frame(&self, count: u32) -> Frame {
        Frame {
            kind: match self.kind {
                CalKind::Bias => FrameKind::Bias,
                CalKind::Dark => FrameKind::Dark,
                CalKind::Flat => FrameKind::Flat,
            },
            exposure: self.exposure.unwrap_or(BIAS_EXPOSURE),
            count,
            bin: self.bin,
            gain: self.gain,
            offset: self.offset,
            temp: self.temp,
            ..Frame::default()
        }
    }
}

/// Why a set is short.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Too few matching frames, whatever their age.
    None,
    /// Some matching frames are too old to count.
    Old,
}

/// How far the library is from one set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Shortfall {
    /// Matching frames young enough.
    pub have:    u32,
    pub missing: u32,
    pub reason:  Reason,
}

/// The sets the enabled jobs need, bias first, each with the frames a set
/// takes (`LibraryRules::bias` / `darks`): one dark set per distinct (rig
/// camera, light exposure, gain, offset, binning, setpoint) and one bias set
/// per (camera, gain, offset, binning, setpoint). A job whose rig is missing
/// or names no camera needs nothing.
pub fn requirements(plan: &Plan) -> Vec<(CalKey, u32)> {
    let rules = &plan.settings.library;
    let mut bias: Vec<(CalKey, u32)> = Vec::new();
    let mut darks: Vec<(CalKey, u32)> = Vec::new();
    for job in plan.jobs.iter().filter(|j| j.enabled && j.kind == JobKind::Normal) {
        let Some(rig) = plan.rigs.iter().find(|r| r.profile == job.rig) else { continue };
        if rig.camera.is_empty() {
            continue;
        }
        for f in job.frames.iter().filter(|f| f.kind == FrameKind::Light) {
            let key = |kind, exposure| CalKey {
                kind,
                camera: rig.camera.clone(),
                bin: f.bin,
                gain: f.gain,
                offset: f.offset,
                temp: f.temp,
                exposure,
            };
            for (list, k, need) in [
                (&mut bias, key(CalKind::Bias, None), rules.bias),
                (&mut darks, key(CalKind::Dark, Some(f.exposure)), rules.darks),
            ] {
                if need > 0 && !list.iter().any(|(have, _)| *have == k) {
                    list.push((k, need));
                }
            }
        }
    }
    bias.extend(darks);
    bias
}

fn near(want: Option<f64>, got: Option<f64>, tol: f64) -> bool {
    match (want, got) {
        (None, _) => true,
        (Some(w), Some(g)) => (w - g).abs() <= tol,
        (Some(_), None) => false,
    }
}

/// Whether `f` belongs to the set `key`, its age aside.
pub fn matches(f: &CalFrame, key: &CalKey, rules: &LibraryRules) -> bool {
    f.kind == key.kind
        && f.camera.trim() == key.camera.trim()
        && f.bin == key.bin
        && near(key.gain, f.gain, 0.5)
        && near(key.offset, f.offset, 0.5)
        && near(key.temp, f.temp, rules.temp_tol)
        && near(key.exposure, f.exposure, key.exposure.map_or(0.0, |e| (e.abs() * 0.005).max(0.010)))
}

/// Young enough to count; `max_age_days` 0 is no limit.
fn young(f: &CalFrame, now_ms: i64, rules: &LibraryRules) -> bool {
    rules.max_age_days == 0 || now_ms - f.time_ms() <= i64::from(rules.max_age_days) * 86_400_000
}

/// How many of the `need` frames of set `key` the library still lacks.
pub fn missing(lib: &[CalFrame], key: &CalKey, need: u32, now_ms: i64, rules: &LibraryRules) -> Shortfall {
    let (mut have, mut old) = (0u32, 0u32);
    for f in lib.iter().filter(|f| matches(f, key, rules)) {
        if young(f, now_ms, rules) {
            have += 1;
        } else {
            old += 1;
        }
    }
    Shortfall {
        have,
        missing: need.saturating_sub(have),
        reason: if old > 0 { Reason::Old } else { Reason::None },
    }
}

/// A set the library holds: its frames grouped with gain and offset rounded
/// to whole numbers, the temperature to the nearest degree and a dark's
/// exposure to the millisecond.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LibSet {
    pub key:    CalKey,
    /// Frames, old ones included.
    pub count:  u32,
    /// The newest frame's time, unix ms.
    pub newest: i64,
}

/// A set the plan needs that the library lacks frames of.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Need {
    pub key:    CalKey,
    pub have:   u32,
    pub need:   u32,
    pub reason: Reason,
}

/// The `junos_sched_library` payload.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    /// Unix ms.
    pub scanned_at: i64,
    /// Darks then bias sets, by camera, exposure and temperature.
    pub sets:       Vec<LibSet>,
    /// In `requirements` order.
    pub missing:    Vec<Need>,
}

fn set_key(f: &CalFrame) -> CalKey {
    CalKey {
        kind: f.kind,
        camera: f.camera.clone(),
        bin: f.bin,
        gain: f.gain.map(f64::round),
        offset: f.offset.map(f64::round),
        temp: f.temp.map(f64::round),
        exposure: if f.kind == CalKind::Dark { f.exposure.map(|e| (e * 1000.0).round() / 1000.0) } else { None },
    }
}

pub fn summary(lib: &[CalFrame], plan: &Plan, now_ms: i64) -> Summary {
    let rules = &plan.settings.library;
    let mut sets: Vec<LibSet> = Vec::new();
    for f in lib.iter().filter(|f| f.kind != CalKind::Flat) {
        let key = set_key(f);
        match sets.iter_mut().find(|s| s.key == key) {
            Some(s) => {
                s.count += 1;
                s.newest = s.newest.max(f.time_ms());
            }
            None => sets.push(LibSet { key, count: 1, newest: f.time_ms() }),
        }
    }
    let num = |v: Option<f64>| v.unwrap_or(f64::NEG_INFINITY);
    sets.sort_by(|a, b| {
        b.key.kind.cmp(&a.key.kind)
            .then(a.key.camera.cmp(&b.key.camera))
            .then(num(a.key.exposure).total_cmp(&num(b.key.exposure)))
            .then(num(a.key.temp).total_cmp(&num(b.key.temp)))
            .then(num(a.key.gain).total_cmp(&num(b.key.gain)))
            .then(a.key.bin.cmp(&b.key.bin))
    });
    let missing = requirements(plan)
        .into_iter()
        .filter_map(|(key, need)| {
            let s = missing(lib, &key, need, now_ms, rules);
            (s.missing > 0).then_some(Need { key, have: s.have, need, reason: s.reason })
        })
        .collect();
    Summary { scanned_at: now_ms, sets, missing }
}

/// An ISO 8601 date-time as FITS writes `DATE-OBS` (UTC, no zone):
/// `2026-11-30T21:05:33.125`, `2026-11-30 21:05:33`, or a bare date. A
/// trailing `Z` is accepted.
pub fn parse_iso_ms(s: &str) -> Option<i64> {
    let s = s.trim().trim_end_matches('Z');
    let (date, time) = match s.find(['T', ' ']) {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s, ""),
    };
    let mut d = date.split('-');
    let (y, m, day): (i64, i64, i64) = (d.next()?.parse().ok()?, d.next()?.parse().ok()?, d.next()?.parse().ok()?);
    if d.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    let mut ms = 0i64;
    if !time.is_empty() {
        let mut t = time.split(':');
        let h: i64 = t.next()?.parse().ok()?;
        let mi: i64 = t.next()?.parse().ok()?;
        let sec: f64 = t.next().map_or(Some(0.0), |v| v.parse().ok())?;
        if t.next().is_some() || !(0..24).contains(&h) || !(0..60).contains(&mi) || !(0.0..61.0).contains(&sec) {
            return None;
        }
        ms = (h * 3600 + mi * 60) * 1000 + (sec * 1000.0).round() as i64;
    }
    // Days since 1970-01-01 (H. Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400_000 + ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Job, Rig};

    const DAY: i64 = 86_400_000;
    const NOW: i64 = 1_764_460_000_000;

    fn frame(kind: CalKind, exposure: Option<f64>, temp: Option<f64>, age_days: i64) -> CalFrame {
        CalFrame {
            path: "x.fits".into(),
            mtime: 0,
            size: 0,
            kind,
            camera: "ZWO CCD ASI294MM Pro".into(),
            exposure,
            gain: Some(120.0),
            offset: Some(30.0),
            bin: (1, 1),
            dims: (4144, 2822),
            temp,
            filter: None,
            date_obs: Some(NOW - age_days * DAY),
        }
    }

    fn dark_key() -> CalKey {
        CalKey {
            kind: CalKind::Dark,
            camera: "ZWO CCD ASI294MM Pro".into(),
            bin: (1, 1),
            gain: Some(120.0),
            offset: Some(30.0),
            temp: Some(-10.0),
            exposure: Some(300.0),
        }
    }

    fn plan() -> Plan {
        let light = |filter: &str, exposure| Frame {
            filter: Some(filter.into()),
            exposure,
            count: 10,
            gain: Some(120.0),
            offset: Some(30.0),
            temp: Some(-10.0),
            ..Frame::default()
        };
        let job = |id: &str, frames| Job { id: id.into(), rig: "Sim".into(), frames, ..Job::default() };
        let mut off = job("off", vec![light("L", 60.0)]);
        off.enabled = false;
        let mut norig = job("norig", vec![light("L", 10.0)]);
        norig.rig = "Other".into();
        Plan {
            rigs: vec![Rig { profile: "Sim".into(), camera: "ZWO CCD ASI294MM Pro".into(), ..Rig::default() }],
            jobs: vec![
                job("m31", vec![light("Ha", 300.0), light("OIII", 300.0), light("L", 120.0)]),
                // Its darks are taken from the folder's own calibration rows, not planned.
                job("cal", vec![Frame { kind: FrameKind::Dark, exposure: 30.0, ..Frame::default() }]),
                off,
                norig,
            ],
            ..Plan::default()
        }
    }

    #[test]
    fn kinds_from_header_strings() {
        for (s, k) in [("Dark Frame", Some(CalKind::Dark)), ("DARK", Some(CalKind::Dark)), ("Bias Frame", Some(CalKind::Bias)),
                       ("bias", Some(CalKind::Bias)), ("Offset", Some(CalKind::Bias)), ("Zero", Some(CalKind::Bias)),
                       ("Flat Field", Some(CalKind::Flat)), ("Flat Frame", Some(CalKind::Flat)), ("Light Frame", None),
                       ("LIGHT", None), ("Dark Flat", None), ("FlatDark", None), ("", None)] {
            assert_eq!(CalKind::parse(s), k, "{s}");
        }
    }

    #[test]
    fn frame_from_header() {
        let cards = [("IMAGETYP", "Dark Frame"), ("INSTRUME", "ZWO CCD ASI294MM Pro"), ("EXPTIME", "3.000000E+02"),
                     ("GAIN", "120"), ("OFFSET", "30."), ("XBINNING", "2"), ("YBINNING", "2"), ("NAXIS1", "2072"),
                     ("NAXIS2", "1411"), ("CCD-TEMP", "-9.8"), ("FILTER", "Ha"), ("DATE-OBS", "2026-11-30T21:05:33.125")];
        let get = |k: &str| cards.iter().find(|c| c.0 == k).map(|c| c.1.to_string());
        let f = CalFrame::from_header("/c/d.fits".into(), 5, 6, get).unwrap();
        assert_eq!(f.kind, CalKind::Dark);
        assert_eq!(f.camera, "ZWO CCD ASI294MM Pro");
        assert_eq!((f.exposure, f.gain, f.offset, f.temp), (Some(300.0), Some(120.0), Some(30.0), Some(-9.8)));
        assert_eq!((f.bin, f.dims), ((2, 2), (2072, 1411)));
        assert_eq!(f.filter.as_deref(), Some("Ha"));
        assert_eq!(f.date_obs, Some(1_796_072_733_125));

        // FRAME when IMAGETYP is missing, EXPOSURE for EXPTIME; bin 1, no date.
        let cards = [("FRAME", "Bias"), ("EXPOSURE", "0.001")];
        let get = |k: &str| cards.iter().find(|c| c.0 == k).map(|c| c.1.to_string());
        let f = CalFrame::from_header("b.fits".into(), 7, 0, get).unwrap();
        assert_eq!((f.kind, f.exposure, f.bin, f.date_obs, f.time_ms()), (CalKind::Bias, Some(0.001), (1, 1), None, 7000));

        // IMAGETYP wins over FRAME; lights, masters and kindless frames are skipped.
        let none = |cards: &[(&str, &str)]| {
            CalFrame::from_header(String::new(), 0, 0, |k| cards.iter().find(|c| c.0 == k).map(|c| c.1.to_string())).is_none()
        };
        assert!(none(&[("IMAGETYP", "Light Frame"), ("FRAME", "Dark")]));
        assert!(none(&[("IMAGETYP", "DARK"), ("NCOMBINE", "20")]));
        assert!(none(&[("EXPTIME", "1")]));
    }

    #[test]
    fn iso_dates() {
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00"), Some(0));
        assert_eq!(parse_iso_ms("2000-03-01"), Some(951_868_800_000));
        assert_eq!(parse_iso_ms("2024-02-29 12:00:00Z"), Some(1_709_208_000_000));
        assert_eq!(parse_iso_ms("1969-12-31T23:59:59.5"), Some(-500));
        for bad in ["", "2026-13-01", "2026-11-30T25:00:00", "30/11/2026", "2026-11-30Tnoon"] {
            assert_eq!(parse_iso_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn requirements_per_light_row() {
        let reqs = requirements(&plan());
        let keys: Vec<(CalKind, Option<f64>, u32)> = reqs.iter().map(|(k, n)| (k.kind, k.exposure, *n)).collect();
        // One bias set (same gain/offset/bin/temp for every row), one dark set
        // per exposure; the disabled job, the calibration rows and a job
        // without its rig need nothing.
        assert_eq!(keys, [(CalKind::Bias, None, 50), (CalKind::Dark, Some(300.0), 20), (CalKind::Dark, Some(120.0), 20)]);
        assert_eq!(reqs[1].0, dark_key());

        let mut p = plan();
        p.jobs[0].frames[1].bin = (2, 2);
        p.settings.library.bias = 0;
        let reqs = requirements(&p);
        assert_eq!(reqs.len(), 3, "bias off; a 2×2 row is a dark set of its own");
        assert!(reqs.iter().all(|(k, _)| k.kind == CalKind::Dark));
    }

    #[test]
    fn missing_counts_matching_young_frames() {
        let rules = LibraryRules::default();
        let key = dark_key();
        let mut lib = vec![
            frame(CalKind::Dark, Some(300.0), Some(-10.0), 1),
            frame(CalKind::Dark, Some(301.4), Some(-9.1), 89),   // within 0.5 % and 1 °C
            frame(CalKind::Dark, Some(302.0), Some(-10.0), 1),   // exposure off
            frame(CalKind::Dark, Some(300.0), Some(-8.5), 1),    // too warm
            frame(CalKind::Bias, Some(300.0), Some(-10.0), 1),   // other kind
            frame(CalKind::Dark, Some(300.0), Some(-10.0), 91),  // too old
        ];
        let s = missing(&lib, &key, 20, NOW, &rules);
        assert_eq!(s, Shortfall { have: 2, missing: 18, reason: Reason::Old });

        lib.pop();
        assert_eq!(missing(&lib, &key, 20, NOW, &rules).reason, Reason::None);
        assert_eq!(missing(&lib, &key, 2, NOW, &rules).missing, 0);

        // Gain, offset, binning and camera must match; a short exposure has ±10 ms.
        let mut f = frame(CalKind::Dark, Some(0.105), Some(-10.0), 0);
        let short = CalKey { exposure: Some(0.1), ..key.clone() };
        assert!(matches(&f, &short, &rules));
        f.gain = Some(120.6);
        assert!(!matches(&f, &short, &rules));
        f.gain = Some(119.6);
        f.offset = None;
        assert!(!matches(&f, &short, &rules));
        assert!(matches(&f, &CalKey { offset: None, ..short.clone() }, &rules), "a set without offset takes any");
        f.offset = Some(30.0);
        f.bin = (2, 2);
        assert!(!matches(&f, &short, &rules));
        f.bin = (1, 1);
        f.camera = "Other".into();
        assert!(!matches(&f, &short, &rules));

        // Uncooled: any temperature, even none; no age limit at 0 days.
        let warm = CalKey { temp: None, ..key.clone() };
        let mut f = frame(CalKind::Dark, Some(300.0), None, 400);
        assert_eq!(missing(&[f.clone()], &warm, 1, NOW, &rules).reason, Reason::Old);
        f.temp = Some(25.0);
        assert_eq!(missing(&[f], &warm, 1, NOW, &LibraryRules { max_age_days: 0, ..rules }).missing, 0);
    }

    #[test]
    fn summary_groups_sets_and_lists_what_is_missing() {
        let mut lib: Vec<CalFrame> = (0..20).map(|i| frame(CalKind::Dark, Some(300.0), Some(-10.2 + i as f64 * 0.02), i)).collect();
        lib.extend((0..5).map(|i| frame(CalKind::Bias, Some(0.0), Some(-10.0), i)));
        lib.push(frame(CalKind::Flat, Some(2.0), Some(-10.0), 0));
        let s = summary(&lib, &plan(), NOW);
        assert_eq!(s.scanned_at, NOW);
        let sets: Vec<(CalKind, Option<f64>, Option<f64>, u32, i64)> =
            s.sets.iter().map(|x| (x.key.kind, x.key.exposure, x.key.temp, x.count, x.newest)).collect();
        assert_eq!(sets, [(CalKind::Dark, Some(300.0), Some(-10.0), 20, NOW), (CalKind::Bias, None, Some(-10.0), 5, NOW)]);
        let missing: Vec<(CalKind, Option<f64>, u32, u32)> =
            s.missing.iter().map(|m| (m.key.kind, m.key.exposure, m.have, m.need)).collect();
        assert_eq!(missing, [(CalKind::Bias, None, 5, 50), (CalKind::Dark, Some(120.0), 0, 20)]);

        // A Library job's rows for them.
        let rows: Vec<(FrameKind, f64, u32, Option<f64>)> =
            s.missing.iter().map(|m| m.key.frame(m.need - m.have)).map(|f| (f.kind, f.exposure, f.count, f.temp)).collect();
        assert_eq!(rows, [(FrameKind::Bias, BIAS_EXPOSURE, 45, Some(-10.0)), (FrameKind::Dark, 120.0, 20, Some(-10.0))]);

        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["missing"][0]["reason"], "none");
        assert_eq!(v["missing"][0]["key"]["kind"], "bias");
        assert_eq!(v["sets"][0]["key"]["bin"], serde_json::json!([1, 1]));
    }
}
