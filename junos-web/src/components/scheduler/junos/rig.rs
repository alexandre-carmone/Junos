//! Junos mode: the rigs sheet. A rig is a KStars equipment profile with
//! what the scheduler needs to know about it — the camera, who guides, the
//! dust cap, whether darks need it closed, how long the cooler may take.
//! Saved with the whole plan; renaming a rig's profile renames it in the
//! jobs too.

use leptos::prelude::*;

use junos_sched::model::{Guider, Rig};

use crate::components::form::{CARD, CARD_TITLE, CHIP, FOOTER, LABEL, ROW, SELECT};
use crate::dom::event_target_value;
use crate::i18n::{t, Lang};
use crate::ws::{DeviceInfo, ProfileInfo};

use super::rows::{flag_row, num_row, text_row};
use super::{Ctl, Pending};

/// The Junos guider's fields, read with defaults while the rig is on Ekos.
fn junos_guider(r: &Rig) -> (u32, f64, bool, f64, u32, u32) {
    match &r.guider {
        Guider::Junos { dither_every, pixels, ra_only, settle } =>
            (*dither_every, *pixels, *ra_only, settle.pixels, settle.time, settle.timeout),
        Guider::Ekos => (1, 3.0, false, 1.5, 10, 60),
    }
}

/// Edit the Junos guider's fields (a no-op on Ekos).
fn with_junos(r: &mut Rig, f: impl FnOnce(&mut u32, &mut f64, &mut bool, &mut junos_sched::model::Settle)) {
    if let Guider::Junos { dither_every, pixels, ra_only, settle } = &mut r.guider {
        f(dither_every, pixels, ra_only, settle);
    }
}

