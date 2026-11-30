//! Junos mode: a job's ordered steps — add, remove, move, each with its
//! error policy — and the policy sheet (retries, delay, timeout, the
//! recoveries before each retry, what happens once they are spent).
//!
//! A step without a policy of its own takes its kind's default
//! (`Policy::default_for`), which the sheet shows; editing a value makes it
//! the step's own, "Use defaults" drops it again.

use leptos::prelude::*;

use junos_sched::model::{OnFail, Policy, Recovery, Step, StepKind};

use crate::components::form::{CARD, CARD_TITLE, FOOTER, LABEL, NUM, ROW, SELECT};
use crate::dom::event_target_value;
use crate::i18n::{t, Lang, Translations};

use super::labels::{kind_label, kind_tag};
use super::rows::{flag_row, num_row};

/// The kinds a step can be, in the add menu's order.
const KINDS: &[&str] = &["unpark", "track", "align", "focus", "guide", "capture", "open_cap", "wait", "park"];

fn kind_from_tag(tag: &str) -> Option<StepKind> {
    Some(match tag {
        "unpark" => StepKind::Unpark,
        "track" => StepKind::Track,
        "align" => StepKind::Align,
        "focus" => StepKind::Focus,
        "guide" => StepKind::Guide,
        "capture" => StepKind::Capture,
        "park" => StepKind::Park,
        "open_cap" => StepKind::OpenCap,
        "wait" => StepKind::Wait { s: 60 },
        _ => return None,
    })
}

pub fn recovery_label(tr: &'static Translations, r: &Recovery) -> String {
    match r {
        Recovery::Track => tr.jsched_step_track.to_string(),
        Recovery::Align => tr.jsched_step_align.to_string(),
        Recovery::Focus => tr.jsched_step_focus.to_string(),
        Recovery::Guide { recalibrate: false } => tr.jsched_step_guide.to_string(),
        Recovery::Guide { recalibrate: true } => tr.jsched_rec_guide_recal.to_string(),
        Recovery::Wait { s } => format!("{} {s} s", tr.jsched_step_wait),
    }
}

fn on_fail_label(tr: &'static Translations, f: &OnFail) -> String {
    match f {
        OnFail::Continue => tr.jsched_fail_continue.to_string(),
        OnFail::AbortJob { cooldown_min } => format!("{} \u{00b7} {cooldown_min} min", tr.jsched_fail_abort_job),
        OnFail::ParkAndWait { min } => format!("{} \u{00b7} {min} min", tr.jsched_fail_park_wait),
        OnFail::Stop => tr.jsched_fail_stop.to_string(),
    }
}

/// "3 × 5 s · Abort job · 20 min".
fn policy_summary(tr: &'static Translations, p: &Policy) -> String {
    format!("{} \u{00d7} {} s \u{00b7} {}", p.retries, p.retry_delay_s, on_fail_label(tr, &p.on_fail))
}

