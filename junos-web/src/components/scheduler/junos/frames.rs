//! Junos mode: the sequence editor's rows as the plan's frames and back,
//! and the card for what the editor doesn't show — each row's cooler
//! target and each flat's light source.

use leptos::prelude::*;

use junos_sched::model::{Flat, FlatSource, Frame, FrameKind};

use crate::compat::CameraSnapshot;
use crate::components::form::{CARD, CARD_TITLE, CHIP, LABEL, NUM, ROW};
use crate::components::sequence_editor::SeqFrame;
use crate::dom::event_target_value;
use crate::i18n::{t, Lang};

use super::labels::frame_kind_label;
use super::rows::fmt_num;

fn kind_of(frame_type: &str) -> Option<FrameKind> {
    match frame_type {
        "Light" => Some(FrameKind::Light),
        "Dark" => Some(FrameKind::Dark),
        "Bias" => Some(FrameKind::Bias),
        "Flat" => Some(FrameKind::Flat),
        _ => None,
    }
}

/// The row's frame kind, `Light` for one the plan has no kind for.
pub fn row_kind(f: &SeqFrame) -> FrameKind {
    kind_of(&f.frame_type).unwrap_or_default()
}

/// The cooler target: `Ok(None)` when empty.
fn temp_value(s: &str) -> Result<Option<f64>, ()> {
    match s.trim() {
        "" => Ok(None),
        v => v.parse::<f64>().ok().filter(|t| t.is_finite()).map(Some).ok_or(()),
    }
}

/// One editor row as a plan frame; `None` while a value is unusable.
/// An empty format or encoding keeps the camera's; the ISO is its index in
/// the camera's list (as `build_esq_xml` writes it).
pub fn to_frame(f: &SeqFrame, camera: &CameraSnapshot) -> Option<Frame> {
    if !f.is_valid() {
        return None;
    }
    let kind = kind_of(&f.frame_type)?;
    Some(Frame {
        kind,
        filter: Some(f.filter.trim().to_string()).filter(|v| !v.is_empty()),
        exposure: f.exposure_secs()?,
        count: f.count_n()?,
        bin: (SeqFrame::bin_n(&f.bin_x).ok()?, SeqFrame::bin_n(&f.bin_y).ok()?),
        gain: f.gain_value().ok()?,
        offset: f.offset_value().ok()?,
        temp: temp_value(&f.temp).ok()?,
        iso_index: camera.iso_options.iter().position(|o| *o == f.iso).map(|i| i as u32),
        format: Some(f.format.trim().to_string()).filter(|v| !v.is_empty()),
        encoding: match f.encoding.trim() {
            "" => "FITS".to_string(),
            e => e.to_string(),
        },
        delay_s: f.delay_secs().ok()?,
        flat: (kind == FrameKind::Flat).then(|| {
            let (adu, tol) = f.flat_adu_target().unwrap_or((0.0, f.flat_tolerance.trim().parse().unwrap_or(1000.0)));
            Flat { source: f.flat_source.clone(), adu, tol }
        }),
    })
}

/// A plan frame as an editor row.
pub fn from_frame(f: &Frame, camera: &CameraSnapshot) -> SeqFrame {
    let d = SeqFrame::default();
    let flat = f.flat.clone().unwrap_or_default();
    SeqFrame {
        frame_type: frame_kind_label(f.kind).to_string(),
        filter: f.filter.clone().unwrap_or_default(),
        exposure: fmt_num(f.exposure),
        count: f.count.to_string(),
        delay: f.delay_s.to_string(),
        bin_x: f.bin.0.to_string(),
        bin_y: f.bin.1.to_string(),
        gain: f.gain.map(fmt_num).unwrap_or_default(),
        offset: f.offset.map(fmt_num).unwrap_or_default(),
        iso: f.iso_index.and_then(|i| camera.iso_options.get(i as usize).cloned()).unwrap_or_default(),
        format: f.format.clone().unwrap_or_default(),
        encoding: f.encoding.clone(),
        flat_adu_mode: flat.adu > 0.0,
        flat_adu: if flat.adu > 0.0 { fmt_num(flat.adu) } else { d.flat_adu.clone() },
        flat_tolerance: fmt_num(flat.tol),
        temp: f.temp.map(fmt_num).unwrap_or_default(),
        flat_source: flat.source,
        ..d
    }
}

/// Update row `idx`'s flat source.
fn set_source(frames: RwSignal<Vec<SeqFrame>>, idx: usize, edit: impl FnOnce(&mut FlatSource)) {
    frames.update(|fs| if let Some(f) = fs.get_mut(idx) { edit(&mut f.flat_source) });
}

/// A number of the row's flat source.
fn source_num(
    frames: RwSignal<Vec<SeqFrame>>,
    idx: usize,
    label: &'static str,
    unit: &'static str,
    get: fn(&FlatSource) -> Option<f64>,
    set: fn(&mut FlatSource, f64),
) -> impl IntoView {
    view! {
        <label class="flex items-center gap-1.5 text-sm text-text-muted">
            <span>{label}</span>
            <input type="number" step="any" inputmode="decimal" class=NUM
                   prop:value=move || frames.with(|fs| fs.get(idx).and_then(|f| get(&f.flat_source)).map(fmt_num).unwrap_or_default())
                   on:change=move |ev| {
                       if let Ok(v) = event_target_value(&ev).trim().parse::<f64>() {
                           set_source(frames, idx, |s| set(s, v));
                       }
                   } />
            <span>{unit}</span>
        </label>
    }
}

