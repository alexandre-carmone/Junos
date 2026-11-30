//! Coordinate math for the sky map — moved to `junos_sched::astro::astro`,
//! re-exported so `crate::astro::…` keeps working. Only `now_jd`, which reads
//! the JS clock, lives here.

pub use junos_sched::astro::astro::*;

/// Julian Date for the current instant (UTC), read from the JS clock.
pub fn now_jd() -> f64 {
    let now = js_sys::Date::new_0();
    julian_date(
        now.get_utc_full_year() as i32,
        now.get_utc_month() + 1,
        now.get_utc_date(),
        now.get_utc_hours(),
        now.get_utc_minutes(),
        now.get_utc_seconds() as f64 + now.get_utc_milliseconds() as f64 / 1000.0,
    )
}
