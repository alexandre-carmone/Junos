//! Horizon mask — the part of the sky the setup can really see.
//!
//! Mirrors KStars' Artificial Horizon (`skycomponents/artificialhorizoncomponent.h`):
//! named regions of `(az, alt)` points. KStars is the store — read with
//! `artificial_horizon_get`, written with `artificial_horizon_import`
//! (its text format, below) and `artificial_horizon_toggle`
//! (`ekoslive/message.cpp:5910`). junos-web's `horizon.rs` keeps the browser
//! side: the localStorage copy, the drawing draft and the Goto confirm.
//!
//! Visibility copies `SchedulerJob::satisfiesAltitudeConstraint`: a point is
//! visible when it sits above the highest enabled non-ceiling line at its
//! azimuth. Ceilings are kept (and drawn) but never block — KStars' mixed
//! ceiling rule is not worth mirroring for a mask drawn by hand.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One named region: the line of `(az°, alt°)` points under (or, for a
/// ceiling, above) which the view is blocked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HorizonRegion {
    pub name:    String,
    pub enabled: bool,
    pub ceiling: bool,
    pub points:  Vec<(f64, f64)>,
}

impl HorizonRegion {
    /// KStars' import text: a `Horizon <name>` / `Ceiling <name>` line then
    /// one `az alt` line per point (`dms::fromString` reads decimal degrees).
    pub fn to_import_text(&self) -> String {
        let mut s = format!("{} {}\n", if self.ceiling { "Ceiling" } else { "Horizon" }, self.name.trim());
        for (az, alt) in &self.points {
            s.push_str(&format!("{az:.2} {alt:.2}\n"));
        }
        s
    }

    /// The line's altitude at `az`, or `None` when no segment covers it.
    /// As KStars (`ArtificialHorizonEntity::altitudeConstraint`), a segment
    /// spans the short arc between its two azimuths, whichever way the
    /// points run, and the highest segment wins; the interpolation is linear
    /// where KStars follows a great circle.
    pub fn altitude_at(&self, az: f64) -> Option<f64> {
        let mut best: Option<f64> = None;
        for w in self.points.windows(2) {
            let (a1, h1) = w[0];
            let (a2, h2) = w[1];
            let total = delta_angle(a1, a2).abs();
            let d1 = delta_angle(a1, az).abs();
            let d2 = delta_angle(a2, az).abs();
            if d1 <= total && d2 <= total {
                let t = if total > 0.0 { d1 / total } else { 0.0 };
                let h = h1 + (h2 - h1) * t;
                best = Some(best.map_or(h, |b: f64| b.max(h)));
            }
        }
        best
    }

    /// The line resampled every `step` degrees of azimuth along each
    /// segment's short arc, the points themselves included.
    pub fn sampled(&self, step: f64) -> Vec<(f64, f64)> {
        sample_line(&self.points, step)
    }

    /// Enabled regions with fewer than two points never block anything.
    pub fn counts(&self) -> bool {
        self.enabled && !self.ceiling && self.points.len() >= 2
    }
}

/// Every region KStars knows, in its order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HorizonMask {
    pub regions: Vec<HorizonRegion>,
}

impl HorizonMask {
    /// The `artificial_horizon_get` reply: an array of
    /// `{name, enabled, ceiling, points: [{az, alt}]}`.
    pub fn from_reply(payload: &Value) -> Option<Self> {
        let arr = payload.as_array()?;
        let regions = arr
            .iter()
            .filter_map(|r| {
                let name = r["name"].as_str()?.to_string();
                let points = r["points"]
                    .as_array()
                    .map(|pts| {
                        pts.iter()
                            .filter_map(|p| Some((p["az"].as_f64()?, p["alt"].as_f64()?)))
                            .collect()
                    })
                    .unwrap_or_default();
                Some(HorizonRegion {
                    name,
                    enabled: r["enabled"].as_bool().unwrap_or(true),
                    ceiling: r["ceiling"].as_bool().unwrap_or(false),
                    points,
                })
            })
            .collect();
        Some(Self { regions })
    }

    /// At least one region blocks something.
    pub fn is_active(&self) -> bool {
        self.regions.iter().any(HorizonRegion::counts)
    }

