//! Junos mode: the calibration library — the dark and bias sets the library
//! folder holds, the ones the plan's light frames still lack, a Rescan, and
//! a Library job built from what is missing.
//!
//! Inbound: the `junos_sched_library` sticky `{scanned_at, dir, sets[{key,
//! count, newest}], missing[{key, have, need, reason}]}` (`calib::summary`,
//! the key a `calib::CalKey`, times in unix ms).
//! Outbound: `junos_sched_library {req, action:"rescan"}`, answered by a
//! `junos_sched_reply` once the scan is over; the Library job goes with the
//! plan (`junos_sched_plan_save`), one per rig, its rows the missing sets,
//! saved into the library folder.

use leptos::prelude::*;
use serde_json::{json, Value};

use junos_sched::calib::{CalKey, CalKind};
use junos_sched::model::{is_safe_slug, Job, JobKind, Plan, Step, StepKind};

use crate::components::form::{CARD, CARD_TITLE, FOOTER};
use crate::i18n::{t, Lang, Translations};

use super::labels::hms;
use super::rows::fmt_num;
use super::{Ctl, Pending};

/// "Dark 300 s · G 120 · O 30 · −10 °C · 2×2", the camera apart.
pub(super) fn key_label(k: &CalKey) -> String {
    let mut parts = vec![match (k.kind, k.exposure) {
        (CalKind::Dark, Some(e)) => format!("Dark {} s", fmt_num(e)),
        (CalKind::Dark, None) => "Dark".into(),
        (CalKind::Bias, _) => "Bias".into(),
        (CalKind::Flat, _) => "Flat".into(),
    }];
    parts.extend(k.gain.map(|g| format!("G {}", fmt_num(g))));
    parts.extend(k.offset.map(|o| format!("O {}", fmt_num(o))));
    parts.extend(k.temp.map(|c| format!("{} \u{00b0}C", fmt_num(c).replace('-', "\u{2212}"))));
    if k.bin != (1, 1) {
        parts.push(format!("{}\u{00d7}{}", k.bin.0, k.bin.1));
    }
    parts.join(" \u{00b7} ")
}

pub(super) fn key_of(v: &Value) -> Option<CalKey> {
    serde_json::from_value(v["key"].clone()).ok()
}

/// "today", "3 d".
fn age(tr: &'static Translations, now: f64, ms: f64) -> String {
    let days = ((now - ms) / 86_400_000.0).floor();
    if days < 1.0 { tr.jsched_lib_today.to_string() } else { format!("{days} {}", tr.jsched_lib_days) }
}

/// The plan with a Library job per rig whose camera lacks sets: an existing
/// Library job of that rig gets the new rows, else one is added at the end
/// (`library`, `library-2`, …). `None` when nothing is missing.
fn with_library_jobs(mut plan: Plan, library: &Value, name: &str) -> Option<Plan> {
    let missing: Vec<(CalKey, u32)> = library["missing"].as_array().into_iter().flatten()
        .filter_map(|m| {
            let need = m["need"].as_u64()?.saturating_sub(m["have"].as_u64().unwrap_or(0)) as u32;
            Some((key_of(m)?, need)).filter(|(_, n)| *n > 0)
        })
        .collect();
    let dir = library["dir"].as_str().unwrap_or_default().to_string();
    let mut added = false;
    for rig in plan.rigs.clone() {
        let frames: Vec<_> = missing.iter().filter(|(k, _)| k.camera == rig.camera).map(|(k, n)| k.frame(*n)).collect();
        if frames.is_empty() {
            continue;
        }
        added = true;
        if let Some(job) = plan.jobs.iter_mut().find(|j| j.kind == JobKind::Library && j.rig == rig.profile) {
            job.frames = frames;
            job.fits_dir = dir.clone();
            continue;
        }
        let id = (1..).map(|n| if n == 1 { "library".to_string() } else { format!("library-{n}") })
            .find(|id| is_safe_slug(id) && plan.jobs.iter().all(|j| &j.id != id))
            .unwrap_or_default();
        plan.jobs.push(Job {
            id,
            name: name.to_string(),
            rig: rig.profile.clone(),
            kind: JobKind::Library,
            steps: vec![Step::new(StepKind::Capture)],
            frames,
            fits_dir: dir.clone(),
            ..Job::default()
        });
    }
    added.then_some(plan)
}

/// A card beside the log: how many sets are missing, Details opens the sheet.
#[component]
pub fn LibraryCard(library: RwSignal<Value>, on_open: Callback<()>, lang: RwSignal<Lang>) -> impl IntoView {
    let tr = move || t(lang.get());
    let line = move || library.with(|l| {
        let tr = tr();
        if l.is_null() {
            return tr.jsched_lib_not_scanned.to_string();
        }
        let sets = l["sets"].as_array().map_or(0, Vec::len);
        let missing = l["missing"].as_array().map_or(0, Vec::len);
        let missing = if missing == 0 { tr.jsched_lib_complete.to_string() } else { format!("{missing} {}", tr.jsched_lib_missing_n) };
        format!("{sets} {} \u{00b7} {missing}", tr.jsched_lib_sets_n)
    });
    let short = move || library.with(|l| l["missing"].as_array().is_some_and(|m| !m.is_empty()));

    view! {
        <div class=format!("{CARD} shrink-0")>
            <div class="flex items-center gap-2">
                <div class="flex-1 min-w-0 flex flex-col">
                    <span class=CARD_TITLE>{move || tr().jsched_set_library}</span>
                    <span class=move || if short() { "text-sm text-state-warn" } else { "text-sm text-text-muted" }>{line}</span>
                </div>
                <button class="btn btn-ghost btn--sm shrink-0" on:click=move |_| on_open.run(())>
                    {move || tr().jsched_lib_details}
                </button>
            </div>
        </div>
    }
}