/// The ordered step list. `edited` turns on with the first change: until
/// then the editor keeps the steps on `default_steps` of the frames.
#[component]
pub fn StepList(
    steps: RwSignal<Vec<Step>>,
    edited: RwSignal<bool>,
    /// The step whose policy sheet is open.
    policy_open: RwSignal<Option<usize>>,
    on_defaults: Callback<()>,
    lang: RwSignal<Lang>,
) -> impl IntoView {
    let tr = move || t(lang.get());
    let edit = move |f: Box<dyn FnOnce(&mut Vec<Step>)>| {
        steps.update(|s| f(s));
        edited.set(true);
    };
    let add_kind = RwSignal::new("focus".to_string());

    let row = move |i: usize| {
        let step = move || steps.with(|s| s.get(i).cloned());
        let n = move || steps.with(Vec::len);
        let label = move || step().map(|s| kind_label(tr(), kind_tag(&s.kind))).unwrap_or_default();
        let wait_s = move || step().and_then(|s| match s.kind { StepKind::Wait { s } => Some(s), _ => None });
        let summary = move || step().map(|s| {
            let tr = tr();
            let own = if s.policy.is_some() { tr.jsched_policy_own } else { tr.jsched_policy_default };
            format!("{own} \u{00b7} {}", policy_summary(tr, &s.effective_policy()))
        });
        view! {
            <div class="flex items-center gap-1.5 rounded-md border border-border-base bg-bg-elev-2 px-2 py-1">
                <span class="w-5 shrink-0 font-mono text-xs text-text-faint">{format!("{}.", i + 1)}</span>
                <div class="flex-1 min-w-0 flex flex-col">
                    <div class="flex items-center gap-1.5">
                        <span class="text-sm font-semibold text-text-blue">{label}</span>
                        {move || wait_s().map(|s| view! {
                            <input type="number" min="0" step="1" class=NUM prop:value={s.to_string()}
                                   on:change=move |ev| {
                                       if let Ok(v) = event_target_value(&ev).trim().parse::<u32>() {
                                           edit(Box::new(move |st| if let Some(x) = st.get_mut(i) { x.kind = StepKind::Wait { s: v } }));
                                       }
                                   } />
                            <span class="text-xs text-text-muted">"s"</span>
                        })}
                    </div>
                    <span class="truncate text-xs text-text-muted">{summary}</span>
                </div>
                <button type="button" class="btn-icon shrink-0 text-text-muted" title=move || tr().jsched_policy
                        on:click=move |_| policy_open.set(Some(i))>"\u{2699}"</button>
                <button type="button" class="btn-icon shrink-0 text-text-muted" title=move || tr().sched_q_move_up
                        disabled=move || i == 0
                        on:click=move |_| edit(Box::new(move |s| if i > 0 && i < s.len() { s.swap(i - 1, i) }))>
                    "\u{2191}"
                </button>
                <button type="button" class="btn-icon shrink-0 text-text-muted" title=move || tr().sched_q_move_down
                        disabled=move || { i + 1 >= n() }
                        on:click=move |_| edit(Box::new(move |s| if i + 1 < s.len() { s.swap(i, i + 1) }))>
                    "\u{2193}"
                </button>
                <button type="button" class="btn-icon shrink-0 text-text-muted" title=move || tr().sched_q_remove_step
                        on:click=move |_| edit(Box::new(move |s| if i < s.len() { s.remove(i); }))>
                    "\u{2716}"
                </button>
            </div>
        }
    };

    view! {
        <div class=CARD>
            <div class="flex items-center gap-2">
                <span class=format!("{CARD_TITLE} flex-1")>{move || tr().jsched_steps_title}</span>
                <button type="button" class="btn btn-ghost btn--sm" title=move || tr().jsched_steps_defaults_hint
                        on:click=move |_| on_defaults.run(())>
                    {move || tr().jsched_use_defaults}
                </button>
            </div>
            <For each=move || 0..steps.with(Vec::len) key=|i| *i let:i>
                {row(i)}
            </For>
            <div class=ROW>
                <select class=format!("{SELECT} flex-1") on:change=move |ev| add_kind.set(event_target_value(&ev))>
                    {KINDS.iter().map(|k| view! {
                        <option value=*k prop:selected=move || add_kind.with(|a| a == k)>{move || kind_label(tr(), k)}</option>
                    }).collect::<Vec<_>>()}
                </select>
                <button type="button" class="btn btn-primary btn--sm shrink-0"
                        on:click=move |_| if let Some(k) = kind_from_tag(&add_kind.get_untracked()) {
                            edit(Box::new(move |s| s.push(Step::new(k))));
                        }>
                    {move || format!("+ {}", tr().sched_q_add_step)}
                </button>
            </div>
        </div>
    }
}

/// The policy being edited, and whether it is the step's own.
#[derive(Clone)]
struct Draft {
    policy: Policy,
    own: bool,
}

