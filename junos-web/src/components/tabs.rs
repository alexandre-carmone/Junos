//! Centralized tab routing.
//!
//! `TabContent` reads the active tab from `ActiveTabCtx` and renders the
//! matching tab pane. SkyTab is kept mounted (display:none) so its WebGPU
//! context survives tab switches, and MosaicTab so its form survives the Pick
//! on Sky round trip; the others are mounted lazily via `<Show>`.
//!
//! Each pane is `z-[40]` and stops `md:right-[var(--tab-strip-w)]` short of
//! the right edge, where the desktop tab strip lives (`z-[60]`, that wide; the
//! variable is set on `#junos-app`). The pane's z-index traps any `fixed
//! inset-0` overlay inside it below the strip, so those overlays repeat
//! `md:right-[var(--tab-strip-w)]` to stay clear of it.

use std::sync::Arc;

use leptos::prelude::*;

use crate::compat::{
    self, FilterWheelSnapshot, MosaicSnapshot, MountSnapshot, SiteSnapshot, SolveSnapshot,
};
use crate::components::devices::DevicesTab;
use crate::components::files::FilesTab;
use crate::components::focus::FocusTab;
use crate::components::guide::GuideTab;
use crate::components::imaging::ImagingTab;
use crate::components::mosaic_tab::MosaicTab;
use crate::components::mount::MountTab;
use crate::components::polar_align::PolarAlignTab;
use crate::components::profiles::ProfilesTab;
use crate::components::scheduler::SchedulerTab;
use crate::components::sky::SkyTab;
use crate::components::targets::TargetsTab;
use crate::ws::{DeviceStore, SendCmd};
use crate::{ActiveTabCtx, Tab};

