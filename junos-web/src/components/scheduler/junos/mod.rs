//! Scheduler tab, Junos mode: junos-server's own scheduler.
//!
//! Same shell as the KStars mode: a header (mode pills · run state), a run
//! bar (reason, links, sun), then the job cards beside the alerts and the
//! log — one scrolling column on phones, jobs | alerts + log from `md` — and
//! a pinned footer with Add job and the run's buttons. The job editor
//! (`job_editor.rs`, its steps and their policies in `steps.rs`), the rigs
//! (`rig.rs`), the plan's settings (`settings.rs`) and the calibration
//! library (`library.rs`, from its card above the alerts) open as sheets.
//!
//! Inbound (stickies the relay replays): `junos_sched_plan {plan}`,
//! `junos_sched_state`, `junos_sched_log {lines}`, `junos_sched_library`,
//! plus `junos_sched_reply {req, ok, errors, rev}`.
//! Outbound: `junos_sched_control {req, action, job?}`,
//! `junos_sched_library {req, action}` and
//! `junos_sched_plan_save {req, base_rev, plan}` — every edit (a job, a rig,
//! the settings, a reorder) sends the whole plan, built from
//! `junos_sched::model`, which the server echoes once saved.

use leptos::prelude::*;
use serde_json::{json, Value};

use junos_sched::model::{Guider, Plan};

use crate::compat::{CameraSnapshot, FilterWheelSnapshot, JunosSchedSignals, SiteSnapshot};
use crate::components::form::{sheet, FOOTER};
use crate::components::tab_wheel_icons::tab_icon;
use crate::i18n::{t, Lang, Translations};
use crate::ws::{DeviceInfo, ProfileInfo, SendCmd};
use crate::ws_helpers::{sched_cmd, sched_reply};
use crate::Tab;

mod activity;
mod frames;
mod job_editor;
mod jobs;
mod labels;
mod library;
mod rig;
mod rows;
mod settings;
mod steps;

use activity::{JunosAlerts, JunosLog};
use job_editor::{JobDraft, JobEditorSheet};
use jobs::JunosJobs;
use library::{LibraryCard, LibrarySheet};
use rig::RigSheet;
use settings::PlanSettingsSheet;
use steps::PolicySheet;
use labels::{reply_error, run_active, run_label};

/// A plan save unanswered after this no longer holds the next one back.
const SAVE_WAIT_MS: f64 = 10_000.0;

/// Sends the scheduler's requests and remembers the last one, whose reply
/// the footer shows.
#[derive(Clone, Copy)]
pub(super) struct Ctl {
    send: StoredValue<SendCmd>,
    junos: JunosSchedSignals,
    /// The last request's `req`.
    last: RwSignal<Option<String>>,
    /// The plan save waiting for its reply, and when it went.
    saving: RwSignal<Option<(String, f64)>>,
    /// The save in flight that held back the last one; cleared by the next
    /// request.
    blocked: RwSignal<Option<String>>,
}

impl Ctl {
    fn new(send: SendCmd, junos: JunosSchedSignals) -> Self {
        Self {
            send: StoredValue::new(send),
            junos,
            last: RwSignal::new(None),
            saving: RwSignal::new(None),
            blocked: RwSignal::new(None),
        }
    }

    fn request(&self, ty: &str, payload: Value) -> String {
        let req = self.send.with_value(|s| sched_cmd(s, ty, payload));
        self.last.set(Some(req.clone()));
        self.blocked.set(None);
        req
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

    /// The plan as the server last sent it, tracked.
    pub fn plan(&self) -> Plan {
        self.junos.plan.with(parse_plan)
    }

    /// The plan as the server last sent it; an empty one before that.
    pub fn plan_untracked(&self) -> Plan {
        self.junos.plan.with_untracked(parse_plan)
    }

    /// `junos_sched_plan_save` from the plan's own `rev`; returns the `req`.
    /// While an earlier save waits for its reply, nothing is sent and `None`
    /// comes back (`blocked` names that save): this one would build on the
    /// same revision and be refused (the server sends the new plan before
    /// the reply).
    pub fn save(&self, plan: &Plan) -> Option<String> {
        let now = js_sys::Date::now();
        if let Some((req, at)) = self.saving.get_untracked() {
            if now - at < SAVE_WAIT_MS && sched_reply(self.junos.replies, &req).is_none() {
                self.blocked.set(Some(req));
                return None;
            }
        }
        let value = serde_json::to_value(plan).unwrap_or(Value::Null);
        let req = self.request("junos_sched_plan_save", json!({ "base_rev": plan.rev, "plan": value }));
        self.saving.set(Some((req.clone(), now)));
        Some(req)
    }

    /// The save in flight that held one back, while it still waits.
    fn waiting(&self, blocked: Option<String>) -> bool {
        blocked.is_some_and(|req| sched_reply(self.junos.replies, &req).is_none())
    }

    /// The errors of `req`'s reply, once it has come and said no.
    fn refusal(&self, req: &str, tr: &'static Translations) -> Option<String> {
        let reply = sched_reply(self.junos.replies, req)?;
        if reply["ok"].as_bool() == Some(true) {
            return None;
        }
        let errors = reply["errors"].as_array().cloned().unwrap_or_default();
        Some(if errors.is_empty() {
            tr.jsched_refused.to_string()
        } else {
            errors.iter().map(|e| reply_error(tr, e)).collect::<Vec<_>>().join(" \u{00b7} ")
        })
    }
}

/// A sheet's save: its `req`, the reply's errors, and `on_ok` once the server
/// took it — this sheet's own request, never another one's.
#[derive(Clone, Copy)]
pub(super) struct Pending {
    ctl: Ctl,
    req: RwSignal<Option<String>>,
    /// Another save in flight held this one back: "try again" while it waits.
    blocked: RwSignal<Option<String>>,
}

impl Pending {
    pub fn new(ctl: Ctl, on_ok: Callback<()>) -> Self {
        let req = RwSignal::new(None::<String>);
        Effect::new(move |_| {
            let Some(r) = req.get() else { return };
            let ok = sched_reply(ctl.junos.replies, &r).is_some_and(|v| v["ok"].as_bool() == Some(true));
            if ok {
                req.set(None);
                on_ok.run(());
            }
        });
        Self { ctl, req, blocked: RwSignal::new(None) }
    }

