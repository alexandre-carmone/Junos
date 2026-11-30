//! Snapshot types consumed by the planetarium (`components/sky/`).
//!
//! These are flat, derived projections of the `DeviceStore` — the sky
//! module imports them directly and does not touch `DeviceStore`.

use leptos::prelude::*;

use crate::ws::{
    AbInsResult, AbInsStatus, AlignFrame, DeviceStore, FocusStars, FrameStats, GuideDriftSample, GuideStateSample,
    GuiderAlert, GuiderCalStep, GuiderFrame, GuiderMarker, GuiderPending, GuiderStatusData, GuiderStep, HfrSample,
    PolarVectorData,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MountSnapshot {
    pub device_name: Option<String>,
    pub connected: bool,
    pub slewing: bool,
    pub tracking: bool,
    pub parked: bool,
    pub parking: bool,
    pub moving: bool,
    pub ra_h: Option<f64>,
    pub dec_deg: Option<f64>,
    pub ha_deg: Option<f64>,
    pub pier_side: Option<i32>,
    pub az_deg: Option<f64>,
    pub alt_deg: Option<f64>,
    pub ra0_h: Option<f64>,
    pub dec0_deg: Option<f64>,
    pub slew_rate: Option<i32>,
    pub slew_rates: Vec<String>,
    pub status_str: String,
    pub meridian_flip_status: String,
    pub auto_park_countdown: String,
    pub meridian_flip_enabled:    Option<bool>,
    pub meridian_flip_offset_deg: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct CameraSnapshot {
    pub device: String,
    pub pixel_size_um: Option<f64>,
    pub sensor_width: Option<u32>,
    pub sensor_height: Option<u32>,
    pub bin_x: Option<u32>,
    pub temperature: Option<f64>,
    pub cooler_on: Option<bool>,
    pub capture_format_options:  Vec<String>,
    pub capture_format:          Option<String>,
    pub transfer_format_options: Vec<String>,
    pub iso_options:             Vec<String>,
    pub frame_type_options:      Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FilterWheelSnapshot {
    pub device:       String,
    pub filter_names: Vec<String>,
    /// 1-based, from INDI `FILTER_SLOT`.
    pub current_slot: Option<i32>,
}

impl FilterWheelSnapshot {
    /// Label of the filter the wheel sits on.
    pub fn current_name(&self) -> Option<&str> {
        let i = usize::try_from(self.current_slot? - 1).ok()?;
        self.filter_names.get(i).map(String::as_str)
    }
}

#[derive(Debug, Clone, Default)]
pub struct CaptureSnapshot {
    pub status: String,
    pub seq_total: Option<i64>,
    pub seq_current: Option<i64>,
    pub progress: Option<f64>,
    pub overall_remaining_time: String,
    pub exposure_left: Option<f64>,
    pub exposure_total: Option<f64>,
    pub log: String,
    pub preview_url: Option<String>,
    pub preview_stats: Option<FrameStats>,
    /// The live stack's latest frame (`DeviceStore::stack_preview_url`).
    pub stack_preview: Option<String>,
    pub settings: serde_json::Value,
    pub sequence: serde_json::Value,
}

#[derive(Debug, Clone, Default)]
pub struct SiteSnapshot {
    pub latitude: f64,
    pub longitude: f64,
}

/// One entry in the plate-solve process timeline (mirrors `AlignStateSample`).
#[derive(Debug, Clone)]
pub struct SolveStateSample {
    pub t_ms:   f64,
    pub status: String,
}

#[derive(Debug, Clone, Default)]
pub struct SolveSnapshot {
    pub rotation_deg:      Option<f64>,
    pub ra_jnow_deg:       Option<f64>,
    pub dec_jnow_deg:      Option<f64>,
    pub pixscale_arcsec:   Option<f64>,
    pub fov_arcmin:        Option<(f64, f64)>,
    pub solved_at_ms:      Option<f64>,
    pub image:             Option<AlignFrame>,
    pub status:            Option<String>,
    pub log:               String,
    pub download_progress: Option<String>,
    pub history:           Vec<SolveStateSample>,
}

pub fn derive_solve(store: &DeviceStore) -> Signal<SolveSnapshot> {
    let sig = store.align_solution;
    Signal::derive(move || {
        let a = sig.get();
        SolveSnapshot {
            rotation_deg:      a.orientation_deg,
            ra_jnow_deg:       a.ra_jnow_deg,
            dec_jnow_deg:      a.dec_jnow_deg,
            pixscale_arcsec:   a.pixscale_arcsec,
            fov_arcmin:        a.fov_arcmin,
            solved_at_ms:      a.solved_at_ms,
            image:             a.image,
            status:            a.status,
            log:               a.log,
            download_progress: a.download_progress,
            history:           a.history.into_iter()
                .map(|e| SolveStateSample { t_ms: e.t_ms, status: e.status })
                .collect(),
        }
    })
}

#[derive(Debug, Clone, Default)]
pub struct FocusSnapshot {
    pub device: String,
    pub status: String,
    pub hfr: Option<f64>,
    pub position: Option<i64>,
    pub temperature: Option<f64>,
    pub preview_url: Option<String>,
    pub stars: Option<FocusStars>,
    pub history: Vec<HfrSample>,
    pub settings: serde_json::Value,
    /// KStars' own summary line for the current focus run, shown as the chart
    /// caption when non-empty.
    pub plot_title: String,
    /// The Aberration Inspector (a KStars fork): status, last result, settings.
    pub abins_status: Option<AbInsStatus>,
    pub abins_result: Option<AbInsResult>,
    pub abins_settings: serde_json::Value,
}

pub fn derive_mount(store: &DeviceStore) -> Signal<MountSnapshot> {
    let mount_status = store.mount_status;
    Signal::derive(move || {
        match mount_status.get() {
            Some(ms) => MountSnapshot {
                device_name: Some(ms.device),
                connected: ms.connected,
                slewing: ms.slewing,
                tracking: ms.tracking,
                parked: ms.parked,
                parking: ms.parking,
                moving: ms.moving,
                ra_h: ms.ra_h,
                dec_deg: ms.dec_deg,
                ha_deg: ms.ha_deg,
                pier_side: ms.pier_side,
                az_deg: ms.az_deg,
                alt_deg: ms.alt_deg,
                ra0_h: ms.ra0_h,
                dec0_deg: ms.dec0_deg,
                slew_rate: ms.slew_rate,
                slew_rates: ms.slew_rates,
                status_str: ms.status_str,
                meridian_flip_status: ms.meridian_flip_status,
                auto_park_countdown: ms.auto_park_countdown,
                meridian_flip_enabled:    ms.meridian_flip_enabled,
                meridian_flip_offset_deg: ms.meridian_flip_offset_deg,
            },
            None => MountSnapshot::default(),
        }
    })
}

pub fn derive_focus(store: &DeviceStore) -> Signal<FocusSnapshot> {
    let focus_status      = store.focus_status;
    let focus_settings    = store.focus_settings;
    let focus_preview_url = store.focus_preview_url;
    let focus_stars       = store.focus_stars;
    let focus_hfr_history = store.focus_hfr_history;
    let abins_status      = store.abins_status;
    let abins_result      = store.abins_result;
    let abins_settings    = store.abins_settings;
    Signal::derive(move || {
        let (device, status, hfr, position, temperature, plot_title) =
            match focus_status.get() {
                Some(fs) => (fs.device, fs.status, fs.hfr, fs.position, fs.temperature, fs.plot_title),
                None => (String::new(), String::new(), None, None, None, String::new()),
            };
        FocusSnapshot {
            device,
            status,
            hfr,
            position,
            temperature,
            plot_title,
            preview_url: focus_preview_url.get(),
            stars: focus_stars.get(),
            history: focus_hfr_history.get(),
            settings: focus_settings.get(),
            abins_status: abins_status.get(),
            abins_result: abins_result.get(),
            abins_settings: abins_settings.get(),
        }
    })
}

pub fn derive_camera(store: &DeviceStore) -> Signal<CameraSnapshot> {
    let camera_status = store.camera_status;
    Signal::derive(move || {
        match camera_status.get() {
            Some(cs) => CameraSnapshot {
                device: cs.device,
                pixel_size_um: cs.pixel_size_um,
                sensor_width: cs.sensor_width,
                sensor_height: cs.sensor_height,
                bin_x: cs.bin_x,
                temperature: cs.temperature,
                cooler_on: cs.cooler_on,
                capture_format_options:  cs.capture_format_options,
                capture_format:          cs.capture_format,
                transfer_format_options: cs.transfer_format_options,
                iso_options:             cs.iso_options,
                frame_type_options:      cs.frame_type_options,
            },
            None => CameraSnapshot::default(),
        }
    })
}

pub fn derive_filter_wheel(store: &DeviceStore) -> Signal<FilterWheelSnapshot> {
    let fw = store.filter_wheel_status;
    Signal::derive(move || {
        match fw.get() {
            Some(s) => FilterWheelSnapshot {
                device: s.device,
                filter_names: s.filter_names,
                current_slot: s.current_slot,
            },
            None => FilterWheelSnapshot::default(),
        }
    })
}

pub fn derive_capture(store: &DeviceStore) -> Signal<CaptureSnapshot> {
    let status_sig   = store.capture_status;
    let settings_sig = store.capture_settings;
    let seq_sig      = store.capture_sequence;
    let preview_sig  = store.capture_preview_url;
    let stats_sig    = store.capture_preview_stats;
    let stack_sig    = store.stack_preview_url;
    Signal::derive(move || {
        let s = status_sig.get();
        CaptureSnapshot {
            status: s.status,
            seq_total: s.seq_total,
            seq_current: s.seq_current,
            progress: s.progress,
            overall_remaining_time: s.overall_remaining_time,
            exposure_left: s.exposure_left,
            exposure_total: s.exposure_total,
            log: s.log,
            preview_url: preview_sig.get(),
            preview_stats: stats_sig.get(),
            stack_preview: stack_sig.get(),
            settings: settings_sig.get(),
            sequence: seq_sig.get(),
        }
    })
}

#[derive(Debug, Clone, Default)]
pub struct PolarAlignSnapshot {
    pub stage:             String,
    pub message:           String,
    pub vector:            Option<PolarVectorData>,
    pub updated_error:     Option<f64>,
    pub updated_az_error:  Option<f64>,
    pub updated_alt_error: Option<f64>,
    pub settings:          serde_json::Value,
    pub preview_url:       Option<String>,
}

pub fn derive_polar_align(store: &DeviceStore) -> Signal<PolarAlignSnapshot> {
    let state       = store.polar_state;
    let settings    = store.align_settings;
    let preview_sig = store.align_preview_url;
    Signal::derive(move || {
        let p = state.get();
        PolarAlignSnapshot {
            stage:             p.stage,
            message:           p.message,
            vector:            p.vector,
            updated_error:     p.updated_error,
            updated_az_error:  p.updated_az_error,
            updated_alt_error: p.updated_alt_error,
            settings:          settings.get(),
            preview_url:       preview_sig.get(),
        }
    })
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GuideSnapshot {
    pub device:      String,
    pub connected:   bool,
    pub status:      String,
    pub history:     Vec<GuideStateSample>,
    pub drift:       Vec<GuideDriftSample>,
    pub ra_rms:      Option<f64>,
    pub de_rms:      Option<f64>,
    pub log:         String,
    pub preview_url: Option<String>,
    pub settings:    serde_json::Value,
    pub options:     serde_json::Value,
}

#[derive(Debug, Clone, Default)]
pub struct SchedulerSnapshot {
    pub status:   i64,
    pub log:      String,
    pub jobs:     Vec<serde_json::Value>,
    pub settings: serde_json::Value,
    pub home_dir: String,
}

pub fn derive_scheduler(store: &DeviceStore) -> Signal<SchedulerSnapshot> {
    let status_sig   = store.scheduler_status;
    let settings_sig = store.scheduler_settings;
    let jobs_sig     = store.scheduler_jobs;
    let home_sig     = store.home_dir;
    Signal::derive(move || {
        let s = status_sig.get();
        SchedulerSnapshot {
            status:   s.status,
            log:      s.log,
            jobs:     jobs_sig.get(),
            settings: settings_sig.get(),
            home_dir: home_sig.get(),
        }
    })
}

#[derive(Debug, Clone, Default)]
pub struct MosaicTileData {
    pub ra_deg:   f64,
    pub dec_deg:  f64,
    pub rotation: f64,
}

#[derive(Debug, Clone, Default)]
pub struct MosaicSnapshot {
    pub target_name:     Option<String>,
    pub overlap:         Option<f64>,
    pub camera_fov_w_deg: Option<f64>,
    pub camera_fov_h_deg: Option<f64>,
    pub pa:              Option<f64>,
    pub tiles:           Vec<MosaicTileData>,
}

pub fn derive_mosaic(store: &DeviceStore) -> Signal<MosaicSnapshot> {
    let mosaic_tiles = store.mosaic_tiles;
    Signal::derive(move || {
        let Some(v) = mosaic_tiles.get() else {
            return MosaicSnapshot::default();
        };
        let tiles = v["tiles"].as_array().map(|arr| {
            arr.iter().filter_map(|t| {
                let sc = &t["skyCenter"];
                let ra_deg  = sc["ra0"].as_f64()?;
                let dec_deg = sc["dec0"].as_f64()?;
                let rotation = t["rotation"].as_f64().unwrap_or(0.0);
                Some(MosaicTileData { ra_deg, dec_deg, rotation })
            }).collect()
        }).unwrap_or_default();
        MosaicSnapshot {
            target_name:     v["targetName"].as_str().map(|s| s.to_string()),
            overlap:         v["overlap"].as_f64(),
            // cameraFOV is in arcmin → convert to degrees
            camera_fov_w_deg: v["cameraFOV"]["width"].as_f64().map(|x| x / 60.0),
            camera_fov_h_deg: v["cameraFOV"]["height"].as_f64().map(|x| x / 60.0),
            pa:              v["positionAngle"].as_f64(),
            tiles,
        }
    })
}

pub fn derive_guide(store: &DeviceStore) -> Signal<GuideSnapshot> {
    let status_sig   = store.guide_status;
    let settings_sig = store.guide_settings;
    let options_sig  = store.options;
    let preview_sig  = store.guide_preview_url;
    Signal::derive(move || {
        match status_sig.get() {
            Some(gs) => GuideSnapshot {
                device:      gs.device,
                connected:   gs.connected,
                status:      gs.status,
                history:     gs.history,
                drift:       gs.drift,
                ra_rms:      gs.ra_rms,
                de_rms:      gs.de_rms,
                log:         gs.log,
                preview_url: preview_sig.get(),
                settings:    settings_sig.get(),
                options:     options_sig.get(),
            },
            None => GuideSnapshot {
                preview_url: preview_sig.get(),
                settings:    settings_sig.get(),
                options:     options_sig.get(),
                ..GuideSnapshot::default()
            },
        }
    })
}

/// junos-guider's store signals for the native Guide tab. A bundle of the
/// store's own signals, not a derived snapshot: the tab subscribes to each
/// piece, so a settings echo does not redraw the drift plot.
#[allow(dead_code)] // read by the native Guide tab as its parts land
#[derive(Clone, Copy)]
pub struct GuiderSignals {
    /// `None`: no daemon, the tab stays on Ekos.
    pub state: RwSignal<Option<GuiderStatusData>>,
    pub steps: RwSignal<Vec<GuiderStep>>,
    pub markers: RwSignal<Vec<GuiderMarker>>,
    pub states: RwSignal<Vec<GuideStateSample>>,
    pub cal_steps: RwSignal<Vec<GuiderCalStep>>,
    pub calibration: RwSignal<serde_json::Value>,
    pub settings: RwSignal<serde_json::Value>,
    pub profiles: RwSignal<serde_json::Value>,
    pub devices: RwSignal<serde_json::Value>,
    pub darks: RwSignal<serde_json::Value>,
    pub ga: RwSignal<serde_json::Value>,
    pub pa: RwSignal<serde_json::Value>,
    pub tools: RwSignal<serde_json::Value>,
    pub alerts: RwSignal<Vec<GuiderAlert>>,
    pub log: RwSignal<Vec<String>>,
    pub frame: RwSignal<Option<GuiderFrame>>,
    /// For `ws_helpers::guider_rpc`.
    pub pending: GuiderPending,
}

pub fn derive_guider(store: &DeviceStore) -> GuiderSignals {
    GuiderSignals {
        state: store.guider_state,
        steps: store.guider_steps,
        markers: store.guider_markers,
        states: store.guider_states,
        cal_steps: store.guider_cal_steps,
        calibration: store.guider_calibration,
        settings: store.guider_settings,
        profiles: store.guider_profiles,
        devices: store.guider_devices,
        darks: store.guider_darks,
        ga: store.guider_ga,
        pa: store.guider_pa,
        tools: store.guider_tools,
        alerts: store.guider_alerts,
        log: store.guider_log,
        frame: store.guider_frame,
        pending: store.guider_pending,
    }
}

/// junos-server's scheduler, for the Scheduler tab's Junos mode: the store's
/// own signals, raw payloads read by key (like `GuiderSignals`, so a log line
/// does not rebuild the job cards).
#[derive(Clone, Copy)]
pub struct JunosSchedSignals {
    /// The plan object (`junos_sched_plan.plan`), `Null` until it comes.
    pub plan: RwSignal<serde_json::Value>,
    pub state: RwSignal<serde_json::Value>,
    /// The log lines, oldest first as the relay keeps them.
    pub log: RwSignal<serde_json::Value>,
    /// The calibration library's summary (`junos_sched_library`), `Null`
    /// until the first scan.
    pub library: RwSignal<serde_json::Value>,
    /// The latest `junos_sched_reply`s by `req` (`ws_helpers::sched_reply`).
    pub replies: RwSignal<Vec<(String, serde_json::Value)>>,
}

pub fn derive_junos_sched(store: &DeviceStore) -> JunosSchedSignals {
    JunosSchedSignals {
        plan: store.sched_plan,
        state: store.sched_state,
        log: store.sched_log,
        library: store.sched_library,
        replies: store.sched_replies,
    }
}

/// The two "a device is busy" guards behind `ServiceBusyCtx` (`main.rs`), read
/// by the sky right-click menu to disable Goto and Goto & Align. Each yields
/// the name of the device holding the operation, or `None` when it is free —
/// `sky/actions.rs` shows that name in the disabled button's label, and ORs the
/// two for Goto & Align.
///
/// Mount status arrives as KStars' *untranslated* canonical string
/// (`message.cpp:2641` calls `statusString(false)`), one of Idle / Moving /
/// Slewing / Tracking / Parking / Parked (`indimount.cpp:30-31`). Only the
/// three that mean the mount is physically in motion block a Goto; `Parked` is
/// at rest.
pub fn derive_service_busy(
    store: &DeviceStore,
) -> (Signal<Option<&'static str>>, Signal<Option<&'static str>>) {
    let mount = derive_mount(store);
    let capture = derive_capture(store);

    let mount_busy = Signal::derive(move || {
        let m = mount.get();
        let moving = m.slewing || m.moving || m.parking;
        moving.then_some("mount")
    });

    // `status_is_active` also drives the Imaging tab's Start / Stop, so the
    // interlock and what that tab shows cannot drift apart.
    let camera_busy = Signal::derive(move || {
        crate::components::imaging::status_is_active(&capture.get().status)
            .then_some("camera")
    });

    (mount_busy, camera_busy)
}
