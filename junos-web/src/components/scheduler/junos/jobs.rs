//! Junos mode: the job cards — the plan's jobs in priority order, each with
//! its run status from `junos_sched_state.jobs` (matched by id).

use leptos::prelude::*;
use serde_json::Value;
use wasm_bindgen::JsCast;

use junos_sched::model::{Job, JobKind, Plan, Step, StepKind};

use crate::compat::SiteSnapshot;
use crate::components::form::{CARD, CARD_TITLE, CHECK};
use crate::components::sky::{fmt_dec, fmt_ra};
use crate::dom::event_target_checked;
use crate::i18n::{t, Lang, Translations};

use super::super::altitude::{altitude_chart, Night, Track};
use super::labels::{countdown, detail_text, frame_kind_label, hms, job_status_label, kind_label, last_error_text, reason_text, to_ms, why_not_text};
use super::library::{key_label, key_of};
use super::Ctl;

/// A job's run status, as `junos_sched_state.jobs[]` reports it.
fn job_state(state: &Value, id: &str) -> Value {
    state["jobs"].as_array().into_iter().flatten()
        .find(|j| j["id"].as_str() == Some(id))
        .cloned()
        .unwrap_or(Value::Null)
}

/// The numbers of a per-row array (`done`, `total`), or one number.
fn per_row(v: &Value) -> Vec<u64> {
    match v {
        Value::Array(a) => a.iter().map(|x| x.as_u64().unwrap_or(0)).collect(),
        other => other.as_u64().into_iter().collect(),
    }
}

/// Edit the plan the server last sent and save it.
fn edit_plan(ctl: Ctl, edit: impl FnOnce(&mut Plan)) {
    let mut plan = ctl.plan_untracked();
    edit(&mut plan);
    ctl.save(&plan);
}

#[component]
pub fn JunosJobs(
    plan: Memo<Plan>,
    state: RwSignal<Value>,
    /// Ticks every second, for the countdowns.
    now: RwSignal<f64>,
    #[prop(into)] site: Signal<SiteSnapshot>,
    ctl: Ctl,
    /// Open the job editor on the job at this index.
    on_edit: Callback<usize>,
    lang: RwSignal<Lang>,
) -> impl IntoView {
    let tr = move || t(lang.get());
    let jobs = Memo::new(move |_| plan.with(|p| p.jobs.clone()));
    let max_aborts = Memo::new(move |_| plan.with(|p| p.settings.max_aborts_per_job));

    view! {
        <div class=format!("{CARD} md:min-h-0")>
            <span class=CARD_TITLE>
                {move || format!("{} \u{00b7} {}", tr().sched_jobs_section, jobs.with(Vec::len))}
            </span>
            // Tonight's altitude of every job with a target.
            {move || {
                let tracks: Vec<Track> = jobs.with(|js| js.iter().enumerate().filter_map(|(i, j)| {
                    let target = j.target.as_ref()?;
                    Some(Track { ra_deg: target.ra_h * 15.0, dec_deg: target.dec_deg, window: None,
                                 label: Some(format!("#{}", i + 1)) })
                }).collect());
                (!tracks.is_empty()).then(|| {
                    let site = site.get();
                    view! { <div class="shrink-0">{altitude_chart(Night::tonight(&site), site, tracks, None, None, tr())}</div> }
                })
            }}
            <div class="flex flex-col gap-2 md:flex-1 md:min-h-0 md:overflow-y-auto [overscroll-behavior:contain]">
                {move || {
                    let tr = tr();
                    let list = jobs.get();
                    if list.is_empty() {
                        return view! {
                            <div class="py-8 px-4 text-center text-sm text-text-faint">{tr.jsched_no_jobs}</div>
                        }.into_any();
                    }
                    let n = list.len();
                    list.into_iter().enumerate()
                        .map(|(i, job)| job_card(i, n, job, plan, state, now, max_aborts, ctl, on_edit, tr))
                        .collect::<Vec<_>>()
                        .into_any()
                }}
                {move || filler_card(state, now, ctl, tr())}
            </div>
        </div>
    }
}