#[component]
pub fn RigSheet(
    ctl: Ctl,
    /// KStars' equipment profiles, a rig's key.
    profiles: RwSignal<Vec<ProfileInfo>>,
    /// INDI devices, suggestions for the camera and the cap.
    devices: RwSignal<Vec<DeviceInfo>>,
    /// A rig's profile was renamed (old, new), once the server took it.
    on_rename: Callback<(String, String)>,
    on_close: Callback<()>,
    lang: RwSignal<Lang>,
) -> impl IntoView {
    let tr = move || t(lang.get());
    let rigs = Memo::new(move |_| ctl.plan().rigs);
    // The rig being edited, by index; `None` is a new one.
    let sel = RwSignal::new(None::<usize>);
    let draft = RwSignal::new(Rig::default());
    let pick = move |i: Option<usize>| {
        sel.set(i);
        draft.set(i.and_then(|i| rigs.with_untracked(|r| r.get(i).cloned())).unwrap_or_default());
    };
    // Open on the first rig, if any.
    pick(rigs.with_untracked(|r| (!r.is_empty()).then_some(0)));

    // The rename the save in flight makes, told once it is taken.
    let renamed = RwSignal::new(None::<(String, String)>);
    let pending = Pending::new(ctl, Callback::new(move |()| {
        if let Some(r) = renamed.get_untracked() {
            on_rename.run(r);
        }
        on_close.run(());
    }));
    let in_use = move || {
        let profile = sel.get().and_then(|i| rigs.with(|r| r.get(i).map(|r| r.profile.clone())));
        profile.is_some_and(|p| ctl.plan().jobs.iter().any(|j| j.rig == p))
    };
    let on_save = move |_| {
        let mut rig = draft.get_untracked();
        // Trimmed here, not while typing: a space typed last would vanish.
        rig.camera = rig.camera.trim().to_string();
        rig.cap = rig.cap.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
        let mut plan = ctl.plan_untracked();
        let mut rename = None;
        match sel.get_untracked().filter(|i| *i < plan.rigs.len()) {
            Some(i) => {
                let old = std::mem::replace(&mut plan.rigs[i], rig.clone()).profile;
                if old != rig.profile {
                    plan.jobs.iter_mut().filter(|j| j.rig == old).for_each(|j| j.rig = rig.profile.clone());
                    rename = Some((old, rig.profile.clone()));
                }
            }
            None => plan.rigs.push(rig),
        }
        let req = ctl.save(&plan);
        if req.is_some() {
            renamed.set(rename);
        }
        pending.track(req);
    };
    let on_delete = move |_| {
        let Some(i) = sel.get_untracked() else { return };
        let mut plan = ctl.plan_untracked();
        if i < plan.rigs.len() {
            plan.rigs.remove(i);
            let req = ctl.save(&plan);
            if req.is_some() {
                renamed.set(None);
            }
            pending.track(req);
        }
    };

    let profile_options = move || {
        let cur = draft.with(|d| d.profile.clone());
        let mut names: Vec<String> = profiles.with(|p| p.iter().map(|p| p.name.clone()).collect());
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
    let is_junos = move || draft.with(|d| matches!(d.guider, Guider::Junos { .. }));
    let guider_pill = move |junos: bool, label: fn(&'static crate::i18n::Translations) -> &'static str| view! {
        <button type="button"
                class=move || if is_junos() == junos { format!("{CHIP} btn--active") } else { CHIP.to_string() }
                on:click=move |_| draft.update(|d| if junos != matches!(d.guider, Guider::Junos { .. }) {
                    d.guider = if junos {
                        Guider::Junos { dither_every: 1, pixels: 3.0, ra_only: false, settle: Default::default() }
                    } else {
                        Guider::Ekos
                    };
                })>
            {move || label(tr())}
        </button>
    };
    let shutter = move || draft.with(|d| match d.camera_has_shutter {
        None => "ask",
        Some(true) => "yes",
        Some(false) => "no",
    });

    view! {
        <datalist id="jsched-devices">
            {move || devices.get().into_iter().map(|d| view! { <option value=d.name></option> }).collect::<Vec<_>>()}
        </datalist>
        <div class="flex-1 min-h-0 overflow-y-auto [overscroll-behavior:contain] p-3 flex flex-col gap-3">
            // The plan's rigs, and a new one.
            <div class="flex flex-wrap gap-1.5">
                {move || rigs.get().into_iter().enumerate().map(|(i, r)| view! {
                    <button type="button"
                            class=move || if sel.get() == Some(i) { format!("{CHIP} btn--active") } else { CHIP.to_string() }
                            on:click=move |_| pick(Some(i))>
                        {if r.profile.is_empty() { "\u{2014}".to_string() } else { r.profile.clone() }}
                    </button>
                }).collect::<Vec<_>>()}
                <button type="button"
                        class=move || if sel.get().is_none() { format!("{CHIP} btn--active") } else { CHIP.to_string() }
                        on:click=move |_| pick(None)>
                    {move || format!("+ {}", tr().jsched_rig_new)}
                </button>
            </div>
            <div class="grid gap-3 md:grid-cols-2 md:items-start">
                <div class=CARD>
                    <span class=CARD_TITLE>{move || tr().jsched_rig}</span>
                    <div class=ROW>
                        <span class=format!("{LABEL} flex-1")>{move || tr().jsched_rig_profile}</span>
                        <select class=SELECT on:change=move |ev| {
                            let v = event_target_value(&ev);
                            draft.update(|d| d.profile = v);
                        }>{profile_options}</select>
                    </div>
                    {text_row(draft, move || tr().jsched_rig_camera, "jsched-devices",
                              |d| d.camera.clone(), |d, v| d.camera = v)}
                    {text_row(draft, move || tr().jsched_rig_cap, "jsched-devices",
                              |d| d.cap.clone().unwrap_or_default(),
                              |d, v| d.cap = Some(v).filter(|v| !v.is_empty()))}
                    <div class=ROW>
                        <span class=format!("{LABEL} flex-1")>{move || tr().jsched_rig_shutter}</span>
                        <select class=SELECT on:change=move |ev| {
                            let v = event_target_value(&ev);
                            draft.update(|d| d.camera_has_shutter = match v.as_str() {
                                "yes" => Some(true),
                                "no" => Some(false),
                                _ => None,
                            });
                        }>
                            <option value="ask" prop:selected=move || shutter() == "ask">{move || tr().jsched_rig_shutter_ask}</option>
                            <option value="yes" prop:selected=move || shutter() == "yes">{move || tr().jsched_rig_shutter_yes}</option>
                            <option value="no" prop:selected=move || shutter() == "no">{move || tr().jsched_rig_shutter_no}</option>
                        </select>
                    </div>
                    {num_row(draft, move || tr().jsched_rig_cooler_timeout, "min",
                             |d| f64::from(d.cooler_timeout_min), |d, v| d.cooler_timeout_min = v.max(0.0) as u32)}
                </div>
                <div class=CARD>
                    <span class=CARD_TITLE>{move || tr().jsched_rig_guider}</span>
                    <div class="flex flex-wrap gap-1.5">
                        {guider_pill(false, |tr| tr.jsched_rig_guider_ekos)}
                        {guider_pill(true, |tr| tr.jsched_rig_guider_junos)}
                    </div>
                    <Show when=is_junos fallback=move || view! {
                        <span class="text-xs text-text-faint">{move || tr().jsched_rig_guider_ekos_hint}</span>
                    }>
                        {num_row(draft, move || tr().jsched_rig_dither_every, "",
                                 |d| f64::from(junos_guider(d).0), |d, v| with_junos(d, |n, _, _, _| *n = v.max(1.0) as u32))}
                        {num_row(draft, move || tr().jsched_rig_dither_px, "px",
                                 |d| junos_guider(d).1, |d, v| with_junos(d, |_, px, _, _| *px = v.max(0.0)))}
                        {flag_row(draft, move || tr().jsched_rig_ra_only,
                                  |d| junos_guider(d).2, |d, v| with_junos(d, |_, _, ra, _| *ra = v))}
                        {num_row(draft, move || tr().jsched_rig_settle_px, "px",
                                 |d| junos_guider(d).3, |d, v| with_junos(d, |_, _, _, s| s.pixels = v.max(0.0)))}
                        {num_row(draft, move || tr().jsched_rig_settle_time, "s",
                                 |d| f64::from(junos_guider(d).4), |d, v| with_junos(d, |_, _, _, s| s.time = v.max(0.0) as u32))}
                        {num_row(draft, move || tr().jsched_rig_settle_timeout, "s",
                                 |d| f64::from(junos_guider(d).5), |d, v| with_junos(d, |_, _, _, s| s.timeout = v.max(0.0) as u32))}
                    </Show>
                </div>
            </div>
        </div>
        <div class=FOOTER>
            <div class="flex-1 min-w-0 text-sm leading-snug text-state-err">{move || pending.error(tr())}</div>
            <Show when=move || sel.get().is_some()>
                <button type="button" class="btn btn-ghost h-11 shrink-0" disabled=in_use
                        title=move || if in_use() { tr().jsched_rig_in_use } else { "" }
                        on:click=on_delete>
                    {move || tr().sched_q_delete}
                </button>
            </Show>
            <button type="button" class="btn btn-primary h-11 px-5 shrink-0 font-semibold"
                    disabled=move || draft.with(|d| d.profile.is_empty())
                    on:click=on_save>
                {move || tr().profiles_save}
            </button>
        </div>
    }
}
