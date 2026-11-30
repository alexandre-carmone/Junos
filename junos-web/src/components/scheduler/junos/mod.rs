//! Scheduler tab, Junos mode: junos-server's own scheduler.
//!
//! Same shell as the KStars mode: a header (mode pills · run state), a run
//! bar (reason, links, sun), then the job cards beside the alerts and the
//! log — one scrolling column on phones, jobs | alerts + log from `md` — and
//! a pinned footer with the run's buttons.
//!
//! Inbound (stickies the relay replays): `junos_sched_plan {plan}`,
//! `junos_sched_state`, `junos_sched_log {lines}`, plus `junos_sched_event`
//! and `junos_sched_reply {req, ok, errors, rev}`.
//! Outbound: `junos_sched_control {req, action, job?}` and
//! `junos_sched_plan_save {req, base_rev, plan}` — a reorder or an enable
//! toggle edits the whole plan, which the server echoes once saved.

use leptos::prelude::*;
use serde_json::{json, Value};

use junos_sched::model::Plan;

use crate::compat::{JunosSchedSignals, SiteSnapshot};
use crate::components::form::FOOTER;
use crate::components::tab_wheel_icons::tab_icon;
use crate::i18n::{t, Lang};
use crate::ws::SendCmd;
use crate::ws_helpers::{sched_cmd, sched_reply};
use crate::Tab;

mod activity;
mod jobs;
mod labels;

use activity::{JunosAlerts, JunosLog};
use jobs::JunosJobs;
use labels::{reply_error, run_active, run_label};

/// Sends the scheduler's requests and remembers the last one, whose reply
/// the footer shows.
#[derive(Clone, Copy)]
pub(super) struct Ctl {
    send: StoredValue<SendCmd>,
    junos: JunosSchedSignals,
    /// The last request's `req`.
    last: RwSignal<Option<String>>,
}

impl Ctl {
    fn new(send: SendCmd, junos: JunosSchedSignals) -> Self {
        Self { send: StoredValue::new(send), junos, last: RwSignal::new(None) }
    }

    fn request(&self, ty: &str, payload: Value) {
        let req = self.send.with_value(|s| sched_cmd(s, ty, payload));
        self.last.set(Some(req));
    }

    /// `junos_sched_control {action, job?}`.
    pub fn control(&self, action: &str, job: Option<&str>) {
        let mut payload = json!({ "action": action });
        if let Some(job) = job {
            payload["job"] = job.into();
        }
        self.request("junos_sched_control", payload);
    }

    /// Acknowledge one alert: `ack` with the alert's `id` beside the wire's
    /// `action` (the server may ack them all).
    pub fn ack(&self, id: &Value) {
        self.request("junos_sched_control", json!({ "action": "ack", "id": id }));
    }

    /// The plan as the server last sent it; an empty one before that.
    pub fn plan_untracked(&self) -> Plan {
        self.junos.plan.with_untracked(parse_plan)
    }

    /// `junos_sched_plan_save` from the plan's own `rev`.
    pub fn save(&self, plan: &Plan) {
        let value = serde_json::to_value(plan).unwrap_or(Value::Null);
        self.request("junos_sched_plan_save", json!({ "base_rev": plan.rev, "plan": value }));
    }

    /// The last request's reply: `None` while none has come (or nothing was
    /// sent), else `Ok` or the errors it gave.
    fn outcome(&self) -> Option<Result<(), Vec<Value>>> {
        let req = self.last.get()?;
        let reply = sched_reply(self.junos.replies, &req)?;
        if reply["ok"].as_bool() == Some(true) {
            Some(Ok(()))
        } else {
            Some(Err(reply["errors"].as_array().cloned().unwrap_or_default()))
        }
    }
}

/// The plan from its JSON; an empty plan when there is none or it doesn't
/// parse.
pub(super) fn parse_plan(v: &Value) -> Plan {
    if v.is_null() {
        return Plan::default();
    }
    serde_json::from_value(v.clone()).unwrap_or_else(|e| {
        debug_log!("junos_sched_plan does not parse: {e}");
        Plan::default()
    })
}