#[component]
pub fn LibrarySheet(library: RwSignal<Value>, ctl: Ctl, on_close: Callback<()>, lang: RwSignal<Lang>) -> impl IntoView {
    let tr = move || t(lang.get());
    let now = js_sys::Date::now();

    // Rescan: busy until its reply.
    let scan = Pending::new(ctl, Callback::new(|()| {}));
    let scanning = move || scan.req.with(Option::is_some) && scan.error(tr()).is_none();
    let on_rescan = move |_| scan.track(Some(ctl.request("junos_sched_library", json!({ "action": "rescan" }))));

    let add = Pending::new(ctl, on_close);
    let has_job = move || ctl.plan().jobs.iter().any(|j| j.kind == JobKind::Library);
    let can_add = move || library.with(|l| l["missing"].as_array().is_some_and(|m| !m.is_empty()))
        && !ctl.plan().rigs.is_empty();
    let on_add = move |_| {
        let plan = library.with_untracked(|l| with_library_jobs(ctl.plan_untracked(), l, tr().jsched_set_library));
        if let Some(plan) = plan {
            add.track(ctl.save(&plan));
        }
    };

    let header = move || library.with(|l| {
        let dir = l["dir"].as_str().unwrap_or_default().to_string();
        let at = l["scanned_at"].as_f64().filter(|t| *t > 0.0).map(hms);
        (dir, at)
    });
    let missing = move || library.with(|l| l["missing"].as_array().cloned().unwrap_or_default());
    let sets = move || library.with(|l| l["sets"].as_array().cloned().unwrap_or_default());

    view! {
        <div class="flex-1 min-h-0 overflow-y-auto [overscroll-behavior:contain] p-3 flex flex-col gap-3">
            <div class="flex items-center gap-2 text-xs text-text-muted">
                <span class="flex-1 min-w-0 break-all font-mono">{move || header().0}</span>
                <span class="shrink-0 font-mono">{move || header().1}</span>
                <button class="btn btn-ghost btn--sm shrink-0" disabled=scanning on:click=on_rescan>
                    {move || if scanning() { tr().jsched_lib_scanning } else { tr().jsched_lib_rescan }}
                </button>
            </div>
            <div class=CARD>
                <span class=CARD_TITLE>{move || tr().jsched_lib_missing}</span>
                {move || {
                    let tr = tr();
                    let list = missing();
                    if list.is_empty() {
                        return view! { <span class="text-sm text-text-faint">{tr.jsched_lib_nothing_missing}</span> }.into_any();
                    }
                    list.into_iter().filter_map(|m| {
                        let key = key_of(&m)?;
                        let (have, need) = (m["have"].as_u64().unwrap_or(0), m["need"].as_u64().unwrap_or(0));
                        let old = m["reason"].as_str() == Some("old");
                        Some(view! {
                            <div class="flex items-center gap-2 min-h-9">
                                <div class="flex-1 min-w-0 flex flex-col">
                                    <span class="text-sm text-text">{key_label(&key)}</span>
                                    <span class="text-xs text-text-faint truncate">{key.camera.clone()}</span>
                                </div>
                                <Show when=move || old>
                                    <span class="badge badge--warn shrink-0">{tr.jsched_lib_old}</span>
                                </Show>
                                <span class="shrink-0 font-mono text-sm text-state-warn">{format!("{have}/{need}")}</span>
                            </div>
                        })
                    }).collect::<Vec<_>>().into_any()
                }}
            </div>
            <div class=CARD>
                <span class=CARD_TITLE>{move || tr().jsched_lib_sets}</span>
                {move || {
                    let tr = tr();
                    let list = sets();
                    if list.is_empty() {
                        return view! { <span class="text-sm text-text-faint">{tr.jsched_lib_empty}</span> }.into_any();
                    }
                    list.into_iter().filter_map(|s| {
                        let key = key_of(&s)?;
                        let count = s["count"].as_u64().unwrap_or(0);
                        let newest = s["newest"].as_f64().map(|ms| age(tr, now, ms)).unwrap_or_default();
                        Some(view! {
                            <div class="flex items-center gap-2 min-h-9">
                                <div class="flex-1 min-w-0 flex flex-col">
                                    <span class="text-sm text-text">{key_label(&key)}</span>
                                    <span class="text-xs text-text-faint truncate">{key.camera.clone()}</span>
                                </div>
                                <span class="shrink-0 text-xs text-text-muted">{newest}</span>
                                <span class="shrink-0 w-12 text-right font-mono text-sm text-text-blue">{count}</span>
                            </div>
                        })
                    }).collect::<Vec<_>>().into_any()
                }}
            </div>
            <span class="text-xs text-text-faint">{move || tr().jsched_lib_hint}</span>
        </div>
        <div class=FOOTER>
            <div class="flex-1 min-w-0 text-sm leading-snug text-state-err">
                {move || scan.error(tr()).or_else(|| add.error(tr()))}
            </div>
            <button type="button" class="btn btn-primary h-11 px-5 shrink-0 font-semibold"
                    disabled=move || !can_add() on:click=on_add>
                {move || if has_job() { tr().jsched_lib_update_job } else { tr().jsched_lib_add_job }}
            </button>
        </div>
    }
}