    /// The request just sent; `None` (a save held back) leaves the one
    /// tracked before, if any.
    pub fn track(&self, req: Option<String>) {
        match req {
            Some(r) => {
                self.req.set(Some(r));
                self.blocked.set(None);
            }
            None => self.blocked.set(self.ctl.blocked.get_untracked()),
        }
    }

    pub fn error(&self, tr: &'static Translations) -> Option<String> {
        if self.ctl.waiting(self.blocked.get()) {
            return Some(tr.jsched_save_busy.to_string());
        }
        self.req.with(|r| r.as_deref().and_then(|r| self.ctl.refusal(r, tr)))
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
    #[prop(into)] camera: Signal<CameraSnapshot>,
    #[prop(into)] filter_wheel: Signal<FilterWheelSnapshot>,
    /// Ekos' Capture settings — a new job's limits start from them.
    #[prop(into)] capture_settings: Signal<Value>,
    /// KStars' equipment profiles (a rig's key) and the running one (a new
    /// job's rig).
    profiles: RwSignal<Vec<ProfileInfo>>,
    #[prop(into)] running_profile: Signal<Option<String>>,
    devices: RwSignal<Vec<DeviceInfo>>,
    /// The Sky's "Add to Scheduler" (name, J2000 RA / Dec in degrees), which
    /// opens a new job on that target.
    prefill: RwSignal<Option<(String, f64, f64)>>,
    /// KStars | Junos.
    mode: RwSignal<String>,
    #[prop(into)] send: SendCmd,
    lang: RwSignal<Lang>,
) -> impl IntoView {
    let tr = move || t(lang.get());
    let ctl = Ctl::new(send, junos);

    // ── Sheets ──────────────────────────────────────────────────────────────
    let draft = JobDraft::new();
    let editor_open = RwSignal::new(false);
    let rigs_open = RwSignal::new(false);
    let settings_open = RwSignal::new(false);
    let library_open = RwSignal::new(false);
    let policy_open = RwSignal::new(None::<usize>);
    // A new job runs on the running profile's rig, else the first one.
    let new_job = move |target: Option<(String, f64, f64)>| {
        let rigs = ctl.plan_untracked().rigs;
        let running = running_profile.get_untracked();
        let rig = rigs.iter().find(|r| Some(&r.profile) == running.as_ref()).or(rigs.first())
            .map(|r| r.profile.clone()).unwrap_or_default();
        draft.start_new(rig, target);
        policy_open.set(None);
        editor_open.set(true);
    };
    let on_edit = Callback::new(move |i: usize| {
        if let Some(job) = ctl.plan_untracked().jobs.get(i) {
            camera.with_untracked(|cam| draft.start_edit(job, cam));
            policy_open.set(None);
            editor_open.set(true);
        }
    });
    Effect::new(move |_| {
        if let Some(target) = prefill.get() {
            prefill.set(None);
            new_job(Some(target));
        }
    });

    let plan = Memo::new(move |_| junos.plan.with(parse_plan));
    let run = Memo::new(move |_| junos.state.with(|s| s["run"].as_str().unwrap_or("idle").to_string()));
    let reason = Memo::new(move |_| {
        let tr = tr();
        junos.state.with(|s| labels::run_reason(tr, s))
    });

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
    // The last request's refusal, or a card's edit held back by a save in
    // flight, while no sheet shows its own.
    let outcome = move || {
        let open = editor_open.get() || rigs_open.get() || settings_open.get() || library_open.get();
        if open {
            return None;
        }
        if ctl.waiting(ctl.blocked.get()) {
            return Some(tr().jsched_save_busy.to_string());
        }
        ctl.last.get().and_then(|req| ctl.refusal(&req, tr()))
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
                <button class="btn-icon shrink-0 text-text-muted" title=move || tr().jsched_rigs
                        on:click=move |_| rigs_open.set(true)>
                    <span class="inline-block w-5 h-5" inner_html=tab_icon(Tab::Devices)></span>
                </button>
                <button class="btn-icon shrink-0 text-text-muted" title=move || tr().sched_settings_btn
                        on:click=move |_| settings_open.set(true)>
                    <span class="inline-block w-5 h-5" inner_html=tab_icon(Tab::Profiles)></span>
                </button>
            </div>

            // Run bar: why, the links the run needs, the sun.
            <div class="shrink-0 flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-1.5 md:pl-4 md:pr-6 \
                        border-b border-border-base bg-bg-elev-1 text-xs">
                <span class="flex-1 min-w-[50%] text-text-muted">{move || reason.get()}</span>
                <div class="flex items-center gap-1">
                    {link("kstars", |tr| tr.jsched_link_kstars)}
                    {link("online", |tr| tr.jsched_link_online)}
                    // junos-guider's link matters only to a rig it guides.
                    <Show when=move || plan.with(|p| p.rigs.iter().any(|r| matches!(r.guider, Guider::Junos { .. })))>
                        {link("guider", |tr| tr.jsched_link_guider)}
                    </Show>
                </div>
                <span class="font-mono text-text-muted">{sun}</span>
            </div>

            // Body — one scrolling column on phones; jobs | alerts + log on md+.
            <div class="flex-1 min-h-0 overflow-y-auto [overscroll-behavior:contain] flex flex-col gap-3 p-3 \
                        md:pl-4 md:pr-6 md:overflow-hidden md:grid md:grid-cols-[minmax(0,1fr)_320px] \
                        lg:grid-cols-[minmax(0,1fr)_400px] md:grid-rows-[minmax(0,1fr)]">
                <JunosJobs plan=plan state=junos.state now=now site=site ctl=ctl on_edit=on_edit lang=lang />
                <div class="flex flex-col gap-3 md:min-h-0">
                    <LibraryCard library=junos.library on_open=Callback::new(move |()| library_open.set(true)) lang=lang />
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
                <button class="btn btn-ghost h-11 px-4 max-md:flex-1" on:click=move |_| new_job(None)>
                    {move || format!("+ {}", tr().sched_add_job_btn)}
                </button>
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

            // Later sheets sit over earlier ones: the rigs and a step's policy
            // open from the job editor.
            <Show when=move || editor_open.get()>
                {sheet(move || if draft.orig.with(Option::is_some) { tr().jsched_edit_job } else { tr().sched_add_job_btn },
                       move || editor_open.set(false), view! {
                    <JobEditorSheet draft=draft ctl=ctl site=site camera=camera filter_wheel=filter_wheel
                                    capture_settings=capture_settings policy_open=policy_open
                                    on_rigs=Callback::new(move |()| rigs_open.set(true))
                                    on_close=Callback::new(move |()| editor_open.set(false)) lang=lang />
                })}
            </Show>
            <Show when=move || rigs_open.get()>
                {sheet(move || tr().jsched_rigs, move || rigs_open.set(false), view! {
                    // A rename reaches the job being edited too.
                    <RigSheet ctl=ctl profiles=profiles devices=devices
                              on_rename=Callback::new(move |(old, new): (String, String)| {
                                  draft.job.update(|j| if j.rig == old { j.rig = new });
                              })
                              on_close=Callback::new(move |()| rigs_open.set(false)) lang=lang />
                })}
            </Show>
            <Show when=move || settings_open.get()>
                {sheet(move || tr().jsched_settings, move || settings_open.set(false), view! {
                    <PlanSettingsSheet ctl=ctl on_close=Callback::new(move |()| settings_open.set(false)) lang=lang />
                })}
            </Show>
            <Show when=move || library_open.get()>
                {sheet(move || tr().jsched_set_library, move || library_open.set(false), view! {
                    <LibrarySheet library=junos.library ctl=ctl
                                  on_close=Callback::new(move |()| library_open.set(false)) lang=lang />
                })}
            </Show>
            {move || policy_open.get().filter(|_| editor_open.get()).map(|idx| {
                sheet(move || tr().jsched_policy, move || policy_open.set(None), view! {
                    <PolicySheet steps=draft.steps edited=draft.steps_edited idx=idx
                                 on_close=Callback::new(move |()| policy_open.set(None)) lang=lang />
                })
            })}
        </div>
    }
}