    /// The highest blocking altitude at `az`; −90 when nothing covers it.
    pub fn altitude_at(&self, az: f64) -> f64 {
        self.regions
            .iter()
            .filter(|r| r.counts())
            .filter_map(|r| r.altitude_at(az))
            .fold(-90.0, f64::max)
    }

    pub fn is_visible(&self, az: f64, alt: f64) -> bool {
        alt >= self.altitude_at(az)
    }

    /// The Goto warning: a mask exists and the point sits behind it.
    pub fn blocks(&self, az: f64, alt: f64) -> bool {
        self.is_active() && !self.is_visible(az, alt)
    }

    /// Replace (or add) a region by name — the optimistic local update after
    /// an `artificial_horizon_import`.
    pub fn upsert(&mut self, region: HorizonRegion) {
        match self.regions.iter_mut().find(|r| r.name == region.name) {
            Some(r) => *r = region,
            None => self.regions.push(region),
        }
    }

    pub fn set_enabled(&mut self, name: &str, enabled: bool) {
        if let Some(r) = self.regions.iter_mut().find(|r| r.name == name) {
            r.enabled = enabled;
        }
    }

    /// `Junos`, `Junos 2`, … — a name no region holds yet.
    pub fn fresh_name(&self) -> String {
        let taken = |n: &str| self.regions.iter().any(|r| r.name == n);
        if !taken("Junos") {
            return "Junos".to_string();
        }
        (2..).map(|i| format!("Junos {i}")).find(|n| !taken(n)).unwrap()
    }
}

/// Signed short-way angle from `a` to `b`, degrees, in (−180, 180].
pub fn delta_angle(a: f64, b: f64) -> f64 {
    let d = (b - a).rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

/// `points` resampled every `step` degrees of azimuth along each segment's
/// short arc, the points themselves included; empty below two points.
pub fn sample_line(points: &[(f64, f64)], step: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    if points.len() < 2 {
        return out;
    }
    out.push(points[0]);
    for w in points.windows(2) {
        let (a1, h1) = w[0];
        let (a2, h2) = w[1];
        let d = delta_angle(a1, a2);
        let n = (d.abs() / step).ceil().max(1.0) as usize;
        for i in 1..=n {
            let t = i as f64 / n as f64;
            out.push(((a1 + d * t).rem_euclid(360.0), h1 + (h2 - h1) * t));
        }
    }
    out
}

/// The wire commands, built here so the sky, the layers panel and the
/// bootstrap all spell them the same way.
pub fn cmd_get() -> String {
    r#"{"type":"artificial_horizon_get","payload":{}}"#.to_string()
}

pub fn cmd_import(region: &HorizonRegion) -> String {
    serde_json::json!({
        "type": "artificial_horizon_import",
        "payload": { "data": region.to_import_text() },
    })
    .to_string()
}

pub fn cmd_toggle(name: &str, enabled: bool) -> String {
    serde_json::json!({
        "type": "artificial_horizon_toggle",
        "payload": { "region": name, "enabled": enabled },
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_from_reply_blocks_behind_the_line() {
        // A wall from az 350° across north to 10°, and a disabled tree.
        let reply = serde_json::json!([
            {"name": "Wall", "enabled": true, "ceiling": false,
             "points": [{"az": 350.0, "alt": 20.0}, {"az": 10.0, "alt": 40.0}]},
            {"name": "Tree", "enabled": false, "ceiling": false,
             "points": [{"az": 90.0, "alt": 60.0}, {"az": 100.0, "alt": 60.0}]},
        ]);
        let mask = HorizonMask::from_reply(&reply).unwrap();
        assert_eq!(mask.regions.len(), 2);
        assert!((mask.altitude_at(0.0) - 30.0).abs() < 1e-9);
        assert!(mask.blocks(0.0, 25.0));
        assert!(!mask.blocks(0.0, 35.0));
        assert!(!mask.blocks(95.0, 30.0)); // the tree is off
        assert_eq!(mask.altitude_at(180.0), -90.0);
        assert!((delta_angle(350.0, 10.0) - 20.0).abs() < 1e-9);
    }
}
