//! junos' internal scheduler.
//!
//! Pure code shared by `junos-server`, which runs the engine, and `junos-web`,
//! which edits the plan and shows the run: no I/O, no async, no wall clock —
//! time comes in as an argument, as in junos-guider's engine.

pub mod astro;
pub mod calib;
pub mod engine;
pub mod esq;
pub mod model;
