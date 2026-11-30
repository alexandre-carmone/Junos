//! Junos mode: form rows bound to a field of a draft through `get` / `set`
//! fn pointers (the Profiles tab's pattern), so one draft signal serves a
//! whole sheet. Numbers apply on `change` (blur or Enter), never under the
//! cursor; an unreadable one is ignored.

use leptos::prelude::*;

use crate::components::form::{CHECK, LABEL, NUM, ROW, SELECT};
use crate::dom::{event_target_checked, event_target_value};

/// "20", "1.5": no trailing zeros.
pub fn fmt_num(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A datetime-local value ("2026-11-30T22:15") from Unix ms, local time.
pub fn local_input(ms: i64) -> String {
    let d = js_sys::Date::new(&(ms as f64).into());
    format!("{:04}-{:02}-{:02}T{:02}:{:02}", d.get_full_year(), d.get_month() + 1, d.get_date(),
            d.get_hours(), d.get_minutes())
}

/// Unix ms from a datetime-local value.
pub fn local_ms(s: &str) -> Option<i64> {
    Some(js_sys::Date::new(&s.into()).get_time()).filter(|t| t.is_finite()).map(|t| t as i64)
}

/// Label · number · unit.
pub fn num_row<T: Send + Sync + 'static>(
    draft: RwSignal<T>,
    label: impl Fn() -> &'static str + Send + Sync + 'static,
    unit: &'static str,
    get: fn(&T) -> f64,
    set: fn(&mut T, f64),
) -> impl IntoView {
    view! {
        <div class=ROW>
            <span class=format!("{LABEL} flex-1")>{label}</span>
            <input type="number" step="any" inputmode="decimal" class=NUM
                   prop:value=move || draft.with(|d| fmt_num(get(d)))
                   on:change=move |ev| {
                       if let Ok(v) = event_target_value(&ev).trim().parse::<f64>() {
                           if v.is_finite() { draft.update(|d| set(d, v)); }
                       }
                   } />
            <span class="w-8 text-sm text-text-muted">{unit}</span>
        </div>
    }
}

/// A checkbox-gated number: unchecked is `None`, checking takes `default`.
pub fn opt_num_row<T: Send + Sync + 'static>(
    draft: RwSignal<T>,
    label: impl Fn() -> &'static str + Send + Sync + 'static,
    unit: &'static str,
    default: f64,
    get: fn(&T) -> Option<f64>,
    set: fn(&mut T, Option<f64>),
) -> impl IntoView {
    view! {
        <div class=ROW>
            <label class="flex-1 min-w-0 flex items-center gap-3 cursor-pointer">
                <input type="checkbox" class=CHECK
                       prop:checked=move || draft.with(|d| get(d).is_some())
                       on:change=move |ev| {
                           let on = event_target_checked(&ev);
                           draft.update(|d| set(d, on.then_some(default)));
                       } />
                <span class=LABEL>{label}</span>
            </label>
            <input type="number" step="any" inputmode="decimal" class=NUM
                   prop:disabled=move || draft.with(|d| get(d).is_none())
                   prop:value=move || draft.with(|d| get(d).map(fmt_num).unwrap_or_default())
                   on:change=move |ev| {
                       if let Ok(v) = event_target_value(&ev).trim().parse::<f64>() {
                           if v.is_finite() { draft.update(|d| set(d, Some(v))); }
                       }
                   } />
            <span class="w-8 text-sm text-text-muted">{unit}</span>
        </div>
    }
}

/// A checkbox over the whole row.
pub fn flag_row<T: Send + Sync + 'static>(
    draft: RwSignal<T>,
    label: impl Fn() -> &'static str + Send + Sync + 'static,
    get: fn(&T) -> bool,
    set: fn(&mut T, bool),
) -> impl IntoView {
    view! {
        <label class="flex items-center gap-3 min-h-[44px] md:min-h-9 cursor-pointer">
            <input type="checkbox" class=CHECK
                   prop:checked=move || draft.with(get)
                   on:change=move |ev| {
                       let on = event_target_checked(&ev);
                       draft.update(|d| set(d, on));
                   } />
            <span class=LABEL>{label}</span>
        </label>
    }
}

/// Label · text input, suggestions from the `<datalist>` `list` names.
pub fn text_row<T: Send + Sync + 'static>(
    draft: RwSignal<T>,
    label: impl Fn() -> &'static str + Send + Sync + 'static,
    list: &'static str,
    get: fn(&T) -> String,
    set: fn(&mut T, String),
) -> impl IntoView {
    view! {
        <div class=ROW>
            <span class=format!("{LABEL} flex-1")>{label}</span>
            <input type="text" autocomplete="off" class=SELECT list=list
                   prop:value=move || draft.with(get)
                   on:input=move |ev| {
                       let v = event_target_value(&ev);
                       draft.update(|d| set(d, v));
                   } />
        </div>
    }
}

/// A checkbox-gated local date and time (Unix ms); checking it starts now.
pub fn opt_time_row<T: Send + Sync + 'static>(
    draft: RwSignal<T>,
    label: impl Fn() -> &'static str + Send + Sync + 'static,
    get: fn(&T) -> Option<i64>,
    set: fn(&mut T, Option<i64>),
) -> impl IntoView {
    view! {
        <div class=ROW>
            <label class="flex-1 min-w-0 flex items-center gap-3 cursor-pointer">
                <input type="checkbox" class=CHECK
                       prop:checked=move || draft.with(|d| get(d).is_some())
                       on:change=move |ev| {
                           let on = event_target_checked(&ev);
                           draft.update(|d| set(d, on.then(|| js_sys::Date::now() as i64)));
                       } />
                <span class=LABEL>{label}</span>
            </label>
            <input type="datetime-local" class="input input--sm font-mono w-[200px] shrink-0 max-md:h-9"
                   prop:disabled=move || draft.with(|d| get(d).is_none())
                   prop:value=move || draft.with(|d| get(d).map(local_input).unwrap_or_default())
                   on:change=move |ev| {
                       if let Some(ms) = local_ms(&event_target_value(&ev)) {
                           draft.update(|d| set(d, Some(ms)));
                       }
                   } />
        </div>
    }
}
