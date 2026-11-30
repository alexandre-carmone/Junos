//! Coordinate math for the sky map.
//!
//! All angles in degrees unless suffixed otherwise.  Pure Rust, no deps.
//! (`now_jd`, which reads the JS clock, stays in junos-web.)

use std::f64::consts::PI;

const DEG: f64 = PI / 180.0;

// ---------------------------------------------------------------------------
// Time
// ---------------------------------------------------------------------------

/// UTC calendar → Julian Date (valid for dates after 1582-10-15).
pub fn julian_date(y: i32, m: u32, d: u32, h: u32, min: u32, s: f64) -> f64 {
    let (y, m) = if m <= 2 { (y - 1, m + 12) } else { (y, m) };
    let a = (y as f64 / 100.0).floor();
    let b = 2.0 - a + (a / 4.0).floor();
    let day_frac = (h as f64 + min as f64 / 60.0 + s / 3600.0) / 24.0;
    (365.25 * (y as f64 + 4716.0)).floor()
        + (30.6001 * (m as f64 + 1.0)).floor()
        + d as f64
        + day_frac
        + b
        - 1524.5
}

/// Greenwich Mean Sidereal Time in degrees from Julian Date.
pub fn gmst_deg(jd: f64) -> f64 {
    let t = (jd - 2451545.0) / 36525.0;
    let gmst = 280.46061837
        + 360.98564736629 * (jd - 2451545.0)
        + 0.000387933 * t * t
        - t * t * t / 38710000.0;
    gmst.rem_euclid(360.0)
}

/// Local Sidereal Time in degrees.
pub fn lst_deg(gmst: f64, lon_east: f64) -> f64 {
    (gmst + lon_east).rem_euclid(360.0)
}

// ---------------------------------------------------------------------------
// Coordinate transforms
// ---------------------------------------------------------------------------

/// Equatorial (RA/Dec degrees) → Horizontal (Alt, Az degrees).
/// `lst` = local sidereal time in degrees, `lat` = observer latitude in degrees.
pub fn eq_to_altaz(ra_deg: f64, dec_deg: f64, lst: f64, lat: f64) -> (f64, f64) {
    let ha = (lst - ra_deg).to_radians();
    let dec = dec_deg.to_radians();
    let phi = lat.to_radians();

    let sin_alt = dec.sin() * phi.sin() + dec.cos() * phi.cos() * ha.cos();
    let alt = sin_alt.asin();

    let cos_az_num = (dec.sin() - alt.sin() * phi.sin()) / (alt.cos() * phi.cos());
    let mut az = cos_az_num.clamp(-1.0, 1.0).acos();
    if ha.sin() > 0.0 {
        az = 2.0 * PI - az;
    }

    (alt.to_degrees(), az.to_degrees())
}

/// Horizontal (Alt, Az degrees) → Equatorial (RA, Dec degrees).
pub fn altaz_to_eq(alt_deg: f64, az_deg: f64, lst: f64, lat: f64) -> (f64, f64) {
    let alt = alt_deg.to_radians();
    let az = az_deg.to_radians();
    let phi = lat.to_radians();

    let sin_dec = alt.sin() * phi.sin() + alt.cos() * phi.cos() * az.cos();
    let dec = sin_dec.clamp(-1.0, 1.0).asin();

    let cos_ha = (alt.sin() - dec.sin() * phi.sin()) / (dec.cos() * phi.cos());
    let mut ha = cos_ha.clamp(-1.0, 1.0).acos();
    if az.sin() > 0.0 {
        ha = 2.0 * PI - ha;
    }

    let ra = (lst - ha.to_degrees()).rem_euclid(360.0);
    (ra, dec.to_degrees())
}

// ---------------------------------------------------------------------------
// Azimuthal equidistant projection
// ---------------------------------------------------------------------------

/// Project (alt, az) onto a unit disk centred on (center_alt, center_az).
///
/// Azimuthal equidistant: radial distance on the map is proportional to the
/// true angular distance from the centre — preserves distances along radii.
///
/// Returns `None` if the point is more than `fov_radius * 1.5` degrees from
/// the centre.  Output (x, y) is normalised so that a point exactly
/// `fov_radius` degrees away maps to ±1.
pub fn project(
    alt: f64,
    az: f64,
    center_alt: f64,
    center_az: f64,
    fov_radius: f64,
) -> Option<(f64, f64)> {
    project_to(alt, az, center_alt, center_az, fov_radius, fov_radius * 1.5)
}