/// The dark filler while it runs, or while it is off tonight: no plan job,
/// so a card of its own with what it is doing (its one Capture step and the
/// batch) and Skip (off for tonight) or Put back.
fn filler_card(state: RwSignal<Value>, now: RwSignal<f64>, ctl: Ctl, tr: &'static Translations) -> Option<impl IntoView> {
    use junos_sched::engine::FILLER;
    let (active, off) = state.with(|s| {
        let active = (s["active"]["job"].as_str() == Some(FILLER)).then(|| (s["active"].clone(), s["batch"].clone()));
        (active, s["filler_off"].as_bool() == Some(true))
    });
    if active.is_none() && !off {
        return None;
    }
    let status = job_status_label(tr, if active.is_some() { "running" } else { "skipped" });
    let steps = [Step::new(StepKind::Capture)];
    let body = active.map(|(a, b)| view! {
        <span class="text-xs text-text-muted">{tr.jsched_reason_filler}</span>
        {active_view(tr, &a, &b, now.get(), &steps)}
    });
    let button = if off {
        view! {
            <button class="btn btn-ghost btn--sm"
                    on:click=move |_| ctl.control("unskip", Some(FILLER))>{tr.jsched_unskip_job}</button>
        }.into_any()
    } else {
        view! {
            <button class="btn btn-ghost btn--sm" title=tr.jsched_skip_hint
                    on:click=move |_| ctl.control("skip_job", Some(FILLER))>{tr.jsched_skip_job}</button>
        }.into_any()
    };
    Some(view! {
        <div class="rounded-lg border border-accent-cyan-dim bg-bg-elev-2 p-3 flex flex-col gap-1.5">
            <div class="flex items-center gap-2 min-w-0">
                <span class="flex-1 min-w-0 truncate font-semibold text-text-blue-bright">{tr.jsched_filler_job}</span>
                <span class=format!("shrink-0 text-sm {}", status.1)>{status.0}</span>
            </div>
            {body}
            <div class="flex justify-end">{button}</div>
        </div>
    })
}

