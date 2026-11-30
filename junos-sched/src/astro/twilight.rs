//! The sun from a site: its altitude, the times it crosses a given altitude
//! (dusk and dawn at −18°, the sky-flat window), and the anti-sun point where
//! sky flats are taken. Sites are (`lat`, `lon` east) in degrees, times JD (UT).

use super::astro::{altaz_to_eq, eq_to_altaz, gmst_deg, lst_deg};
use super::coords::JNow;
use super::ephemeris::sun;

/// The sun's (alt, az) in degrees at `jd`.
pub fn sun_altaz(jd: f64, lat: f64, lon: f64) -> (f64, f64) {
    let s = sun(jd).jnow;
    let lst = lst_deg(gmst_deg(jd), lon);
    eq_to_altaz(s.ra_deg, s.dec_deg, lst, lat)
}

/// The sun's altitude in degrees at `jd`.
pub fn sun_alt(jd: f64, lat: f64, lon: f64) -> f64 {
    sun_altaz(jd, lat, lon).0
}

/// Which way the sun crosses the altitude.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crossing {
    /// Going down: dusk.
    Setting,
    /// Going up: dawn.
    Rising,
}

/// The first time in [`from`, `to`] the sun crosses `alt` going the `dir`
/// way, or `None` when it doesn't (a summer night that never gets dark
/// enough). A 10-minute scan, then bisection to well under a second.
pub fn sun_crossing(from: f64, to: f64, lat: f64, lon: f64, alt: f64, dir: Crossing) -> Option<f64> {
    const STEP: f64 = 10.0 / 1440.0;
    let above = |jd: f64| sun_alt(jd, lat, lon) > alt;
    let mut a = from;
    let mut a_above = above(a);
    while a < to {
        let b = (a + STEP).min(to);
        let b_above = above(b);
        let hit = match dir {
            Crossing::Setting => a_above && !b_above,
            Crossing::Rising => !a_above && b_above,
        };
        if hit {
            let (mut lo, mut hi) = (a, b);
            for _ in 0..20 {
                let mid = 0.5 * (lo + hi);
                if above(mid) == a_above { lo = mid } else { hi = mid }
            }
            return Some(0.5 * (lo + hi));
        }
        a = b;
        a_above = b_above;
    }
    None
}

/// The azimuth opposite the sun's, degrees in [0, 360).
pub fn anti_sun_az(jd: f64, lat: f64, lon: f64) -> f64 {
    (sun_altaz(jd, lat, lon).1 + 180.0).rem_euclid(360.0)
}

/// The point at altitude `alt` opposite the sun in azimuth, as RA/Dec of
/// date at `jd`.
pub fn anti_sun_point(jd: f64, lat: f64, lon: f64, alt: f64) -> JNow {
    let lst = lst_deg(gmst_deg(jd), lon);
    let (ra, dec) = altaz_to_eq(alt, anti_sun_az(jd, lat, lon), lst, lat);
    JNow::new(ra, dec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::astro::astro::julian_date;

    const PARIS: (f64, f64) = (48.85, 2.35);

    #[test]
    fn sun_at_paris_solstice_noon() {
        // Solar noon at Paris is ~11:52 UT on 2026-06-21; the sun stands at
        // 90 − 48.85 + 23.44 ≈ 64.6°, a few hundredths lower 8 min later.
        let jd = julian_date(2026, 6, 21, 12, 0, 0.0);
        let (alt, az) = sun_altaz(jd, PARIS.0, PARIS.1);
        assert!((alt - 64.55).abs() < 0.3, "alt {alt}");
        assert!((az - 182.5).abs() < 2.0, "az {az}"); // just past the meridian
    }

    #[test]
    fn dusk_at_paris_equinox() {
        // 2026-03-20: sunset ~17:58 UT, astronomical dusk ~19:40 UT.
        let from = julian_date(2026, 3, 20, 12, 0, 0.0);
        let to = from + 1.0;
        let dusk = sun_crossing(from, to, PARIS.0, PARIS.1, -18.0, Crossing::Setting).unwrap();
        let start = julian_date(2026, 3, 20, 19, 15, 0.0);
        let end = julian_date(2026, 3, 20, 20, 5, 0.0);
        assert!(dusk > start && dusk < end, "dusk {dusk}");
        assert!((sun_alt(dusk, PARIS.0, PARIS.1) + 18.0).abs() < 0.01);
        // Bracketed: above a minute before, below a minute after.
        let min = 1.0 / 1440.0;
        assert!(sun_alt(dusk - min, PARIS.0, PARIS.1) > -18.0);
        assert!(sun_alt(dusk + min, PARIS.0, PARIS.1) < -18.0);
        // And dawn comes after it, rising through the same altitude.
        let dawn = sun_crossing(dusk, to, PARIS.0, PARIS.1, -18.0, Crossing::Rising).unwrap();
        assert!(dawn > dusk + 0.3 && dawn < to, "dawn {dawn}");
    }

    #[test]
    fn no_astronomical_night_at_paris_solstice() {
        // The sun bottoms out at −(90 − 48.85 − 23.44) ≈ −17.7°.
        let from = julian_date(2026, 6, 21, 12, 0, 0.0);
        assert_eq!(sun_crossing(from, from + 1.0, PARIS.0, PARIS.1, -18.0, Crossing::Setting), None);
        assert!(sun_crossing(from, from + 1.0, PARIS.0, PARIS.1, -12.0, Crossing::Setting).is_some());
    }

    #[test]
    fn anti_sun_is_opposite_the_sun() {
        let jd = julian_date(2026, 3, 20, 18, 30, 0.0);
        let sun_az = sun_altaz(jd, PARIS.0, PARIS.1).1;
        let az = anti_sun_az(jd, PARIS.0, PARIS.1);
        assert!(((az - sun_az).rem_euclid(360.0) - 180.0).abs() < 1e-9);
        // The RA/Dec point maps back to (75°, anti-sun az).
        let p = anti_sun_point(jd, PARIS.0, PARIS.1, 75.0);
        let lst = lst_deg(gmst_deg(jd), PARIS.1);
        let (alt2, az2) = eq_to_altaz(p.ra_deg, p.dec_deg, lst, PARIS.0);
        assert!((alt2 - 75.0).abs() < 1e-6, "alt {alt2}");
        assert!((az2 - az).abs() < 1e-6, "az {az2} vs {az}");
    }
}
