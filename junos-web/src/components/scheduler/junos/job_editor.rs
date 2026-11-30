//! Junos mode: the job editor sheet — a light job (a target, its altitude
//! tonight, its constraints) or a calibration one, its frames through the
//! shared sequence editor, each row's cooler target and flat source, and its
//! ordered steps. The plan's own `validate` runs on every edit; Save sends
//! the whole plan (`junos_sched_plan_save`) and closes once the server took
//! it.

use leptos::either::Either;
use leptos::prelude::*;

use junos_sched::model::{
    default_steps, is_safe_slug, validate, Frame, Job, JobKind, Level, Plan, Step, Target,
};

use crate::compat::{CameraSnapshot, FilterWheelSnapshot, SiteSnapshot};
use crate::components::coord_input::{degrees_to_dms_string, hours_to_hms_string};
use crate::components::form::{CARD, CARD_TITLE, CHECK, CHIP, FOOTER, LABEL, ROW, SELECT};
use crate::components::sequence_editor::{SeqEnd, SeqFrame, SeqLimits, SequenceEditor};
use crate::dom::{event_target_checked, event_target_value};
use crate::i18n::{t, Lang, Translations};

use super::super::altitude::{altitude_chart, Night, Track};
use super::super::labels::sanitize_name;
use super::super::view_add_job::{target_card, target_deg};
use super::frames::{from_frame, row_kind, to_frame, RowOptions};
use super::labels::issue_text;
use super::rows::{fmt_num, opt_num_row, opt_time_row};
use super::steps::StepList;
use super::{Ctl, Pending};

/// The job being edited. Owned by the Junos view, so it survives closing
/// the sheet.
#[derive(Clone, Copy)]
pub struct JobDraft {
    /// The edited job's id in the plan; `None` for a new one.
    pub orig: RwSignal<Option<String>>,
    /// Edited in place: id, enabled, rig, kind, constraints.
    pub job: RwSignal<Job>,
    /// A light job, with a target; else a calibration one.
    pub light: RwSignal<bool>,
    /// The job's name, and its target's.
    pub name: RwSignal<String>,
    pub ra: RwSignal<String>,
    pub dec: RwSignal<String>,
    pub pa: RwSignal<String>,
    /// The target's exact J2000 degrees, with the `ra` / `dec` text they
    /// show as: kept while that text is untouched, since the fields hold
    /// whole seconds and an edit of anything else must not move the target.
    pub exact: RwSignal<Option<(String, String, f64, f64)>>,
    pub found: RwSignal<Option<Option<String>>>,
    pub frames: RwSignal<Vec<SeqFrame>>,
    pub fits_dir: RwSignal<String>,
    pub limits: RwSignal<SeqLimits>,
    /// The sequence editor's panel / cap action, unused here (hidden).
    pub end: RwSignal<SeqEnd>,
    pub steps: RwSignal<Vec<Step>>,
    /// Until the steps are edited they follow `default_steps` of the frames.
    pub steps_edited: RwSignal<bool>,
    /// A new job's id follows its name until edited.
    pub id_edited: RwSignal<bool>,
}