#[allow(clippy::too_many_arguments)]
fn job_card(
    i: usize,
    n: usize,
    job: Job,
    plan: Memo<Plan>,
    state: RwSignal<Value>,
    now: RwSignal<f64>,
    max_aborts: Memo<u32>,
    ctl: Ctl,
    on_edit: Callback<usize>,
    tr: &'static Translations,
) -> impl IntoView {
    let id = job.id.clone();
    let st = {
        let id = id.clone();
        Memo::new(move |_| state.with(|s| job_state(s, &id)))
    };
    let active = {
        let id = id.clone();
        Memo::new(move |_| state.with(|s| {
            (s["active"]["job"].as_str() == Some(id.as_str())).then(|| (s["active"].clone(), s["batch"].clone()))
        }))
    };
    // A skipped job is `aborted` with `skipped` set.
    let status = move || st.with(|s| match s["status"].as_str().unwrap_or_default() {
        "aborted" if s["skipped"].as_bool() == Some(true) => "skipped".to_string(),
        other => other.to_string(),
    });
    let is_active = move || active.with(Option::is_some);

    let where_ = match &job.target {
        Some(target) => format!("{} {}", fmt_ra(target.ra_h * 15.0), fmt_dec(target.dec_deg)),
        None => tr.jsched_calibration.to_string(),
    };
    let disabled = !job.enabled;
    let frames = job.frames.clone();
    let counts: Vec<u64> = frames.iter().map(|f| u64::from(f.count)).collect();

    // Done / total over every row, then per row.
    let progress = {
        let counts = counts.clone();
        move || st.with(|s| {
            let done = per_row(&s["done"]);
            let total = Some(per_row(&s["total"])).filter(|t| !t.is_empty()).unwrap_or_else(|| counts.clone());
            (done, total)
        })
    };
    let bar = {
        let progress = progress.clone();
        move || {
            let (done, total) = progress();
            let (d, t): (u64, u64) = (done.iter().sum(), total.iter().sum());
            let pct = if t > 0 { (d * 100 / t).min(100) } else { 0 };
            view! {
                <div class="flex items-center gap-2">
                    <div class="flex-1 h-1.5 rounded-full bg-border-strong overflow-hidden">
                        <div class="h-full rounded-full bg-accent-cyan" style=format!("width:{pct}%")></div>
                    </div>
                    <span class="shrink-0 font-mono text-xs text-text-muted">{format!("{d}/{t}")}</span>
                </div>
            }
        }
    };
    let library_job = job.kind == JobKind::Library;
    let rig = job.rig.clone();
    let rows = move || {
        let (done, total) = progress();
        // A running Library job shoots its own rows, the sets its camera
        // lacked when it started — the library's `missing` of that camera,
        // in the same order — not the plan's.
        let live = (library_job && is_active()).then(|| {
            let camera = plan.with(|p| p.rigs.iter().find(|r| r.profile == rig).map(|r| r.camera.clone()))
                .unwrap_or_default();
            let named: Vec<String> = ctl.junos.library.with(|l| {
                l["missing"].as_array().into_iter().flatten()
                    .filter_map(key_of)
                    .filter(|k| k.camera == camera)
                    .map(|k| key_label(&k))
                    .collect()
            });
            if named.len() == total.len() { named } else { (1..=total.len()).map(|r| format!("#{r}")).collect() }
        });
        let labels: Vec<(String, u64)> = match live {
            Some(named) => named.into_iter().map(|n| (n, 0)).collect(),
            None => frames.iter().map(|f| {
                let filter = f.filter.as_deref().map(|x| format!(" {x}")).unwrap_or_default();
                (format!("{}{filter} {}s", frame_kind_label(f.kind), f.exposure), u64::from(f.count))
            }).collect(),
        };
        labels.into_iter().enumerate().map(|(r, (label, count))| {
            let d = done.get(r).copied().unwrap_or(0);
            let t = total.get(r).copied().unwrap_or(count);
            let cls = if d >= t && t > 0 { "chip h-6 px-2 text-xs font-mono text-text-blue" } else { "chip h-6 px-2 text-xs font-mono" };
            view! { <span class=cls>{format!("{label} {d}/{t}")}</span> }
        }).collect::<Vec<_>>()
    };

    // The step the run is on, when this job is the active one.
    let steps = job.steps.clone();
    let active_line = move || active.get().map(|(a, b)| active_view(tr, &a, &b, now.get(), &steps));

    // Why it doesn't run, its last error, its cooldown and aborts.
    let notes = move || st.with(|s| {
        let why = why_not_text(tr, &s["why_not"]);
        let cooldown = to_ms(&s["cooldown_until"]).filter(|t| *t > now.get()).map(hms);
        // The last error only while it holds the job back (aborted, in
        // error, cooling down): the engine keeps it after the job recovers.
        // A skip's "skipped" says no more than the status. Translated by its
        // code, the English text as the title.
        let holds = matches!(s["status"].as_str(), Some("aborted" | "error")) || cooldown.is_some();
        let err = Some(&s["last_error"]).filter(|_| holds && s["skipped"].as_bool() != Some(true))
            .and_then(|e| Some((last_error_text(tr, e)?, reason_text(e).unwrap_or_default())));
        let aborts = s["aborts"].as_u64().filter(|a| *a > 0);
        view! {
            {why.map(|w| view! { <span class="text-xs text-text-muted">{format!("{} {w}", tr.jsched_why_not)}</span> })}
            {err.map(|(e, text)| view! { <span class="text-xs text-state-err" title=text>{format!("\u{26a0} {e}")}</span> })}
            {(cooldown.is_some() || aborts.is_some()).then(|| view! {
                <span class="text-xs text-state-warn">
                    {cooldown.map(|c| format!("{} {c}  ", tr.jsched_cooldown_until))}
                    {aborts.map(|a| format!("{} {a}/{}", tr.jsched_aborts, max_aborts.get()))}
                </span>
            })}
        }
    });

    let (id_reset, id_skip, id_unskip, id_toggle) = (id.clone(), id.clone(), id.clone(), id.clone());
    // Reset forgets the job's counts: two taps, as Stop.
    let reset_armed = RwSignal::new(false);
    let on_reset = move |_| {
        if reset_armed.get_untracked() {
            reset_armed.set(false);
            ctl.control("reset_job", Some(&id_reset));
        } else {
            reset_armed.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                gloo_timers::future::TimeoutFuture::new(3000).await;
                reset_armed.try_set(false);
            });
        }
    };
    let on_toggle = move |ev: web_sys::Event| {
        let on = event_target_checked(&ev);
        // The box shows the plan: it flips once the server echoes the save,
        // and stays as it was when the save is refused.
        if let Some(el) = ev.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()) {
            el.set_checked(!on);
        }
        let id = id_toggle.clone();
        edit_plan(ctl, move |p| p.jobs.iter_mut().filter(|j| j.id == id).for_each(|j| j.enabled = on));
    };
    let move_by = move |delta: isize| {
        edit_plan(ctl, move |p| {
            let j = i as isize + delta;
            if i < p.jobs.len() && (0..p.jobs.len() as isize).contains(&j) {
                p.jobs.swap(i, j as usize);
            }
        });
    };

    view! {
        <div class=move || if is_active() {
                 "rounded-lg border border-accent-cyan-dim bg-bg-elev-2 p-3 flex flex-col gap-1.5"
             } else if disabled {
                 "rounded-lg border border-border-base bg-bg-elev-2 p-3 flex flex-col gap-1.5 opacity-60"
             } else {
                 "rounded-lg border border-border-base bg-bg-elev-2 p-3 flex flex-col gap-1.5"
             }>
            <div class="flex items-center gap-2 min-w-0">
                // Unticking the running job stops it; the run goes on.
                <input type="checkbox" class=CHECK
                       title=move || if is_active() { tr.jsched_enabled_active_hint } else { tr.jsched_enabled }
                       prop:checked=job.enabled on:change=on_toggle />
                <span class="shrink-0 font-mono text-xs text-text-faint">{format!("#{}", i + 1)}</span>
                <span class="flex-1 min-w-0 truncate font-semibold text-text-blue-bright">
                    {if job.name.is_empty() { job.id.clone() } else { job.name.clone() }}
                </span>
                <span class=move || format!("shrink-0 text-sm {}", job_status_label(tr, &status()).1)>
                    {move || job_status_label(tr, &status()).0}
                </span>
            </div>
            <div class="flex flex-wrap gap-x-3 gap-y-0.5 font-mono text-xs text-text-muted">
                <span>{where_}</span>
                <span>{job.rig.clone()}</span>
            </div>
            {bar}
            <div class="flex flex-wrap gap-1">{rows}</div>
            {active_line}
            {notes}
            <div class="flex flex-wrap items-center gap-1.5 pt-0.5">
                <button class="btn-icon text-text-muted" title=tr.sched_q_move_up disabled={i == 0}
                        on:click=move |_| move_by(-1)>"\u{2191}"</button>
                <button class="btn-icon text-text-muted" title=tr.sched_q_move_down disabled={i + 1 >= n}
                        on:click=move |_| move_by(1)>"\u{2193}"</button>
                <button class="btn-icon text-text-muted" title=tr.jsched_edit_job
                        on:click=move |_| on_edit.run(i)>"\u{270e}"</button>
                <span class="flex-1"></span>
                <button class="btn btn-ghost btn--sm" disabled=is_active
                        title=move || if is_active() { tr.jsched_reset_active } else { tr.jsched_reset_hint }
                        on:click=on_reset>
                    {move || if reset_armed.get() { tr.jsched_reset_confirm } else { tr.jsched_reset_job }}
                </button>
                // Skipped or aborted for the night: put it back, counts kept.
                {move || if st.with(|s| s["status"].as_str() == Some("aborted")) {
                    let id = id_unskip.clone();
                    view! {
                        <button class="btn btn-ghost btn--sm" title=tr.jsched_unskip_hint
                                on:click=move |_| ctl.control("unskip", Some(&id))>{tr.jsched_unskip_job}</button>
                    }.into_any()
                } else {
                    let id = id_skip.clone();
                    view! {
                        <button class="btn btn-ghost btn--sm" title=tr.jsched_skip_hint
                                on:click=move |_| ctl.control("skip_job", Some(&id))>{tr.jsched_skip_job}</button>
                    }.into_any()
                }}
            </div>
        </div>
    }
}

