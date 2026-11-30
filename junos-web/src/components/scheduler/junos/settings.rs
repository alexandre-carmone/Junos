//! Junos mode: the plan's settings — the night (dark enough for lights, the
//! dawn that ends it, park at the end), the abort limits, the dark filler
//! and the calibration library's rules. Saved with the whole plan.

use leptos::prelude::*;

use junos_sched::model::{Filler, Settings};

use crate::components::form::{CARD, CARD_TITLE, FOOTER};
use crate::i18n::{t, Lang};

use super::rows::{flag_row, num_row, opt_num_row, text_row};
use super::{Ctl, Pending};

#[component]
pub fn PlanSettingsSheet(ctl: Ctl, on_close: Callback<()>, lang: RwSignal<Lang>) -> impl IntoView {
    let tr = move || t(lang.get());
    let draft = RwSignal::new(ctl.plan_untracked().settings);
    let pending = Pending::new(ctl, on_close);
    let on_save = move |_| {
        let mut plan = ctl.plan_untracked();
        plan.settings = draft.get_untracked();
        // Trimmed here, not while typing: a space typed last would vanish.
        plan.settings.library.dir = plan.settings.library.dir.trim().to_string();
        pending.track(ctl.save(&plan));
    };

    view! {
        <div class="flex-1 min-h-0 overflow-y-auto [overscroll-behavior:contain] p-3">
            <div class="grid gap-3 md:grid-cols-2 md:items-start">
                <div class="min-w-0 flex flex-col gap-3">
                    <div class=CARD>
                        <span class=CARD_TITLE>{move || tr().jsched_set_night}</span>
                        {num_row(draft, move || tr().jsched_set_light_sun, "\u{00b0}",
                                 |s: &Settings| s.light_sun_alt, |s, v| s.light_sun_alt = v.clamp(-90.0, 0.0))}
                        {num_row(draft, move || tr().jsched_set_dawn_sun, "\u{00b0}",
                                 |s: &Settings| s.dawn_sun_alt, |s, v| s.dawn_sun_alt = v.clamp(-90.0, 10.0))}
                        {flag_row(draft, move || tr().jsched_set_park_at_end, |s: &Settings| s.park_at_end,
                                  |s, v| s.park_at_end = v)}
                    </div>
                    <div class=CARD>
                        <span class=CARD_TITLE>{move || tr().jsched_set_aborts}</span>
                        {num_row(draft, move || tr().jsched_set_max_aborts, "",
                                 |s: &Settings| f64::from(s.max_aborts_per_job), |s, v| s.max_aborts_per_job = v.max(1.0) as u32)}
                        {num_row(draft, move || tr().jsched_set_max_consecutive, "",
                                 |s: &Settings| f64::from(s.max_consecutive_aborts), |s, v| s.max_consecutive_aborts = v.max(1.0) as u32)}
                    </div>
                </div>
                <div class="min-w-0 flex flex-col gap-3">
                    <div class=CARD>
                        <span class=CARD_TITLE>{move || tr().jsched_set_library}</span>
                        {opt_num_row(draft, move || tr().jsched_set_filler, "min", f64::from(Filler::default().min_gap_min),
                                     |s: &Settings| s.filler.as_ref().map(|f| f64::from(f.min_gap_min)),
                                     |s, v| s.filler = v.map(|m| Filler { min_gap_min: m.max(0.0) as u32 }))}
                        <span class="text-xs text-text-faint">{move || tr().jsched_set_filler_hint}</span>
                        {text_row(draft, move || tr().jsched_set_library_dir, "",
                                  |s: &Settings| s.library.dir.clone(), |s, v| s.library.dir = v)}
                        {num_row(draft, move || tr().jsched_set_darks, "",
                                 |s: &Settings| f64::from(s.library.darks), |s, v| s.library.darks = v.max(0.0) as u32)}
                        {num_row(draft, move || tr().jsched_set_bias, "",
                                 |s: &Settings| f64::from(s.library.bias), |s, v| s.library.bias = v.max(0.0) as u32)}
                        {num_row(draft, move || tr().jsched_set_max_age, "d",
                                 |s: &Settings| f64::from(s.library.max_age_days), |s, v| s.library.max_age_days = v.max(0.0) as u32)}
                        // `calib`: no set of a kind at 0, no age limit at 0.
                        <span class="text-xs text-text-faint">{move || tr().jsched_set_zero_hint}</span>
                        {num_row(draft, move || tr().jsched_set_temp_tol, "\u{00b0}C",
                                 |s: &Settings| s.library.temp_tol, |s, v| s.library.temp_tol = v.max(0.0))}
                    </div>
                </div>
            </div>
        </div>
        <div class=FOOTER>
            <div class="flex-1 min-w-0 text-sm leading-snug text-state-err">{move || pending.error(tr())}</div>
            <button type="button" class="btn btn-primary h-11 px-5 shrink-0 font-semibold" on:click=on_save>
                {move || tr().profiles_save}
            </button>
        </div>
    }
}