/// A slug of `name` no other job uses: `[A-Za-z0-9_-]`, 64 at most.
fn unique_slug(name: &str, plan: &Plan) -> String {
    let base: String = sanitize_name(name.trim())
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(56)
        .collect();
    let base = if base.is_empty() { "job".to_string() } else { base };
    let taken = |id: &str| plan.jobs.iter().any(|j| j.id == id);
    (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") })
        .find(|id| !taken(id))
        .unwrap_or(base)
}

impl JobDraft {
    pub fn new() -> Self {
        Self {
            orig: RwSignal::new(None),
            job: RwSignal::new(Job::default()),
            light: RwSignal::new(true),
            name: RwSignal::new(String::new()),
            ra: RwSignal::new(String::new()),
            dec: RwSignal::new(String::new()),
            pa: RwSignal::new(String::new()),
            exact: RwSignal::new(None),
            found: RwSignal::new(None),
            frames: RwSignal::new(vec![SeqFrame::default()]),
            fits_dir: RwSignal::new(String::new()),
            limits: RwSignal::new(SeqLimits::default()),
            end: RwSignal::new(SeqEnd::default()),
            steps: RwSignal::new(Vec::new()),
            steps_edited: RwSignal::new(false),
            id_edited: RwSignal::new(false),
        }
    }

    /// A new light job on `rig`, on a target when one is given (name, J2000
    /// degrees).
    pub fn start_new(&self, rig: String, target: Option<(String, f64, f64)>) {
        self.orig.set(None);
        self.job.set(Job { rig, ..Job::default() });
        self.light.set(true);
        let (name, exact) = match target {
            Some((name, ra, dec)) => (name, Some((ra, dec))),
            None => Default::default(),
        };
        self.name.set(name);
        self.set_target(exact);
        self.pa.set(String::new());
        self.found.set(None);
        self.frames.set(vec![SeqFrame::default()]);
        // Empty: the sequence editor fills in the captures folder.
        self.fits_dir.set(String::new());
        self.limits.set(SeqLimits::default());
        self.steps_edited.set(false);
        self.id_edited.set(false);
    }

    pub fn start_edit(&self, job: &Job, camera: &CameraSnapshot) {
        self.orig.set(Some(job.id.clone()));
        self.job.set(job.clone());
        self.light.set(job.target.is_some());
        self.name.set(job.name.clone());
        self.set_target(job.target.as_ref().map(|t| (t.ra_h * 15.0, t.dec_deg)));
        self.pa.set(job.target.as_ref().and_then(|t| t.pa_deg).map(fmt_num).unwrap_or_default());
        self.found.set(None);
        self.frames.set(job.frames.iter().map(|f| from_frame(f, camera)).collect());
        self.fits_dir.set(job.fits_dir.clone());
        self.limits.set(SeqLimits::from_esq_head(&job.head));
        self.steps.set(job.steps.clone());
        self.steps_edited.set(true);
        self.id_edited.set(true);
    }

    /// Show the target (J2000 degrees), or none.
    fn set_target(&self, target: Option<(f64, f64)>) {
        let text = target.map(|(ra, dec)| (hours_to_hms_string(ra / 15.0), degrees_to_dms_string(dec), ra, dec));
        self.ra.set(text.as_ref().map(|t| t.0.clone()).unwrap_or_default());
        self.dec.set(text.as_ref().map(|t| t.1.clone()).unwrap_or_default());
        self.exact.set(text);
    }

    /// The target as J2000 degrees: the exact one while its text is as
    /// shown, else what the fields say.
    fn target(&self) -> Option<(f64, f64)> {
        let (ra, dec) = (self.ra.get(), self.dec.get());
        match self.exact.get() {
            Some((r, d, ra_deg, dec_deg)) if r == ra && d == dec => Some((ra_deg, dec_deg)),
            _ => target_deg(&ra, &dec),
        }
    }

    /// The id the job will be saved under.
    fn id(&self, plan: &Plan) -> String {
        if self.orig.with(Option::is_none) && !self.id_edited.get() {
            self.name.with(|n| unique_slug(n, plan))
        } else {
            self.job.with(|j| j.id.clone())
        }
    }

    /// The job as the plan will hold it, or what is in the way (frames and
    /// coordinates the model can't hold; the rest is `validate`'s).
    fn build(&self, tr: &'static Translations, camera: &CameraSnapshot, root: &str, plan: &Plan) -> Result<Job, &'static str> {
        let name = self.name.with(|n| n.trim().to_string());
        if name.is_empty() {
            return Err(tr.sched_err_name);
        }
        let target = if self.light.get() {
            let (ra, dec) = self.target().ok_or(tr.sched_err_ra)?;
            let pa = self.pa.with(|p| p.trim().parse::<f64>().ok());
            Some(Target { name: name.clone(), ra_h: ra / 15.0, dec_deg: dec, pa_deg: pa })
        } else {
            None
        };
        let mut frames: Vec<Frame> = self.frames.with(|fs| fs.iter().map(|f| to_frame(f, camera)).collect::<Option<_>>())
            .ok_or(tr.seq_err_values)?;
        // Without the camera's ISO list (no INDI `CCD_ISO` yet) the editor
        // shows no ISO: a row keeps the one it had, or its counts would go
        // with an edit of something else.
        if camera.iso_options.is_empty() {
            let old = self.orig.with(|o| {
                o.as_ref().and_then(|id| plan.jobs.iter().find(|j| j.id == *id)).map(|j| j.frames.clone())
            }).unwrap_or_default();
            let bare = |f: &Frame| Frame { iso_index: None, count: 0, ..f.clone() };
            for f in frames.iter_mut().filter(|f| f.iso_index.is_none()) {
                f.iso_index = old.iter().find(|o| bare(o) == bare(f)).and_then(|o| o.iso_index);
            }
        }
        if !self.limits.with(SeqLimits::is_valid) {
            return Err(tr.seq_err_limits);
        }
        let id = self.id(plan);
        // A new job saves under `<captures>/<id>` unless another folder was typed.
        let dir = self.fits_dir.with(|d| d.trim().trim_end_matches('/').to_string());
        let root = root.trim_end_matches('/');
        let fits_dir = if self.orig.with(Option::is_none) && (dir.is_empty() || dir == root) && !root.is_empty() {
            format!("{root}/{id}")
        } else {
            dir
        };
        Ok(Job {
            id,
            name,
            target,
            steps: self.steps.get(),
            head: self.limits.with(SeqLimits::esq_head),
            frames,
            fits_dir,
            ..self.job.get()
        })
    }
}

/// The plan with `job` in place of the edited one (or added).
fn with_job(mut plan: Plan, orig: Option<&str>, job: Job) -> Plan {
    match orig.and_then(|id| plan.jobs.iter().position(|j| j.id == id)) {
        Some(i) => plan.jobs[i] = job,
        None => plan.jobs.push(job),
    }
    plan
}

#[component]
pub fn JobEditorSheet(
    draft: JobDraft,
    ctl: Ctl,
    #[prop(into)] site: Signal<SiteSnapshot>,
    #[prop(into)] camera: Signal<CameraSnapshot>,
    #[prop(into)] filter_wheel: Signal<FilterWheelSnapshot>,
    #[prop(into)] capture_settings: Signal<serde_json::Value>,
    /// The step whose policy sheet is open (drawn over this one).
    policy_open: RwSignal<Option<usize>>,
    on_rigs: Callback<()>,
    on_close: Callback<()>,
    lang: RwSignal<Lang>,
) -> impl IntoView {
    let tr = move || t(lang.get());
    let d = draft;
    let plan = Memo::new(move |_| ctl.plan());
    let capture_root = use_context::<crate::CaptureDirCtx>().map(|c| c.0);
    let root = move || capture_root.map(|c| c.get()).unwrap_or_default();

    // The steps follow the frames until edited: light rows track, align,
    // focus and guide first.
    Effect::new(move |_| {
        let kinds: Vec<Frame> = d.frames.with(|fs| fs.iter().map(|f| Frame { kind: row_kind(f), ..Frame::default() }).collect());
        if !d.steps_edited.get_untracked() {
            d.steps.set(default_steps(&kinds));
        }
    });
    let on_defaults = Callback::new(move |()| {
        let kinds: Vec<Frame> = d.frames.with_untracked(|fs| fs.iter().map(|f| Frame { kind: row_kind(f), ..Frame::default() }).collect());
        d.steps.set(default_steps(&kinds));
        d.steps_edited.set(false);
    });

    let built = Memo::new(move |_| {
        let tr = tr();
        plan.with(|p| camera.with(|cam| d.build(tr, cam, &root(), p)))
    });
    // `validate` on the plan with this job in it: this job's issues.
    let issues = Memo::new(move |_| {
        let Ok(job) = built.get() else { return Vec::new() };
        let id = job.id.clone();
        let p = with_job(plan.get(), d.orig.get().as_deref(), job);
        validate(&p).into_iter().filter(|i| i.job.as_deref() == Some(id.as_str())).collect::<Vec<_>>()
    });
    let blocked = move || built.with(Result::is_err) || issues.with(|is| is.iter().any(|i| i.level == Level::Error));

    let pending = Pending::new(ctl, on_close);
    let on_save = move |_| {
        let Ok(job) = built.get_untracked() else { return };
        let p = with_job(ctl.plan_untracked(), d.orig.get_untracked().as_deref(), job);
        pending.track(ctl.save(&p));
    };
    let delete_armed = RwSignal::new(false);
    let on_delete = move |_| {
        if !delete_armed.get_untracked() {
            delete_armed.set(true);
            return;
        }
        let Some(id) = d.orig.get_untracked() else { return };
        let mut p = ctl.plan_untracked();
        p.jobs.retain(|j| j.id != id);
        pending.track(ctl.save(&p));
    };

    let kind_pill = move |light: bool, label: fn(&'static Translations) -> &'static str| view! {
        <button type="button"
                class=move || if d.light.get() == light { format!("{CHIP} btn--active") } else { CHIP.to_string() }
                on:click=move |_| d.light.set(light)>
            {move || label(tr())}
        </button>
    };
    let rig_options = move || {
        let cur = d.job.with(|j| j.rig.clone());
        let mut names: Vec<String> = plan.with(|p| p.rigs.iter().map(|r| r.profile.clone()).collect());
        if !cur.is_empty() && !names.contains(&cur) {
            names.insert(0, cur.clone());
        }
        let none = view! { <option value="" prop:selected=cur.is_empty()>"\u{2014}"</option> };
        let rest = names.into_iter().map(|n| {
            let selected = n == cur;
            let label = n.clone();
            view! { <option value=n prop:selected=selected>{label}</option> }
        }).collect::<Vec<_>>();
        view! { {none}{rest} }
    };
    let shown_id = Memo::new(move |_| plan.with(|p| d.id(p)));
    // The edited job is the one the run is on.
    let is_active = move || d.orig.with(|o| {
        o.as_deref().is_some_and(|id| ctl.junos.state.with(|s| s["active"]["job"].as_str() == Some(id)))
    });

    // Tonight's altitude, the minimum altitude and the horizon on it.
    let horizon = use_context::<crate::HorizonCtx>().map(|c| c.0);
    let chart = move || {
        let (ra, dec) = d.target()?;
        let site = site.get();
        let (min_alt, use_mask) = d.job.with(|j| (j.constraints.min_alt, j.constraints.horizon));
        let mask = horizon.map(|h| h.get()).filter(|m| use_mask && m.is_active());
        let track = Track { ra_deg: ra, dec_deg: dec, window: None, label: None };
        Some(altitude_chart(Night::tonight(&site), site, vec![track], min_alt, mask, tr()))
    };

    view! {
        <div class="flex-1 min-h-0 overflow-y-auto [overscroll-behavior:contain] p-3">
            <div class="grid gap-3 md:grid-cols-2 md:items-start">
                <div class="min-w-0 flex flex-col gap-3">
                    // What the job is, and which rig runs it.
                    <div class=CARD>
                        <div class="flex flex-wrap gap-1.5">
                            {kind_pill(true, |tr| tr.jsched_job_light)}
                            {kind_pill(false, |tr| tr.jsched_calibration)}
                        </div>
                        <Show when=move || !d.light.get()>
                            <div class=ROW>
                                <span class=format!("{LABEL} flex-1")>{move || tr().jsched_job_name}</span>
                                <input type="text" class=SELECT
                                       prop:value=move || d.name.get()
                                       on:input=move |ev| d.name.set(event_target_value(&ev)) />
                            </div>
                        </Show>
                        <div class=ROW>
                            <span class=format!("{LABEL} flex-1")>{move || tr().jsched_job_id}</span>
                            <input type="text" autocomplete="off" class=move || {
                                       if is_safe_slug(&shown_id.get()) { format!("{SELECT} font-mono") }
                                       else { format!("{SELECT} font-mono !border-state-err") }
                                   }
                                   prop:disabled=move || d.orig.with(Option::is_some)
                                   prop:value=move || shown_id.get()
                                   on:input=move |ev| {
                                       let v = event_target_value(&ev);
                                       d.job.update(|j| j.id = v);
                                       d.id_edited.set(true);
                                   } />
                        </div>
                        <div class=ROW>
                            <span class=format!("{LABEL} flex-1")>{move || tr().jsched_rig}</span>
                            <select class="input input--sm min-w-0 flex-1 max-w-[160px] max-md:h-9" on:change=move |ev| {
                                let v = event_target_value(&ev);
                                d.job.update(|j| j.rig = v);
                            }>{rig_options}</select>
                            <button type="button" class="btn btn-ghost btn--sm shrink-0" on:click=move |_| on_rigs.run(())>
                                {move || tr().jsched_rigs}
                            </button>
                        </div>
                        <label class="flex items-center gap-3 min-h-[44px] md:min-h-9 cursor-pointer">
                            <input type="checkbox" class=CHECK
                                   prop:checked=move || d.job.with(|j| j.enabled)
                                   on:change=move |ev| {
                                       let on = event_target_checked(&ev);
                                       d.job.update(|j| j.enabled = on);
                                   } />
                            <span class=LABEL>{move || tr().jsched_enabled}</span>
                        </label>
                        <Show when=is_active>
                            <span class="text-xs text-text-faint">{move || tr().jsched_enabled_active_hint}</span>
                        </Show>
                    </div>

                    <Show when=move || d.light.get()>
                        {target_card(d.name, d.ra, d.dec, d.pa, d.found, lang)}
                        <div class=CARD>
                            <span class=CARD_TITLE>{move || tr().sched_alt_title}</span>
                            {move || match chart() {
                                Some(c) => Either::Left(c),
                                None => Either::Right(view! {
                                    <span class="text-sm text-text-faint">{tr().sched_alt_hint}</span>
                                }),
                            }}
                        </div>
                    </Show>

                    // When the job may run.
                    <div class=CARD>
                        <span class=CARD_TITLE>{move || tr().sched_constraints_legend}</span>
                        <Show when=move || d.light.get()>
                            {opt_num_row(d.job, move || tr().sched_min_alt, "\u{00b0}", 30.0,
                                         |j: &Job| j.constraints.min_alt, |j, v| j.constraints.min_alt = v)}
                            {opt_num_row(d.job, move || tr().sched_moon_sep, "\u{00b0}", 30.0,
                                         |j: &Job| j.constraints.moon_sep, |j, v| j.constraints.moon_sep = v)}
                            <div class="flex flex-wrap gap-1.5 py-1">
                                <button type="button"
                                        class=move || if d.job.with(|j| j.constraints.horizon) { format!("{CHIP} btn--active") } else { CHIP.to_string() }
                                        on:click=move |_| d.job.update(|j| j.constraints.horizon = !j.constraints.horizon)>
                                    {move || tr().sched_horizon}
                                </button>
                                <button type="button" title=move || tr().jsched_dark_hint
                                        class=move || if d.job.with(|j| j.constraints.dark) { format!("{CHIP} btn--active") } else { CHIP.to_string() }
                                        on:click=move |_| d.job.update(|j| j.constraints.dark = !j.constraints.dark)>
                                    {move || tr().jsched_dark}
                                </button>
                            </div>
                        </Show>
                        {opt_time_row(d.job, move || tr().jsched_start_after,
                                      |j: &Job| j.constraints.start_after, |j, v| j.constraints.start_after = v)}
                        {opt_time_row(d.job, move || tr().jsched_end_before,
                                      |j: &Job| j.constraints.end_before, |j, v| j.constraints.end_before = v)}
                    </div>
                </div>

                <div class="min-w-0 flex flex-col gap-3">
                    <StepList steps=d.steps edited=d.steps_edited policy_open=policy_open
                              on_defaults=on_defaults lang=lang />
                    // A Library job's rows are made when it starts, from what
                    // the library lacks: nothing to edit here.
                    <Show when=move || d.job.with(|j| j.kind != JobKind::Library) fallback=move || view! {
                        <div class=CARD>
                            <span class=CARD_TITLE>{move || tr().sched_seq_label}</span>
                            <span class="text-sm text-text-faint">{move || tr().jsched_library_rows_hint}</span>
                        </div>
                    }>
                        <div class=CARD>
                            <span class=CARD_TITLE>{move || tr().sched_seq_label}</span>
                            <SequenceEditor frames=d.frames fits_dir=d.fits_dir limits=d.limits end=d.end
                                            capture_settings=capture_settings camera=camera filter_wheel=filter_wheel
                                            no_end=true />
                        </div>
                        <RowOptions frames=d.frames lang=lang />
                    </Show>
                </div>
            </div>
        </div>
        <div class=format!("{FOOTER} flex-wrap")>
            // What stands in the way, then the plan's own findings.
            <div class="flex-1 min-w-[50%] flex flex-col text-sm leading-snug">
                {move || built.get().err().map(|e| view! { <span class="text-state-err">{e}</span> })}
                {move || {
                    let tr = tr();
                    issues.get().into_iter().map(|i| {
                        let cls = if i.level == Level::Error { "text-state-err" } else { "text-state-warn" };
                        view! { <span class=cls>{issue_text(tr, i.code, &i.text)}</span> }
                    }).collect::<Vec<_>>()
                }}
                {move || pending.error(tr()).map(|e| view! { <span class="text-state-err">{e}</span> })}
            </div>
            <Show when=move || d.orig.with(Option::is_some)>
                <button type="button" class="btn btn-danger h-11 shrink-0" on:click=on_delete>
                    {move || if delete_armed.get() { tr().jsched_delete_confirm } else { tr().sched_q_delete }}
                </button>
            </Show>
            <button type="button" class="btn btn-primary h-11 px-5 shrink-0 font-semibold"
                    disabled=blocked on:click=on_save>
                {move || tr().profiles_save}
            </button>
        </div>
    }
}
