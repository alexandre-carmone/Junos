//! Low-precision ephemeris for Sun, Moon, and the major planets — moved to
//! `junos_sched::astro::ephemeris`, re-exported so `crate::ephemeris::…` keeps
//! working. Only the planets' translated names live here.

pub use junos_sched::astro::ephemeris::*;

/// A planet's display name in the UI language.
pub trait PlanetName {
    fn name_i18n(self, lang: crate::i18n::Lang) -> &'static str;
}

impl PlanetName for Planet {
    fn name_i18n(self, lang: crate::i18n::Lang) -> &'static str {
        let s = crate::i18n::t(lang);
        match self {
            Planet::Mercury => s.body_mercury,
            Planet::Venus   => s.body_venus,
            Planet::Mars    => s.body_mars,
            Planet::Jupiter => s.body_jupiter,
            Planet::Saturn  => s.body_saturn,
            Planet::Uranus  => s.body_uranus,
            Planet::Neptune => s.body_neptune,
        }
    }
}