/// What the active job is doing: its step, attempt, recovery, batch,
/// deadline and detail (`junos_sched_state.active` and `.batch`).
fn active_view(tr: &'static Translations, a: &Value, b: &Value, now: f64, steps: &[Step]) -> impl IntoView + use<> {
    let tag = a["kind"].as_str().unwrap_or_default().to_string();
    let step = a["step"].as_u64().map(|s| format!("{}. ", s + 1)).unwrap_or_default();
    let label = Some(kind_label(tr, &tag)).filter(|l| *l != "?").map(str::to_string)
        .or_else(|| a["step"].as_u64().and_then(|s| steps.get(s as usize))
            .map(|s| kind_label(tr, super::labels::kind_tag(&s.kind)).to_string()))
        .unwrap_or(tag);
    let attempt = match (a["attempt"].as_u64(), a["of"].as_u64()) {
        // From the first retry on: a first attempt is the normal case.
        (Some(n), Some(of)) if n > 1 => Some(format!("{} {n}/{of}", tr.jsched_attempt)),
        _ => None,
    };
    let recovering = a["recovering"].as_bool().unwrap_or(false)
        || a["recovering"].as_str().is_some_and(|s| !s.is_empty());
    let deadline = to_ms(&a["deadline"]).map(|d| countdown(d - now));
    let detail = detail_text(tr, a);
    let batch = match (b["row"].as_u64(), b["seqv"].as_u64(), b["planned"].as_u64()) {
        (Some(row), Some(seqv), Some(planned)) => Some(format!("#{} {seqv}/{planned}", row + 1)),
        _ => None,
    };
    view! {
        <div class="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs">
            <span class="text-accent-cyan font-semibold">{format!("\u{25b6} {step}{label}")}</span>
            {attempt.map(|s| view! { <span class="font-mono text-state-warn">{s}</span> })}
            {recovering.then(|| view! { <span class="text-state-warn">{tr.jsched_recovering}</span> })}
            {batch.map(|s| view! { <span class="font-mono text-text-muted">{s}</span> })}
            {deadline.map(|s| view! { <span class="font-mono text-text-muted">{format!("\u{23f1} {s}")}</span> })}
            {detail.map(|s| view! { <span class="text-text-muted">{s}</span> })}
        </div>
    }
}
