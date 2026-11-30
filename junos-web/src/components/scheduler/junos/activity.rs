//! Junos mode: the alerts waiting for an Ack, and the log.

use leptos::prelude::*;
use serde_json::Value;

use crate::components::form::{CARD, CARD_TITLE};
use crate::i18n::{t, Lang};

use super::labels::{hms, to_ms};
use super::Ctl;

/// `junos_sched_state.alerts` not yet acknowledged, newest first; hidden
/// while there are none.
#[component]
pub fn JunosAlerts(state: RwSignal<Value>, ctl: Ctl, lang: RwSignal<Lang>) -> impl IntoView {
    let tr = move || t(lang.get());
    let alerts = Memo::new(move |_| state.with(|s| {
        let mut v: Vec<Value> = s["alerts"].as_array().into_iter().flatten()
            .filter(|a| a["acked"].as_bool() != Some(true))
            .cloned()
            .collect();
        v.reverse();
        v
    }));

    view! {
        <Show when=move || alerts.with(|a| !a.is_empty())>
            <div class=format!("{CARD} shrink-0 md:max-h-[40%] md:overflow-y-auto")>
                <span class=CARD_TITLE>{move || tr().jsched_alerts}</span>
                {move || alerts.get().into_iter().map(|a| {
                    let critical = a["level"].as_str() == Some("critical");
                    let time = to_ms(&a["t"]).map(hms).unwrap_or_default();
                    let text = a["text"].as_str().unwrap_or_default().to_string();
                    let id = a["id"].clone();
                    view! {
                        <div class=if critical {
                                 "flex items-start gap-2 rounded-md border border-state-err p-2"
                             } else {
                                 "flex items-start gap-2 rounded-md border border-state-warn p-2"
                             }>
                            <span class=if critical { "shrink-0 text-state-err" } else { "shrink-0 text-state-warn" }>
                                "\u{26a0}"
                            </span>
                            <div class="flex-1 min-w-0 flex flex-col">
                                <span class="text-sm leading-snug text-text">{text}</span>
                                <span class="font-mono text-xs text-text-faint">{time}</span>
                            </div>
                            <button class="btn btn-ghost btn--sm shrink-0" on:click=move |_| ctl.ack(&id)>
                                {move || tr().jsched_ack}
                            </button>
                        </div>
                    }
                }).collect::<Vec<_>>()}
            </div>
        </Show>
    }
}

/// The scheduler's log, newest first (sorted by time: the relay keeps it
/// oldest first and appends the events).
#[component]
pub fn JunosLog(log: RwSignal<Value>, lang: RwSignal<Lang>) -> impl IntoView {
    let tr = move || t(lang.get());
    let lines = Memo::new(move |_| log.with(|l| {
        let mut v: Vec<Value> = l.as_array().cloned().unwrap_or_default();
        v.reverse();
        // Stable: lines of the same instant stay newest first.
        v.sort_by(|a, b| to_ms(&b["t"]).unwrap_or(0.0).total_cmp(&to_ms(&a["t"]).unwrap_or(0.0)));
        v
    }));

    view! {
        <div class=format!("{CARD} md:flex-1 md:min-h-0")>
            <span class=CARD_TITLE>{move || tr().sched_log_title}</span>
            <Show
                when=move || lines.with(|l| !l.is_empty())
                fallback=move || view! { <div class="py-4 text-sm text-text-faint">{move || tr().sched_log_empty}</div> }
            >
                <div class="max-h-[40dvh] md:max-h-none md:flex-1 md:min-h-0 overflow-auto [overscroll-behavior:contain] \
                            flex flex-col gap-0.5 font-mono text-xs leading-relaxed">
                    {move || lines.get().into_iter().map(|l| {
                        let cls = match l["level"].as_str().unwrap_or_default() {
                            "error" | "critical" => "text-state-err",
                            "warn" | "warning" => "text-state-warn",
                            _ => "text-text-dim",
                        };
                        let time = to_ms(&l["t"]).map(hms).unwrap_or_default();
                        let job = l["job"].as_str().filter(|j| !j.is_empty()).map(|j| format!("[{j}] "));
                        let text = l["text"].as_str().unwrap_or_default().to_string();
                        view! {
                            <div class=format!("break-words {cls}")>
                                <span class="text-text-faint">{time}</span>" "{job}{text}
                            </div>
                        }
                    }).collect::<Vec<_>>()}
                </div>
            </Show>
        </div>
    }
}