#[component]
pub fn JunosScheduler(
    junos: JunosSchedSignals,
    /// KStars' `SchedulerState`: no junos run starts while its scheduler is
    /// starting up, running, paused or shutting down (1–4).
    #[prop(into)] kstars_status: Signal<i64>,
    #[prop(into)] site: Signal<SiteSnapshot>,
    /// KStars | Junos.
    mode: RwSignal<String>,
    #[prop(into)] send: SendCmd,
    lang: RwSignal<Lang>,
) -> impl IntoView {
    let tr = move || t(lang.get());
    let ctl = Ctl::new(send, junos);

    let plan = Memo::new(move |_| junos.plan.with(parse_plan));
    let run = Memo::new(move |_| junos.state.with(|s| s["run"].as_str().unwrap_or("idle").to_string()));
    let reason = Memo::new(move |_| junos.state.with(|s| labels::reason_text(&s["reason"])));

    // A clock for the countdowns, while the tab is up.
    let now = RwSignal::new(js_sys::Date::now());
    wasm_bindgen_futures::spawn_local(async move {
        while now.try_set(js_sys::Date::now()).is_none() {
            gloo_timers::future::TimeoutFuture::new(1000).await;
        }
    });

    let kstars_busy = move || (1..=4).contains(&kstars_status.get());
    let can_start = move || !kstars_busy() && plan.with(|p| p.jobs.iter().any(|j| j.enabled));

    // Stop takes two taps: a night's run shouldn't end on a slip.
    let stop_armed = RwSignal::new(false);
    let on_stop = move |_| {
        if stop_armed.get_untracked() {
            stop_armed.set(false);
            ctl.control("stop", None);
        } else {
            stop_armed.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                gloo_timers::future::TimeoutFuture::new(3000).await;
                stop_armed.try_set(false);
            });
        }
    };

    let link = move |key: &'static str, label: fn(&'static crate::i18n::Translations) -> &'static str| {
        let on = move || junos.state.with(|s| s["links"][key].as_bool());
        view! {
            <span class=move || match on() {
                      Some(true) => "badge badge--ok",
                      Some(false) => "badge badge--err",
                      None => "badge",
                  }>
                {move || label(tr())}
            </span>
        }
    };
    let sun = move || junos.state.with(|s| s["sun_alt"].as_f64())
        .map(|a| format!("\u{2609} {a:+.1}\u{00b0}"));

    let latest = move || junos.log.with(|l| {
        l.as_array().and_then(|v| v.last()).and_then(|x| x["text"].as_str()).unwrap_or_default().to_string()
    });
    let outcome = move || {
        let tr = tr();
        match ctl.outcome() {
            Some(Err(errors)) if errors.is_empty() => Some(tr.jsched_refused.to_string()),
            Some(Err(errors)) => Some(errors.iter().map(|e| reply_error(tr, e)).collect::<Vec<_>>().join(" \u{00b7} ")),
            _ => None,
        }
    };

    view! {
        <div class="absolute inset-0 bg-bg text-text flex flex-col overflow-hidden">
            // Header
            <div class="shrink-0 flex items-center gap-2 min-h-[48px] px-3 md:pl-4 md:pr-6 pb-1.5 \
                        pt-[max(0.375rem,env(safe-area-inset-top))] border-b border-border-base bg-bg-elev-1">
                <span class="inline-block w-5 h-5 shrink-0 text-accent-cyan" inner_html=tab_icon(Tab::Scheduler)></span>
                <span class="max-md:hidden min-w-0 truncate font-semibold text-text-blue-bright">{move || tr().tab_scheduler}</span>
                {super::mode_pills(mode, lang)}
                <span class=move || format!("{} ml-auto shrink-0", run_label(tr(), &run.get()).1)>
                    {move || run_label(tr(), &run.get()).0}
                </span>
            </div>

            // Run bar: why, the links the run needs, the sun.
            <div class="shrink-0 flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-1.5 md:pl-4 md:pr-6 \
                        border-b border-border-base bg-bg-elev-1 text-xs">
                <span class="flex-1 min-w-[50%] text-text-muted">{move || reason.get()}</span>
                <div class="flex items-center gap-1">
                    {link("kstars", |tr| tr.jsched_link_kstars)}
                    {link("online", |tr| tr.jsched_link_online)}
                    {link("guider", |tr| tr.jsched_link_guider)}
                </div>
                <span class="font-mono text-text-muted">{sun}</span>
            </div>

            // Body — one scrolling column on phones; jobs | alerts + log on md+.
            <div class="flex-1 min-h-0 overflow-y-auto [overscroll-behavior:contain] flex flex-col gap-3 p-3 \
                        md:pl-4 md:pr-6 md:overflow-hidden md:grid md:grid-cols-[minmax(0,1fr)_320px] \
                        lg:grid-cols-[minmax(0,1fr)_400px] md:grid-rows-[minmax(0,1fr)]">
                <JunosJobs plan=plan state=junos.state now=now site=site ctl=ctl lang=lang />
                <div class="flex flex-col gap-3 md:min-h-0">
                    <JunosAlerts state=junos.state ctl=ctl lang=lang />
                    <JunosLog log=junos.log lang=lang />
                </div>
            </div>

            // Footer: the last request's error, else the latest log line (md+);
            // the run's buttons.
            <div class=format!("{FOOTER} md:pl-4 md:pr-6")>
                {move || match outcome() {
                    Some(err) => view! {
                        <span class="flex-1 min-w-0 text-sm leading-snug text-state-err">{err}</span>
                    }.into_any(),
                    None => view! {
                        <span class="max-md:hidden flex-1 min-w-0 truncate font-mono text-xs text-text-muted">{latest}</span>
                    }.into_any(),
                }}
                {move || {
                    let tr = tr();
                    let r = run.get();
                    let stop = view! {
                        <button class="btn btn-danger h-11 px-5 font-semibold max-md:flex-1" on:click=on_stop>
                            {move || if stop_armed.get() { tr.jsched_btn_stop_confirm } else { tr.jsched_btn_stop }}
                        </button>
                    };
                    match r.as_str() {
                        "running" | "waiting" | "suspended" => view! {
                            <button class="btn btn-ghost h-11 px-4 max-md:flex-1"
                                    on:click=move |_| ctl.control("pause", None)>{tr.jsched_btn_pause}</button>
                            {stop}
                        }.into_any(),
                        "paused" => view! {
                            <button class="btn btn-primary h-11 px-4 max-md:flex-1"
                                    on:click=move |_| ctl.control("resume", None)>{tr.jsched_btn_resume}</button>
                            {stop}
                        }.into_any(),
                        "safe_parked" => stop.into_any(),
                        _ => view! {
                            <button class="btn btn-primary h-11 px-5 font-semibold max-md:flex-1"
                                    disabled=move || !can_start()
                                    title=move || if kstars_busy() { tr.jsched_kstars_busy } else { "" }
                                    on:click=move |_| ctl.control("start", None)>
                                {tr.jsched_btn_start}
                            </button>
                        }.into_any(),
                    }
                }}
            </div>
            <Show when=move || kstars_busy() && !run_active(&run.get())>
                <div class="shrink-0 px-3 pb-2 md:pl-4 md:pr-6 text-xs text-state-warn">{move || tr().jsched_kstars_busy}</div>
            </Show>
        </div>
    }
}