/// `project` with its own clip: `None` past `max_sep_deg` degrees from the
/// centre (the projection itself is defined up to the antipode). The sky
/// map uses it to place tiles whose vertices lie beyond the screen's
/// corners — on a wide screen those sit well past 1.5 × `fov_radius`.
pub fn project_to(
    alt: f64,
    az: f64,
    center_alt: f64,
    center_az: f64,
    fov_radius: f64,
    max_sep_deg: f64,
) -> Option<(f64, f64)> {
    let (a, b) = (alt * DEG, az * DEG);
    let (ca, cb) = (center_alt * DEG, center_az * DEG);

    // Angular separation
    let cos_c = a.sin() * ca.sin() + a.cos() * ca.cos() * (b - cb).cos();
    let c = cos_c.clamp(-1.0, 1.0).acos();

    if c.to_degrees() > max_sep_deg {
        return None;
    }

    // Azimuthal equidistant: r is simply proportional to c
    let r = c / (fov_radius * DEG);

    // Position angle from centre to point
    let sin_pa = a.cos() * (b - cb).sin();
    let cos_pa = a.sin() * ca.cos() - a.cos() * ca.sin() * (b - cb).cos();
    let pa = sin_pa.atan2(cos_pa);

    let x = r * pa.sin();
    let y = r * pa.cos();

    Some((x, y))
}

/// Inverse azimuthal equidistant: screen (x, y) → (alt, az) degrees.
///
/// Input is normalised so that ±1 corresponds to `fov_radius` degrees.
pub fn unproject(
    x: f64,
    y: f64,
    center_alt: f64,
    center_az: f64,
    fov_radius: f64,
) -> (f64, f64) {
    let r = (x * x + y * y).sqrt();
    let c = r * fov_radius * DEG; // angular distance in radians

    let ca = center_alt * DEG;
    let cb = center_az * DEG;

    if r < 1e-12 {
        return (center_alt, center_az);
    }

    let pa = x.atan2(y);

    let sin_alt = ca.sin() * c.cos() + ca.cos() * c.sin() * pa.cos();
    let alt = sin_alt.clamp(-1.0, 1.0).asin();

    let daz = (c.sin() * pa.sin()).atan2(ca.cos() * c.cos() - ca.sin() * c.sin() * pa.cos());
    let az = (cb + daz).to_degrees().rem_euclid(360.0);

    (alt.to_degrees(), az)
}

// ---------------------------------------------------------------------------
// Optics
// ---------------------------------------------------------------------------

/// Field of view in degrees from focal length (mm), sensor dimension (pixels),
/// and pixel size (micrometres).
pub fn fov_deg(focal_mm: f64, sensor_px: f64, pixel_um: f64) -> f64 {
    let sensor_mm = sensor_px * pixel_um / 1000.0;
    2.0 * (sensor_mm / (2.0 * focal_mm)).atan().to_degrees()
}

/// Focal length (mm) giving `fov_deg` across `sensor_px` pixels of `pixel_um` —
/// the exact inverse of [`fov_deg`]. `None` on invalid inputs.
pub fn focal_from_fov_mm(fov: f64, sensor_px: f64, pixel_um: f64) -> Option<f64> {
    if fov > 0.0 && fov < 180.0 && sensor_px > 0.0 && pixel_um > 0.0 {
        let sensor_mm = sensor_px * pixel_um / 1000.0;
        Some(sensor_mm / (2.0 * (fov / 2.0).to_radians().tan()))
    } else {
        None
    }
}

/// Sky position (RA, Dec degrees) of a point in a camera frame centred on
/// (`ra0`, `dec0`) with position angle `pa_deg`: `dx_deg` along the image's
/// right, `dy_deg` along its top, as tangent-plane offsets (gnomonic inverse,
/// so it holds near the pole). The image top points `pa_deg` east of north and,
/// unmirrored, image-right is west at PA 0 — the FOV boxes' handedness and
/// KStars' own image overlay (auxiliary/fov.cpp:259, no parity flip).
pub fn frame_point_eq(ra0: f64, dec0: f64, pa_deg: f64, dx_deg: f64, dy_deg: f64) -> (f64, f64) {
    let (sin_pa, cos_pa) = pa_deg.to_radians().sin_cos();
    let xi = (-dx_deg * cos_pa + dy_deg * sin_pa).to_radians(); // east
    let eta = (dx_deg * sin_pa + dy_deg * cos_pa).to_radians(); // north
    let (sin_d0, cos_d0) = dec0.to_radians().sin_cos();
    let dec = ((sin_d0 + eta * cos_d0) / (1.0 + xi * xi + eta * eta).sqrt()).asin();
    let ra = ra0 + xi.atan2(cos_d0 - eta * sin_d0).to_degrees();
    (ra.rem_euclid(360.0), dec.to_degrees())
}

