//! Horizon mask, browser side. The mask itself (`HorizonRegion`,
//! `HorizonMask`, the visibility test and the `artificial_horizon_*`
//! commands) moved to `junos_sched::astro::horizon` and is re-exported here;
//! what stays is the localStorage copy `HorizonCtx` in `main.rs` keeps so the
//! sky and the planning tabs have the last known mask before KStars attaches,
//! the region being drawn on the sky, and the two-tap Goto confirm.

use leptos::prelude::*;

pub use junos_sched::astro::horizon::*;

/// The region being drawn on the sky: its points, the handle being dragged
/// and an undo history. Lives in a signal of the Sky tab; the render layer
/// draws it in place of the stored region of the same name.
#[derive(Clone, Debug, PartialEq)]
pub struct HorizonDraft {
    pub name:    String,
    pub points:  Vec<(f64, f64)>,
    pub drag:    Option<usize>,
    pub history: Vec<Vec<(f64, f64)>>,
}

impl HorizonDraft {
    pub fn new(name: String) -> Self {
        Self { name, points: Vec::new(), drag: None, history: Vec::new() }
    }

    pub fn from_region(r: &HorizonRegion) -> Self {
        Self { name: r.name.clone(), points: r.points.clone(), drag: None, history: Vec::new() }
    }

    fn snapshot(&mut self) {
        if self.history.len() >= 50 {
            self.history.remove(0);
        }
        self.history.push(self.points.clone());
    }

    /// Where a point at `az` goes: after the last point not past it, so a
    /// line drawn left to right stays sorted and one drawn the other way
    /// isn't scrambled.
    fn slot(&self, az: f64) -> usize {
        self.points.iter().rposition(|(a, _)| *a <= az).map_or(0, |i| i + 1)
    }

    /// Add a point and return its index.
    pub fn add(&mut self, az: f64, alt: f64) -> usize {
        self.snapshot();
        let i = self.slot(az);
        self.points.insert(i, (az.rem_euclid(360.0), alt.clamp(0.0, 89.0)));
        i
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.points.len() {
            self.snapshot();
            self.points.remove(i);
            self.drag = None;
        }
    }

    pub fn begin_move(&mut self, i: usize) {
        if i < self.points.len() {
            self.snapshot();
            self.drag = Some(i);
        }
    }

    /// Move the dragged point, keeping it in azimuth order.
    pub fn move_to(&mut self, az: f64, alt: f64) {
        let Some(i) = self.drag.filter(|i| *i < self.points.len()) else { return };
        self.points.remove(i);
        let az = az.rem_euclid(360.0);
        let j = self.slot(az);
        self.points.insert(j, (az, alt.clamp(0.0, 89.0)));
        self.drag = Some(j);
    }

    /// A press that moved nothing leaves no undo step behind.
    pub fn end_move(&mut self) {
        if self.drag.take().is_some() && self.history.last() == Some(&self.points) {
            self.history.pop();
        }
    }

    pub fn undo(&mut self) {
        if let Some(p) = self.history.pop() {
            self.points = p;
            self.drag = None;
        }
    }

    pub fn clear(&mut self) {
        if !self.points.is_empty() {
            self.snapshot();
            self.points.clear();
            self.drag = None;
        }
    }

    /// What Save sends: the draft as an enabled horizon region.
    pub fn region(&self) -> HorizonRegion {
        HorizonRegion { name: self.name.trim().to_string(), enabled: true, ceiling: false, points: self.points.clone() }
    }

    pub fn can_save(&self) -> bool {
        self.points.len() >= 2 && !self.name.trim().is_empty()
    }
}

const STORAGE_KEY: &str = "junos_horizon";

/// The last mask KStars reported, from localStorage.
pub fn load_cached() -> HorizonMask {
    crate::components::sky::local_storage()
        .and_then(|s| s.get_item(STORAGE_KEY).ok().flatten())
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default()
}

pub fn save_cached(mask: &HorizonMask) {
    if let (Some(s), Ok(v)) = (crate::components::sky::local_storage(), serde_json::to_string(mask)) {
        let _ = s.set_item(STORAGE_KEY, &v);
    }
}

/// Whether the mask hides a JNow position right now, from `site`.
pub fn blocks_now(mask: &HorizonMask, ra_jnow_deg: f64, dec_jnow_deg: f64, site: &crate::compat::SiteSnapshot) -> bool {
    let lst = crate::astro::lst_deg(crate::astro::gmst_deg(crate::astro::now_jd()), site.longitude);
    let (alt, az) = crate::astro::eq_to_altaz(ra_jnow_deg, dec_jnow_deg, lst, site.latitude);
    mask.blocks(az, alt)
}

/// The two-tap Goto confirm: the first tap on a masked target arms `sig`
/// (the button then reads "Goto anyway?"), a second one within 5 s sends.
pub fn arm_confirm(sig: RwSignal<bool>) {
    sig.set(true);
    gloo_timers::callback::Timeout::new(5_000, move || {
        if let Some(true) = sig.try_get_untracked() {
            sig.set(false);
        }
    })
    .forget();
}