/// Per row: the cooler target, and a flat's source — the rig's panel, a lit
/// wall the mount points at, or the twilight sky opposite the sun.
#[component]
pub fn RowOptions(frames: RwSignal<Vec<SeqFrame>>, lang: RwSignal<Lang>) -> impl IntoView {
    let tr = move || t(lang.get());
    let pill = move |idx: usize, label: fn(&'static crate::i18n::Translations) -> &'static str,
                     is: fn(&FlatSource) -> bool, make: fn() -> FlatSource| view! {
        <button type="button"
                class=move || if frames.with(|fs| fs.get(idx).is_some_and(|f| is(&f.flat_source))) {
                    format!("{CHIP} btn--active")
                } else {
                    CHIP.to_string()
                }
                on:click=move |_| frames.update(|fs| if let Some(f) = fs.get_mut(idx) {
                    if !is(&f.flat_source) {
                        f.flat_source = make();
                        // A sky flat follows the sky's brightness: ADU only.
                        if matches!(f.flat_source, FlatSource::Sky { .. }) {
                            f.flat_adu_mode = true;
                        }
                    }
                })>
            {move || label(tr())}
        </button>
    };

    let row = move |idx: usize| {
        let f = move || frames.with(|fs| fs.get(idx).cloned().unwrap_or_default());
        let title = move || {
            let f = f();
            if f.filter.is_empty() { format!("#{} {}", idx + 1, f.frame_type) }
            else { format!("#{} {} \u{00b7} {}", idx + 1, f.frame_type, f.filter) }
        };
        let is_flat = move || frames.with(|fs| fs.get(idx).is_some_and(|f| f.frame_type == "Flat"));
        let src = move || frames.with(|fs| fs.get(idx).map(|f| f.flat_source.clone()).unwrap_or_default());
        view! {
            <div class="flex flex-col gap-1.5 rounded-md border border-border-base p-2">
                <div class=ROW>
                    <span class=format!("{LABEL} flex-1 font-mono")>{title}</span>
                    <span class="text-sm text-text-muted">{move || tr().jsched_row_temp}</span>
                    <input type="text" inputmode="decimal" class=NUM placeholder="\u{2014}"
                           prop:value=move || f().temp
                           on:input=move |ev| {
                               let v = event_target_value(&ev);
                               frames.update(|fs| if let Some(f) = fs.get_mut(idx) { f.temp = v });
                           } />
                    <span class="w-6 text-sm text-text-muted">"\u{00b0}C"</span>
                </div>
                <Show when=is_flat>
                    <div class="flex flex-wrap gap-1.5">
                        {pill(idx, |tr| tr.jsched_flat_panel, |s| matches!(s, FlatSource::Panel), || FlatSource::Panel)}
                        {pill(idx, |tr| tr.jsched_flat_wall, |s| matches!(s, FlatSource::Wall { .. }),
                              || FlatSource::Wall { az: 0.0, alt: 20.0 })}
                        {pill(idx, |tr| tr.jsched_flat_sky, |s| matches!(s, FlatSource::Sky { .. }),
                              || FlatSource::Sky { alt: 75.0, sun_from: -2.0, sun_to: -9.0, max_exp: 10.0 })}
                    </div>
                    {move || match src() {
                        FlatSource::Panel => None,
                        FlatSource::Wall { .. } => Some(view! {
                            <div class="flex flex-wrap gap-3">
                                {source_num(frames, idx, "Az", "\u{00b0}",
                                    |s| match s { FlatSource::Wall { az, .. } => Some(*az), _ => None },
                                    |s, v| if let FlatSource::Wall { az, .. } = s { *az = v })}
                                {source_num(frames, idx, "Alt", "\u{00b0}",
                                    |s| match s { FlatSource::Wall { alt, .. } => Some(*alt), _ => None },
                                    |s, v| if let FlatSource::Wall { alt, .. } = s { *alt = v })}
                            </div>
                        }.into_any()),
                        FlatSource::Sky { .. } => Some(view! {
                            <div class="flex flex-wrap gap-3">
                                {source_num(frames, idx, "Alt", "\u{00b0}",
                                    |s| match s { FlatSource::Sky { alt, .. } => Some(*alt), _ => None },
                                    |s, v| if let FlatSource::Sky { alt, .. } = s { *alt = v })}
                                {source_num(frames, idx, "\u{2609}", "\u{00b0} \u{2192}",
                                    |s| match s { FlatSource::Sky { sun_from, .. } => Some(*sun_from), _ => None },
                                    |s, v| if let FlatSource::Sky { sun_from, .. } = s { *sun_from = v })}
                                {source_num(frames, idx, "", "\u{00b0}",
                                    |s| match s { FlatSource::Sky { sun_to, .. } => Some(*sun_to), _ => None },
                                    |s, v| if let FlatSource::Sky { sun_to, .. } = s { *sun_to = v })}
                                {source_num(frames, idx, "max", "s",
                                    |s| match s { FlatSource::Sky { max_exp, .. } => Some(*max_exp), _ => None },
                                    |s, v| if let FlatSource::Sky { max_exp, .. } = s { *max_exp = v })}
                            </div>
                            <span class="text-xs text-text-faint">{move || tr().jsched_flat_sky_hint}</span>
                        }.into_any()),
                    }}
                </Show>
            </div>
        }
    };

    view! {
        <div class=CARD>
            <span class=CARD_TITLE>{move || tr().jsched_rows_title}</span>
            <For each=move || 0..frames.with(Vec::len) key=|i| *i let:idx>
                {row(idx)}
            </For>
        </div>
    }
}
