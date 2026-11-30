//! The astronomy math junos-web's sky and planning tabs and the scheduler
//! share: epochs and precession, alt/az, a low-precision ephemeris, the
//! horizon mask and the sun's twilight crossings.

#[allow(clippy::module_inception)]
pub mod astro;
pub mod coords;
pub mod ephemeris;
pub mod horizon;
pub mod twilight;