/// Inverse of [`frame_point_eq`]: the (right, up) image-axis offsets in degrees
/// of (`ra`, `dec`) in the frame centred on (`ra0`, `dec0`) at `pa_deg`. `None`
/// for a point 90° or more from the centre (off the tangent plane).
pub fn frame_offset_of(ra0: f64, dec0: f64, pa_deg: f64, ra: f64, dec: f64) -> Option<(f64, f64)> {
    let (sin_d0, cos_d0) = dec0.to_radians().sin_cos();
    let (sin_d, cos_d) = dec.to_radians().sin_cos();
    let (sin_da, cos_da) = (ra - ra0).to_radians().sin_cos();
    let cos_c = sin_d0 * sin_d + cos_d0 * cos_d * cos_da;
    if cos_c <= 1e-6 {
        return None;
    }
    let xi = (cos_d * sin_da / cos_c).to_degrees(); // east
    let eta = ((cos_d0 * sin_d - sin_d0 * cos_d * cos_da) / cos_c).to_degrees(); // north
    // The (right, up) → (east, north) map is a reflection, hence its own inverse.
    let (sin_pa, cos_pa) = pa_deg.to_radians().sin_cos();
    Some((-xi * cos_pa + eta * sin_pa, xi * sin_pa + eta * cos_pa))
}

/// Effective focal length (mm) back-computed from a plate solve's measured pixel
/// scale. `pixscale_arcsec` is arcsec per **binned** pixel (as reported by the
/// astrometry solver), `pixel_um` is the native (unbinned) pixel size, and
/// `bin` is the binning factor the solve ran at. Mirrors KStars'
/// `calculateEffectiveFocalLength` (align.cpp:1089) / the pixscale relation at
/// align.cpp:2212: `arcsec/binned_px = 206.265 * (pixel_um * bin) / focal_mm`.
///
/// This makes the FOV reticle self-correct after the first solve regardless of
/// wrong scope focal, wrong/binned pixel size, etc. Returns `None` on invalid
/// inputs.
pub fn effective_focal_mm(pixscale_arcsec: f64, pixel_um: f64, bin: f64) -> Option<f64> {
    if pixscale_arcsec > 0.0 && pixel_um > 0.0 && bin > 0.0 {
        Some(206.264_806_247_096_36 * pixel_um * bin / pixscale_arcsec)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::astro::coords::J2000;

    #[test]
    fn julian_date_of_known_instants() {
        assert_eq!(julian_date(2000, 1, 1, 12, 0, 0.0), 2_451_545.0);
        assert_eq!(julian_date(2026, 6, 21, 0, 0, 0.0), 2_461_212.5);
    }

    #[test]
    fn vega_from_paris_on_a_summer_evening() {
        // 2026-06-21 22:00 UT from Paris: Vega stands ~62° up in the east
        // (an independent GMST computation, precession aside, gives 61.95°, 97.1°).
        let jd = julian_date(2026, 6, 21, 22, 0, 0.0);
        let vega = J2000::new(279.234_73, 38.783_69).to_jnow(jd);
        let lst = lst_deg(gmst_deg(jd), 2.35);
        let (alt, az) = eq_to_altaz(vega.ra_deg, vega.dec_deg, lst, 48.85);
        assert!((alt - 61.95).abs() < 0.5, "alt {alt}");
        assert!((az - 97.1).abs() < 0.5, "az {az}");
        // And back.
        let (ra, dec) = altaz_to_eq(alt, az, lst, 48.85);
        assert!((ra - vega.ra_deg).abs() < 1e-6 && (dec - vega.dec_deg).abs() < 1e-6);
        // J2000 → JNow → J2000 round trip.
        let back = vega.to_j2000(jd);
        assert!((back.ra_deg - 279.234_73).abs() < 1e-6 && (back.dec_deg - 38.783_69).abs() < 1e-6);
    }
}