/// One list of recoveries (before each retry, or after guiding is lost).
fn recovery_list(
    draft: RwSignal<Draft>,
    get: fn(&Policy) -> &Vec<Recovery>,
    get_mut: fn(&mut Policy) -> &mut Vec<Recovery>,
    lang: RwSignal<Lang>,
) -> impl IntoView {
    let tr = move || t(lang.get());
    let edit = move |f: Box<dyn FnOnce(&mut Vec<Recovery>)>| draft.update(|d| {
        f(get_mut(&mut d.policy));
        d.own = true;
    });
    let add = RwSignal::new("guide".to_string());
    let len = move || draft.with(|d| get(&d.policy).len());
    let row = move |i: usize| {
        let label = move || draft.with(|d| get(&d.policy).get(i).map(|r| recovery_label(tr(), r))).unwrap_or_default();
        let wait_s = move || draft.with(|d| match get(&d.policy).get(i) { Some(Recovery::Wait { s }) => Some(*s), _ => None });
        view! {
            <div class="flex items-center gap-1.5 rounded-md border border-border-base px-2 py-0.5">
                <span class="w-5 shrink-0 font-mono text-xs text-text-faint">{format!("{}.", i + 1)}</span>
                <span class="flex-1 min-w-0 truncate text-sm">{label}</span>
                {move || wait_s().map(|s| view! {
                    <input type="number" min="0" step="1" class=NUM prop:value={s.to_string()}
                           on:change=move |ev| {
                               if let Ok(v) = event_target_value(&ev).trim().parse::<u32>() {
                                   edit(Box::new(move |l| if let Some(r) = l.get_mut(i) { *r = Recovery::Wait { s: v } }));
                               }
                           } />
                })}
                <button type="button" class="btn-icon shrink-0 text-text-muted" disabled=move || i == 0
                        on:click=move |_| edit(Box::new(move |l| if i > 0 && i < l.len() { l.swap(i - 1, i) }))>"\u{2191}"</button>
                <button type="button" class="btn-icon shrink-0 text-text-muted" disabled=move || { i + 1 >= len() }
                        on:click=move |_| edit(Box::new(move |l| if i + 1 < l.len() { l.swap(i, i + 1) }))>"\u{2193}"</button>
                <button type="button" class="btn-icon shrink-0 text-text-muted"
                        on:click=move |_| edit(Box::new(move |l| if i < l.len() { l.remove(i); }))>"\u{2716}"</button>
            </div>
        }
    };
    let options: [(&str, fn(&'static Translations) -> String); 6] = [
        ("track", |tr| tr.jsched_step_track.into()),
        ("align", |tr| tr.jsched_step_align.into()),
        ("focus", |tr| tr.jsched_step_focus.into()),
        ("guide", |tr| tr.jsched_step_guide.into()),
        ("guide_recal", |tr| tr.jsched_rec_guide_recal.into()),
        ("wait", |tr| format!("{} 60 s", tr.jsched_step_wait)),
    ];
    view! {
        <div class="flex flex-col gap-1">
            <For each=move || 0..len() key=|i| *i let:i>{row(i)}</For>
            <Show when=move || len() == 0>
                <span class="text-xs text-text-faint">{move || tr().jsched_rec_none}</span>
            </Show>
            <div class=ROW>
                <select class=format!("{SELECT} flex-1") on:change=move |ev| add.set(event_target_value(&ev))>
                    {options.into_iter().map(|(v, label)| view! {
                        <option value=v prop:selected=move || add.with(|a| a == v)>{move || label(tr())}</option>
                    }).collect::<Vec<_>>()}
                </select>
                <button type="button" class="btn btn-ghost btn--sm shrink-0"
                        on:click=move |_| {
                            let r = match add.get_untracked().as_str() {
                                "track" => Recovery::Track,
                                "align" => Recovery::Align,
                                "focus" => Recovery::Focus,
                                "guide_recal" => Recovery::Guide { recalibrate: true },
                                "wait" => Recovery::Wait { s: 60 },
                                _ => Recovery::Guide { recalibrate: false },
                            };
                            edit(Box::new(move |l| l.push(r)));
                        }>
                    {move || format!("+ {}", tr().jsched_rec_add)}
                </button>
            </div>
        </div>
    }
}

/// The policy sheet's body for step `idx`: edits a draft, Apply writes it
/// into the step (`None` when it is the kind's default).
#[component]
pub fn PolicySheet(
    steps: RwSignal<Vec<Step>>,
    /// The step list's: a policy of its own keeps the steps off the defaults.
    edited: RwSignal<bool>,
    idx: usize,
    on_close: Callback<()>,
    lang: RwSignal<Lang>,
) -> impl IntoView {
    let tr = move || t(lang.get());
    let Some(step) = steps.with_untracked(|s| s.get(idx).cloned()) else {
        return view! { <div class="p-3"></div> }.into_any();
    };
    let kind = step.kind.clone();
    let is_capture = kind == StepKind::Capture;
    let draft = RwSignal::new(Draft { policy: step.effective_policy(), own: step.policy.is_some() });
    let kind_defaults = kind.clone();
    let use_defaults = move |_| draft.set(Draft { policy: Policy::default_for(&kind_defaults), own: false });

    let fail_tag = move || draft.with(|d| match d.policy.on_fail {
        OnFail::Continue => "continue",
        OnFail::AbortJob { .. } => "abort_job",
        OnFail::ParkAndWait { .. } => "park_and_wait",
        OnFail::Stop => "stop",
    });
    let fail_minutes = move || draft.with(|d| match d.policy.on_fail {
        OnFail::AbortJob { cooldown_min } => Some(cooldown_min),
        OnFail::ParkAndWait { min } => Some(min),
        _ => None,
    });
    let set_fail = move |tag: String| draft.update(|d| {
        d.policy.on_fail = match tag.as_str() {
            "continue" => OnFail::Continue,
            "park_and_wait" => OnFail::ParkAndWait { min: 30 },
            "stop" => OnFail::Stop,
            _ => OnFail::AbortJob { cooldown_min: 20 },
        };
        d.own = true;
    });
    let set_minutes = move |v: u32| draft.update(|d| {
        match &mut d.policy.on_fail {
            OnFail::AbortJob { cooldown_min } => *cooldown_min = v,
            OnFail::ParkAndWait { min } => *min = v,
            _ => {}
        }
        d.own = true;
    });
    let apply = move |_| {
        let d = draft.get_untracked();
        steps.update(|s| if let Some(st) = s.get_mut(idx) {
            st.policy = d.own.then(|| {
                let mut p = d.policy;
                if !is_capture { p.on_guide_lost.clear(); }
                p
            });
        });
        edited.set(true);
        on_close.run(());
    };
    let fails: [(&str, fn(&'static Translations) -> &'static str); 4] = [
        ("continue", |tr| tr.jsched_fail_continue),
        ("abort_job", |tr| tr.jsched_fail_abort_job),
        ("park_and_wait", |tr| tr.jsched_fail_park_wait),
        ("stop", |tr| tr.jsched_fail_stop),
    ];
    let tag = kind_tag(&kind);

    view! {
        <div class="flex-1 min-h-0 overflow-y-auto [overscroll-behavior:contain] p-3 flex flex-col gap-3">
            <div class=CARD>
                <div class="flex items-center gap-2">
                    <span class=format!("{CARD_TITLE} flex-1")>
                        {move || format!("{}. {}", idx + 1, kind_label(tr(), tag))}
                    </span>
                    <span class=move || if draft.with(|d| d.own) { "badge badge--info" } else { "badge" }>
                        {move || if draft.with(|d| d.own) { tr().jsched_policy_own } else { tr().jsched_policy_default }}
                    </span>
                </div>
                {num_row(draft, move || tr().jsched_retries, "", |d| f64::from(d.policy.retries),
                         |d, v| { d.policy.retries = v.clamp(0.0, 20.0) as u8; d.own = true; })}
                {num_row(draft, move || tr().jsched_retry_delay, "s", |d| f64::from(d.policy.retry_delay_s),
                         |d, v| { d.policy.retry_delay_s = v.max(0.0) as u32; d.own = true; })}
                {flag_row(draft, move || tr().jsched_backoff, |d| d.policy.backoff,
                          |d, v| { d.policy.backoff = v; d.own = true; })}
                {num_row(draft, move || tr().jsched_timeout, "s", |d| f64::from(d.policy.timeout_s),
                         |d, v| { d.policy.timeout_s = v.max(0.0) as u32; d.own = true; })}
                <span class="text-xs text-text-faint">{move || tr().jsched_timeout_hint}</span>
            </div>
            <div class=CARD>
                <span class=CARD_TITLE>{move || tr().jsched_recovery}</span>
                <span class="text-xs text-text-faint">{move || tr().jsched_recovery_hint}</span>
                {recovery_list(draft, |p| &p.recovery, |p| &mut p.recovery, lang)}
            </div>
            <div class=CARD>
                <span class=CARD_TITLE>{move || tr().jsched_on_fail}</span>
                <div class=ROW>
                    <select class=format!("{SELECT} flex-1") on:change=move |ev| set_fail(event_target_value(&ev))>
                        {fails.into_iter().map(|(v, label)| view! {
                            <option value=v prop:selected=move || fail_tag() == v>{move || label(tr())}</option>
                        }).collect::<Vec<_>>()}
                    </select>
                    {move || fail_minutes().map(|m| view! {
                        <input type="number" min="0" step="1" class=NUM prop:value={m.to_string()}
                               on:change=move |ev| { if let Ok(v) = event_target_value(&ev).trim().parse::<u32>() { set_minutes(v) } } />
                        <span class="text-sm text-text-muted">"min"</span>
                    })}
                </div>
                <span class="text-xs text-text-faint">{move || match fail_tag() {
                    "continue" => tr().jsched_fail_continue_hint,
                    "park_and_wait" => tr().jsched_fail_park_wait_hint,
                    "stop" => tr().jsched_fail_stop_hint,
                    _ => tr().jsched_fail_abort_job_hint,
                }}</span>
            </div>
            {is_capture.then(|| view! {
                <div class=CARD>
                    <span class=CARD_TITLE>{move || tr().jsched_on_guide_lost}</span>
                    <span class=format!("{LABEL} whitespace-normal text-xs text-text-faint")>{move || tr().jsched_on_guide_lost_hint}</span>
                    {recovery_list(draft, |p| &p.on_guide_lost, |p| &mut p.on_guide_lost, lang)}
                </div>
            })}
        </div>
        <div class=FOOTER>
            <button type="button" class="btn btn-ghost h-11 shrink-0" disabled=move || !draft.with(|d| d.own)
                    on:click=use_defaults>
                {move || tr().jsched_use_defaults}
            </button>
            <span class="flex-1"></span>
            <button type="button" class="btn btn-primary h-11 px-5 shrink-0 font-semibold" on:click=apply>
                {move || tr().jsched_apply}
            </button>
        </div>
    }.into_any()
}