#[component]
pub fn TabContent(
    store: DeviceStore,
    send: SendCmd,
    site: Signal<SiteSnapshot>,
    set_site_location: Arc<dyn Fn(f64, f64) + Send + Sync>,
    mount_device: Signal<Option<String>>,
    sky_center_alt: RwSignal<f64>,
    sky_center_az: RwSignal<f64>,
    sky_fov_radius: RwSignal<f64>,
    sky_follow_mount: RwSignal<bool>,
) -> impl IntoView {
    let active_tab = use_context::<ActiveTabCtx>()
        .expect("ActiveTabCtx not provided")
        .0;

    // Derive snapshots from the store once.
    let mount: Signal<MountSnapshot> = compat::derive_mount(&store);
    let camera = compat::derive_camera(&store);
    let filter_wheel: Signal<FilterWheelSnapshot> = compat::derive_filter_wheel(&store);
    let solve: Signal<SolveSnapshot> = compat::derive_solve(&store);
    let mosaic: Signal<MosaicSnapshot> = compat::derive_mosaic(&store);
    let focus_snapshot = compat::derive_focus(&store);
    let capture_snapshot = compat::derive_capture(&store);
    let polar_snapshot = compat::derive_polar_align(&store);
    let guide_snapshot = compat::derive_guide(&store);
    let guide_status = {
        let gs = store.guide_status;
        Signal::derive(move || gs.with(|g| g.as_ref().map(|g| g.status.clone()).unwrap_or_default()))
    };
    let guider = compat::derive_guider(&store);
    let capture_status = {
        let cs = store.capture_status;
        Memo::new(move |_| cs.with(|c| c.status.clone()))
    };
    let scheduler_snapshot = compat::derive_scheduler(&store);
    let junos_sched = compat::derive_junos_sched(&store);
    let focal_length_mm = {
        let ts = store.telescope_settings;
        Signal::derive(move || ts.get().focal_length_mm)
    };
    let home_dir = {
        let hd = store.home_dir;
        Signal::derive(move || hd.get())
    };

    let send_sky = Arc::clone(&send);
    let send_mount = Arc::clone(&send);
    let send_focus = Arc::clone(&send);
    let send_imaging = Arc::clone(&send);
    let send_polar = Arc::clone(&send);
    let send_guide = Arc::clone(&send);
    let send_scheduler = Arc::clone(&send);
    let send_files = Arc::clone(&send);
    let send_profiles = Arc::clone(&send);
    let send_devices = Arc::clone(&send);
    let send_targets = Arc::clone(&send);
    let send_mosaic = send;

    let sky_visible = move || active_tab.get() == Tab::Sky;
    let targets_visible = move || active_tab.get() == Tab::Targets;
    let mount_visible = move || active_tab.get() == Tab::Mount;
    let focus_visible = move || active_tab.get() == Tab::Focus;
    let imaging_visible = move || active_tab.get() == Tab::Imaging;
    let files_visible = move || active_tab.get() == Tab::Files;
    let polar_visible = move || active_tab.get() == Tab::PolarAlign;
    let guide_visible = move || active_tab.get() == Tab::Guide;
    let scheduler_visible = move || active_tab.get() == Tab::Scheduler;
    let mosaic_visible = move || active_tab.get() == Tab::Mosaic;
    let profiles_visible = move || active_tab.get() == Tab::Profiles;
    let devices_visible = move || active_tab.get() == Tab::Devices;

    view! {
        <div style=move || format!(
            "position:absolute; inset:0; {}",
            if sky_visible() { "" } else { "display:none;" }
        )>
            <SkyTab
                mount=mount
                camera=camera
                site=site
                set_site_location=set_site_location
                mount_device=mount_device
                solve=solve
                align_settings=store.align_settings
                focal_length_mm=focal_length_mm
                scheduler=scheduler_snapshot
                mosaic=mosaic
                send=send_sky
                center_alt=sky_center_alt
                center_az=sky_center_az
                fov_radius=sky_fov_radius
                follow_mount=sky_follow_mount
                connected=store.connected
            />
        </div>
        <Show when=targets_visible>
            <div class="absolute inset-0 z-[40] md:right-[var(--tab-strip-w)]">
                <TargetsTab site=site send=Arc::clone(&send_targets) />
            </div>
        </Show>
        <Show when=mount_visible>
            <div class="absolute inset-0 z-[40] md:right-[var(--tab-strip-w)]">
                <MountTab mount=mount solve=solve align_settings=store.align_settings options=store.options
                          solver_profiles=store.stellarsolver_profiles filter_wheel=filter_wheel site=site send=Arc::clone(&send_mount) />
            </div>
        </Show>
        <Show when=focus_visible>
            <div class="absolute inset-0 z-[40] md:right-[var(--tab-strip-w)]">
                <FocusTab focus=focus_snapshot send=Arc::clone(&send_focus) />
            </div>
        </Show>
        <Show when=imaging_visible>
            <div class="absolute inset-0 z-[40] md:right-[var(--tab-strip-w)]">
                <ImagingTab capture=capture_snapshot camera=camera filter_wheel=filter_wheel
                            livestacker_state=store.livestacker_state livestacker_settings=store.livestacker_settings
                            online=store.online options=store.options file_reply=store.file_reply
                            send=Arc::clone(&send_imaging) />
            </div>
        </Show>
        <Show when=files_visible>
            <div class="absolute inset-0 z-[40] md:right-[var(--tab-strip-w)]">
                <FilesTab
                    online=store.online
                    file_reply=store.file_reply
                    send=Arc::clone(&send_files)
                />
            </div>
        </Show>
        <Show when=polar_visible>
            <div class="absolute inset-0 z-[40] md:right-[var(--tab-strip-w)]">
                <PolarAlignTab polar=polar_snapshot mount=mount send=Arc::clone(&send_polar) />
            </div>
        </Show>
        <Show when=guide_visible>
            <div class="absolute inset-0 z-[40] md:right-[var(--tab-strip-w)]">
                <GuideTab guide=guide_snapshot guider=guider capture_status=capture_status online=store.online
                          ekos_status=guide_status ekos_settings=store.guide_settings ekos_options=store.options
                          profiles=store.profiles
                          selected_profile=Signal::derive(move || store.running_profile.get().or_else(|| store.selected_profile.get()))
                          send=Arc::clone(&send_guide) />
            </div>
        </Show>
        <Show when=scheduler_visible>
            <div class="absolute inset-0 z-[40] md:right-[var(--tab-strip-w)]">
                <SchedulerTab scheduler=scheduler_snapshot site=site camera=camera filter_wheel=filter_wheel
                              capture_settings=store.capture_settings online=store.online file_reply=store.file_reply
                              junos=junos_sched profiles=store.profiles
                              running_profile=Signal::derive(move || store.running_profile.get().or_else(|| store.selected_profile.get()))
                              options=store.options devices=store.devices
                              indi_properties=store.indi_properties send=Arc::clone(&send_scheduler) />
            </div>
        </Show>
        // Kept mounted too: a Pick on Sky round trip leaves this tab, and its
        // sequence and scheduler options live in local signals.
        <div class="absolute inset-0 z-[40] md:right-[var(--tab-strip-w)]" class:hidden=move || !mosaic_visible()>
            <MosaicTab
                camera=camera
                filter_wheel=filter_wheel
                capture_settings=store.capture_settings
                focal_length_mm=focal_length_mm
                home_dir=home_dir
                mosaic_tiles=store.mosaic_tiles
                file_reply=store.file_reply
                send=Arc::clone(&send_mosaic)
            />
        </div>
        <Show when=devices_visible>
            <div class="absolute inset-0 z-[40] md:right-[var(--tab-strip-w)]">
                <DevicesTab
                    devices=store.devices
                    indi_properties=store.indi_properties
                    indi_messages=store.indi_messages
                    online=store.online
                    send=Arc::clone(&send_devices)
                />
            </div>
        </Show>
        <Show when=profiles_visible>
            <div class="absolute inset-0 z-[40] md:right-[var(--tab-strip-w)]">
                <ProfilesTab
                    profiles=store.profiles
                    selected_profile=store.selected_profile
                    running_profile=store.running_profile
                    drivers=store.drivers
                    online=store.online
                    connected=store.connected
                    kstars_running=store.kstars_running
                    phd2_running=store.phd2_running
                    junos_guider_running=store.junos_guider_running
                    devices=store.devices
                    optical_trains=store.optical_trains
                    scopes=store.scopes
                    module_trains=store.module_trains
                    send=Arc::clone(&send_profiles)
                />
            </div>
        </Show>
    }
}
