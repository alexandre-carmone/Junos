//! `DeviceStore` — Leptos signal bag plus the `apply_ekos_event` dispatch
//! that decodes Ekos Live wire messages into store updates.

use std::collections::HashMap;

use leptos::prelude::*;

use super::types::*;
use crate::ws_helpers::extract_indi_number;

#[derive(Clone)]
pub struct DeviceStore {
    pub connected: RwSignal<bool>,
    /// Ekos::Success, i.e. a profile is running and requests that gate on it
    /// will actually be handled. Driven by `new_connection_state.online`.
    pub online: RwSignal<bool>,
    /// A tab that draws the mount position is active (set in `main.rs`), so
    /// `retry.rs` polls the coordinates every 1.5 s instead of every 6 s.
    pub mount_fast_poll: RwSignal<bool>,
    /// Server's $HOME, injected by junos-server/proxy.rs on connect.
    /// Used to predict .esq file paths written via scheduler_save_sequence_file.
    pub home_dir: RwSignal<String>,
    pub mount_status: RwSignal<Option<MountStatusData>>,
    pub camera_status: RwSignal<Option<CameraStatusData>>,
    pub filter_wheel_status: RwSignal<Option<FilterWheelStatusData>>,
    /// Ekos' Filter Settings table for the Capture main camera's wheel
    /// (`fm_get_data`). `None` until it answers, or when that camera has no
    /// wheel. KStars never pushes it: the bootstrap and the 20 s sweep ask,
    /// and the sheet re-asks after each `fm_set_data`.
    pub filter_manager: RwSignal<Option<FilterManagerData>>,
    /// KStars' `FlatSyncFocus` option ("capture flats at the same focus as
    /// lights"), from `option_get`.
    pub flat_sync_focus: RwSignal<Option<bool>>,
    /// Build Filter Offsets: the table (`filter_offset_get_all_settings`),
    /// the latest progress push and the phase derived from both.
    pub filter_offsets: RwSignal<Option<FilterOffsetsData>>,
    pub filter_offsets_progress: RwSignal<Option<FilterOffsetsProgress>>,
    pub filter_offsets_phase: RwSignal<BfoPhase>,
    pub telescope_settings: RwSignal<TelescopeSettingsData>,
    pub optical_trains: RwSignal<Vec<OpticalTrain>>,
    pub scopes: RwSignal<Vec<ScopeInfo>>,
    /// All connected INDI devices, from `get_devices`. Used by the rig editor
    /// to populate per-role device dropdowns (filtered by interface bitfield).
    pub devices: RwSignal<Vec<DeviceInfo>>,
    /// KStars' observer geographic location, from `astro_get_location`.
    /// `None` until KStars answers on connect; the planetarium falls back to
    /// its local (Paris) default until then, then adopts this as authoritative.
    pub site: RwSignal<Option<SiteInfo>>,
    /// KStars' Artificial Horizon, from `artificial_horizon_get` (primed on
    /// connect, re-fetched after every edit). `None` until KStars answers;
    /// `main.rs` copies it into `HorizonCtx`.
    pub horizon: RwSignal<Option<crate::horizon::HorizonMask>>,
    /// Per-module optical-train assignment, from `train_get_profiles`. Raw map
    /// `{ "<ProfileSettings enum>": <trainId>, … }` (0=Primary 1=Capture
    /// 2=Focus 3=Mount 4=Guide 5=Align 6=DarkLibrary).
    pub module_trains: RwSignal<serde_json::Value>,
    pub focus_status: RwSignal<Option<FocusStatusData>>,
    pub focus_settings: RwSignal<serde_json::Value>,
    pub focus_preview_url: RwSignal<Option<String>>,
    pub focus_stars: RwSignal<Option<FocusStars>>,
    pub focus_hfr_history: RwSignal<Vec<HfrSample>>,
    /// The Aberration Inspector (a KStars fork's `focus_abins_*`): its
    /// status, the last run's result and its settings (raw, edited by key).
    pub abins_status: RwSignal<Option<AbInsStatus>>,
    pub abins_result: RwSignal<Option<AbInsResult>>,
    pub abins_settings: RwSignal<serde_json::Value>,
    pub capture_status: RwSignal<CaptureStatusData>,
    pub capture_settings: RwSignal<serde_json::Value>,
    pub capture_sequence: RwSignal<serde_json::Value>,
    pub capture_preview_url: RwSignal<Option<String>>,
    /// Raw statistics of the frame behind `capture_preview_url`.
    pub capture_preview_stats: RwSignal<Option<FrameStats>>,
    pub polar_state: RwSignal<PolarStateData>,
    pub align_settings: RwSignal<serde_json::Value>,
    pub align_solution: RwSignal<AlignSolutionData>,
    pub align_preview_url: RwSignal<Option<String>>,
    /// Last full Align capture, waiting for its solution. KStars sends the
    /// frame before solving (align_solver.cpp:473→490); the next
    /// `new_align_state {solution}` takes it, so a solve that sends no frame
    /// (remote solver, Load & Slew) never pairs with an older one.
    pub align_frame_pending: StoredValue<Option<AlignFrame>>,
    pub guide_status: RwSignal<Option<GuideStatusData>>,
    pub guide_settings: RwSignal<serde_json::Value>,
    /// Ekos' Dark Library settings map. KStars pushes it under
    /// `guide_get_all_settings` (manager.cpp:3683 wires DarkLibrary's
    /// settingsUpdated to sendGuideSettings), so it is told apart by its keys.
    pub dark_library_settings: RwSignal<serde_json::Value>,
    /// Global KStars `Options::` entries, `{name: value, …}` — every entry an
    /// `option_get` reply ever carried (the guider backend and its hosts, the
    /// plate solver's type / profile / astrometry hints, …).
    pub options: RwSignal<serde_json::Value>,
    /// The StellarSolver option profiles the Align module can solve with
    /// (`get_stellarsolver_profiles` → `align`), by name; an index into this
    /// list is `Options::solveOptionsProfile`. Read-only over Ekos Live.
    pub stellarsolver_profiles: RwSignal<Vec<String>>,
    pub guide_preview_url: RwSignal<Option<String>>,
    pub scheduler_status: RwSignal<SchedulerStatusData>,
    pub scheduler_settings: RwSignal<serde_json::Value>,
    pub scheduler_jobs: RwSignal<Vec<serde_json::Value>>,
    pub mosaic_tiles: RwSignal<Option<serde_json::Value>>,
    pub livestacker_state: RwSignal<Option<LiveStackerState>>,
    pub livestacker_settings: RwSignal<serde_json::Value>,
    /// The live stack, published by the relay (`junos-server/src/stack.rs`)
    /// as a `+S` preview; cleared when a stack starts.
    pub stack_preview_url: RwSignal<Option<String>>,
    /// Equipment profile list, populated by `get_profiles` responses.
    /// Available before `online == true` — profile CRUD is dispatched
    /// before the Ekos-startup gate (message.cpp:249).
    pub profiles: RwSignal<Vec<ProfileInfo>>,
    /// Name of the currently-selected profile in KStars (`selectedProfile`).
    pub selected_profile: RwSignal<Option<String>>,
    /// The profile Ekos runs: `selectedProfile` as first seen while online,
    /// None while offline. KStars' own `selectedProfile` follows the profile
    /// combo, which `profile_update` / `profile_add` move even mid-session
    /// (manager.cpp:3090, 3106).
    pub running_profile: RwSignal<Option<String>>,
    /// Installed INDI drivers reported by `get_drivers`. Available before
    /// `online == true` (same gate as `get_profiles`).
    pub drivers: RwSignal<Vec<DriverInfo>>,
    /// Whether KStars process is running on the server host.
    /// Updated by `app_state` messages pushed from junos-server.
    pub kstars_running: RwSignal<bool>,
    /// Whether PHD2 process is running on the server host.
    /// Updated by `app_state` messages pushed from junos-server.
    pub phd2_running: RwSignal<bool>,
    /// Whether junos-guider runs on the server host (or the relay is
    /// attached to one). Updated by `app_state` messages.
    pub junos_guider_running: RwSignal<bool>,
    /// Set true on the first `app_state` message — used by the app shell
    /// to make a one-shot startup decision (e.g. default to Profiles tab
    /// when KStars isn't running).
    pub kstars_state_known: RwSignal<bool>,
    /// Generic INDI property mirror for the Devices tab, keyed by device
    /// name. The Vec preserves KStars definition order (drives group
    /// ordering in the UI). Populated lazily by `device_get` when a device
    /// is selected in the Devices tab, then kept fresh by compact
    /// `device_property_get` pushes (subscribe-all) merged in place.
    pub indi_properties: RwSignal<std::collections::HashMap<String, Vec<IndiProperty>>>,
    /// Per-device INFO/WARNING/ERROR lines from `device_message` pushes,
    /// newest last, capped at 100 per device.
    pub indi_messages: RwSignal<std::collections::HashMap<String, Vec<String>>>,
    /// Active modal dialog pushed by KStars (`dialog_get_info`). Holds the
    /// raw payload `{title, message, icon, timeout, buttons:[..], default}`
    /// while a dialog is open; `None` when the dialog is dismissed (KStars
    /// sends an empty `{}` payload on close). The web responds via
    /// `dialog_get_response {button: "<label>"}` to unblock KStars.
    pub active_dialog: RwSignal<Option<serde_json::Value>>,
    /// Last reply to a file load/save the browser asked for (Files › Planning,
    /// Save schedule). Set on every reply, so the same answer twice still fires.
    pub file_reply: RwSignal<Option<FileReply>>,

    // ── junos-guider (`guider_*`, the native Guide tab) ──────────────────
    // One signal per piece, so a guide step does not clone the settings and
    // a settings echo does not redraw the drift plot.
    /// The daemon's state; `None` when there is none (`attached:false`, or
    /// the /ws socket dropped), which keeps the Guide tab on Ekos.
    pub guider_state: RwSignal<Option<GuiderStatusData>>,
    /// `GuideStep` events of the last 300 s before the newest (at most 2000).
    pub guider_steps: RwSignal<Vec<GuiderStep>>,
    pub guider_markers: RwSignal<Vec<GuiderMarker>>,
    /// App-state changes, for the drift plot's ribbon.
    pub guider_states: RwSignal<Vec<GuideStateSample>>,
    /// The current (or last) calibration's steps.
    pub guider_cal_steps: RwSignal<Vec<GuiderCalStep>>,
    // The sheets' snapshots, read by key like `guide_settings`.
    pub guider_calibration: RwSignal<serde_json::Value>,
    pub guider_settings: RwSignal<serde_json::Value>,
    pub guider_profiles: RwSignal<serde_json::Value>,
    pub guider_devices: RwSignal<serde_json::Value>,
    pub guider_darks: RwSignal<serde_json::Value>,
    pub guider_ga: RwSignal<serde_json::Value>,
    pub guider_pa: RwSignal<serde_json::Value>,
    pub guider_tools: RwSignal<serde_json::Value>,
    /// Newest first, at most 50.
    pub guider_alerts: RwSignal<Vec<GuiderAlert>>,
    /// The guide log's INFO and calibration lines, newest first, at most 200.
    pub guider_log: RwSignal<Vec<String>>,
    /// The latest `+J` preview.
    pub guider_frame: RwSignal<Option<GuiderFrame>>,
    /// `guider_rpc` calls waiting for their `guider_rpc_result`
    /// (`ws_helpers::guider_rpc`).
    pub guider_pending: GuiderPending,

    // ── junos scheduler (`junos_sched_*`, junos-server's own scheduler) ──
    // Raw payloads: the Scheduler tab's Junos mode reads them by key.
    /// The plan (`junos_sched_plan {plan}`), `Null` until the relay sends it.
    pub sched_plan: RwSignal<serde_json::Value>,
    /// The run (`junos_sched_state`): run state, links, active step, jobs,
    /// alerts.
    pub sched_state: RwSignal<serde_json::Value>,
    /// The calibration library (`junos_sched_library`).
    pub sched_library: RwSignal<serde_json::Value>,
    /// The log lines `[{t, level, job, step, code, text}]` in the order the
    /// relay keeps them, `junos_sched_event`s appended; at most 300.
    pub sched_log: RwSignal<serde_json::Value>,
    /// `junos_sched_reply {req, ok, errors, rev}` by `req`, the last 20.
    pub sched_replies: RwSignal<Vec<(String, serde_json::Value)>>,
}

/// The `guider_rpc` calls in flight, by id, each with the signal its reply
/// goes to.
pub type GuiderPending = StoredValue<HashMap<String, RwSignal<Option<GuiderReply>>>>;

/// How far back the guider's series reach, before their newest sample.
const GUIDER_WINDOW_MS: f64 = 300_000.0;

/// Keep the samples of the window before `newest_ms`, at most `cap` of them.
/// The window hangs on the daemon's timestamps, never the phone's clock.
fn prune_window<T>(v: &mut Vec<T>, newest_ms: f64, t_ms: impl Fn(&T) -> f64, cap: usize) {
    let old = v.iter().take_while(|x| t_ms(x) < newest_ms - GUIDER_WINDOW_MS).count();
    v.drain(..old.max(v.len().saturating_sub(cap)));
}

/// [`prune_window`] for the app states, keeping the last one before the
/// window: the state in force at its start, so the ribbon starts filled.
fn prune_states(v: &mut Vec<GuideStateSample>, newest_ms: f64) {
    let old = v.iter().take_while(|s| s.t_ms < newest_ms - GUIDER_WINDOW_MS).count();
    v.drain(..old.saturating_sub(1).max(v.len().saturating_sub(256)));
}

impl DeviceStore {
    /// Resolve the optical train assigned to an Ekos module by its
    /// `ProfileSettings` enum key ("1"=Capture, "2"=Focus, "3"=Mount,
    /// "4"=Guide, "5"=Align), reading the per-module map from
    /// `module_trains` (`train_get_profiles`). Falls back to the first train
    /// when the module has no explicit assignment yet. Untracked read — for
    /// use in the non-reactive timer loops in `retry.rs`.
    pub(super) fn module_train_untracked(&self, key: &str) -> Option<OpticalTrain> {
        let trains = self.optical_trains.get_untracked();
        let id = self
            .module_trains
            .with_untracked(|m| m.get(key).and_then(|v| v.as_i64()));
        id.and_then(|id| trains.iter().find(|t| t.id == id).cloned())
            .or_else(|| trains.first().cloned())
    }

    /// Whether a `device_property_*` payload from `device` is the capture
    /// camera's: the Capture train's camera, else the one already seeded, else
    /// any (trains not known yet).
    fn is_capture_camera(&self, device: &str) -> bool {
        self.module_train_untracked("1")
            .map(|t| t.camera)
            .filter(|c| !c.is_empty() && c != "--")
            .or_else(|| {
                self.camera_status
                    .with_untracked(|o| o.as_ref().map(|c| c.device.clone()))
                    .filter(|d| !d.is_empty())
            })
            .map_or(true, |c| c == device)
    }

    /// Same for the filter wheel: the Capture train's wheel, else the one
    /// `ws/mod.rs` seeded, else any. Without it a second wheel browsed in
    /// the Devices tab (which subscribes to all its properties) overwrote
    /// the names and the slot.
    fn is_capture_wheel(&self, device: &str) -> bool {
        self.module_train_untracked("1")
            .map(|t| t.filterwheel)
            .filter(|w| !w.is_empty() && w != "--")
            .or_else(|| {
                self.filter_wheel_status
                    .with_untracked(|o| o.as_ref().map(|f| f.device.clone()))
                    .filter(|d| !d.is_empty())
            })
            .map_or(true, |w| w == device)
    }

    /// True when `device` is the Mount train's mount (or no mount is known
    /// yet): the Devices tab may subscribe to another telescope device.
    fn is_mount(&self, device: &str) -> bool {
        self.module_train_untracked("3")
            .map(|t| t.mount)
            .filter(|m| !m.is_empty() && m != "--")
            .or_else(|| {
                self.mount_status
                    .with_untracked(|o| o.as_ref().map(|m| m.device.clone()))
                    .filter(|d| !d.is_empty())
            })
            .map_or(true, |m| m == device)
    }

    pub(super) fn new() -> Self {
        Self {
            connected: RwSignal::new(false),
            online: RwSignal::new(false),
            mount_fast_poll: RwSignal::new(true),
            home_dir: RwSignal::new(String::new()),
            mount_status: RwSignal::new(None),
            camera_status: RwSignal::new(None),
            filter_wheel_status: RwSignal::new(None),
            filter_manager: RwSignal::new(None),
            flat_sync_focus: RwSignal::new(None),
            filter_offsets: RwSignal::new(None),
            filter_offsets_progress: RwSignal::new(None),
            filter_offsets_phase: RwSignal::new(BfoPhase::Idle),
            telescope_settings: RwSignal::new(TelescopeSettingsData::default()),
            optical_trains: RwSignal::new(Vec::new()),
            scopes: RwSignal::new(Vec::new()),
            devices: RwSignal::new(Vec::new()),
            site: RwSignal::new(None),
            module_trains: RwSignal::new(serde_json::Value::Null),
            focus_status: RwSignal::new(None),
            focus_settings: RwSignal::new(serde_json::Value::Null),
            focus_preview_url: RwSignal::new(None),
            focus_stars: RwSignal::new(None),
            focus_hfr_history: RwSignal::new(Vec::new()),
            abins_status: RwSignal::new(None),
            abins_result: RwSignal::new(None),
            abins_settings: RwSignal::new(serde_json::Value::Null),
            capture_status: RwSignal::new(CaptureStatusData::default()),
            capture_settings: RwSignal::new(serde_json::Value::Null),
            capture_sequence: RwSignal::new(serde_json::Value::Null),
            capture_preview_url: RwSignal::new(None),
            capture_preview_stats: RwSignal::new(None),
            polar_state: RwSignal::new(PolarStateData::default()),
            align_settings: RwSignal::new(serde_json::Value::Null),
            align_solution: RwSignal::new(AlignSolutionData::default()),
            align_preview_url: RwSignal::new(None),
            align_frame_pending: StoredValue::new(None),
            guide_status: RwSignal::new(None),
            guide_settings: RwSignal::new(serde_json::Value::Null),
            dark_library_settings: RwSignal::new(serde_json::Value::Null),
            options: RwSignal::new(serde_json::Value::Null),
            stellarsolver_profiles: RwSignal::new(Vec::new()),
            guide_preview_url: RwSignal::new(None),
            scheduler_status: RwSignal::new(SchedulerStatusData::default()),
            scheduler_settings: RwSignal::new(serde_json::Value::Null),
            scheduler_jobs: RwSignal::new(Vec::new()),
            mosaic_tiles: RwSignal::new(None),
            horizon: RwSignal::new(None),
            livestacker_state: RwSignal::new(None),
            livestacker_settings: RwSignal::new(serde_json::Value::Null),
            stack_preview_url: RwSignal::new(None),
            profiles: RwSignal::new(Vec::new()),
            selected_profile: RwSignal::new(None),
            running_profile: RwSignal::new(None),
            drivers: RwSignal::new(Vec::new()),
            kstars_running: RwSignal::new(false),
            phd2_running: RwSignal::new(false),
            junos_guider_running: RwSignal::new(false),
            kstars_state_known: RwSignal::new(false),
            indi_properties: RwSignal::new(std::collections::HashMap::new()),
            indi_messages: RwSignal::new(std::collections::HashMap::new()),
            active_dialog: RwSignal::new(None),
            file_reply: RwSignal::new(None),
            guider_state: RwSignal::new(None),
            guider_steps: RwSignal::new(Vec::new()),
            guider_markers: RwSignal::new(Vec::new()),
            guider_states: RwSignal::new(Vec::new()),
            guider_cal_steps: RwSignal::new(Vec::new()),
            guider_calibration: RwSignal::new(serde_json::Value::Null),
            guider_settings: RwSignal::new(serde_json::Value::Null),
            guider_profiles: RwSignal::new(serde_json::Value::Null),
            guider_devices: RwSignal::new(serde_json::Value::Null),
            guider_darks: RwSignal::new(serde_json::Value::Null),
            guider_ga: RwSignal::new(serde_json::Value::Null),
            guider_pa: RwSignal::new(serde_json::Value::Null),
            guider_tools: RwSignal::new(serde_json::Value::Null),
            guider_alerts: RwSignal::new(Vec::new()),
            guider_log: RwSignal::new(Vec::new()),
            guider_frame: RwSignal::new(None),
            guider_pending: StoredValue::new(HashMap::new()),
            sched_plan: RwSignal::new(serde_json::Value::Null),
            sched_state: RwSignal::new(serde_json::Value::Null),
            sched_library: RwSignal::new(serde_json::Value::Null),
            sched_log: RwSignal::new(serde_json::Value::Array(Vec::new())),
            sched_replies: RwSignal::new(Vec::new()),
        }
    }

    /// Forget the daemon: no state, every `guider_*` series and snapshot
    /// emptied, every pending `guider_rpc` failed. On the relay's
    /// `guider_state {attached:false}` and when the /ws socket drops
    /// (`ws/mod.rs`), the replies of both being lost.
    pub(super) fn guider_detach(&self) {
        self.guider_state.set(None);
        self.guider_steps.set(Vec::new());
        self.guider_markers.set(Vec::new());
        self.guider_states.set(Vec::new());
        self.guider_cal_steps.set(Vec::new());
        for s in [
            self.guider_calibration,
            self.guider_settings,
            self.guider_profiles,
            self.guider_devices,
            self.guider_darks,
            self.guider_ga,
            self.guider_pa,
            self.guider_tools,
        ] {
            s.set(serde_json::Value::Null);
        }
        self.guider_alerts.set(Vec::new());
        self.guider_log.set(Vec::new());
        self.guider_frame.set(None);
        let pending = self.guider_pending.try_update_value(std::mem::take).unwrap_or_default();
        for reply in pending.into_values() {
            reply.set(Some(Err(GuiderRpcError {
                code: GuiderRpcError::LOST,
                message: "connection to the guider lost".into(),
            })));
        }
    }

    /// `guider_history {events, states}`: the daemon's last 300 s, which
    /// replaces the series (it is replayed by the relay and re-sent on
    /// `get_history`, so it may repeat what the browser already holds).
    fn guider_history(&self, payload: &serde_json::Value) {
        let (mut steps, mut markers, mut cal) = (Vec::new(), Vec::new(), Vec::new());
        for ev in payload["events"].as_array().into_iter().flatten() {
            match ev["Event"].as_str().unwrap_or_default() {
                "GuideStep" => steps.extend(GuiderStep::from_event(ev)),
                "Calibrating" => cal.extend(GuiderCalStep::from_event(ev)),
                "StartCalibration" => cal.clear(),
                _ => {}
            }
            markers.extend(GuiderMarker::from_event(ev));
        }
        let mut states: Vec<GuideStateSample> = payload["states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| {
                Some(GuideStateSample {
                    t_ms: s["Timestamp"].as_f64()? * 1000.0,
                    status: s["app_state"].as_str()?.to_string(),
                })
            })
            .collect();
        let newest = [steps.last().map(|s: &GuiderStep| s.t_ms), markers.last().map(|m: &GuiderMarker| m.t_ms)]
            .into_iter()
            .flatten()
            .chain(states.last().map(|s| s.t_ms))
            .fold(f64::NEG_INFINITY, f64::max);
        prune_window(&mut steps, newest, |s| s.t_ms, 2000);
        prune_window(&mut markers, newest, |m| m.t_ms, 200);
        prune_states(&mut states, newest);
        self.guider_steps.set(steps);
        self.guider_markers.set(markers);
        self.guider_states.set(states);
        self.guider_cal_steps.set(cal);
    }

    /// A PHD2 event (`guider_event`): a guide step, a calibration step or a
    /// marker for the drift plot; the rest is the state's business.
    fn guider_event(&self, ev: &serde_json::Value) {
        match ev["Event"].as_str().unwrap_or_default() {
            "GuideStep" => {
                if let Some(step) = GuiderStep::from_event(ev) {
                    let t = step.t_ms;
                    self.guider_steps.update(|v| {
                        v.push(step);
                        prune_window(v, t, |s| s.t_ms, 2000);
                    });
                    // Markers age with the steps; touch them only when one
                    // falls out, so their readers don't rerun every frame.
                    if self.guider_markers.with_untracked(|v| v.first().is_some_and(|m| m.t_ms < t - GUIDER_WINDOW_MS)) {
                        self.guider_markers.update(|v| prune_window(v, t, |m| m.t_ms, 200));
                    }
                }
            }
            "Calibrating" => {
                if let Some(step) = GuiderCalStep::from_event(ev) {
                    self.guider_cal_steps.update(|v| {
                        v.push(step);
                        let over = v.len().saturating_sub(200);
                        v.drain(..over);
                    });
                }
            }
            "StartCalibration" => self.guider_cal_steps.set(Vec::new()),
            _ => {}
        }
        if let Some(m) = GuiderMarker::from_event(ev) {
            let t = m.t_ms;
            self.guider_markers.update(|v| {
                v.push(m);
                prune_window(v, t, |m| m.t_ms, 200);
            });
        }
    }

    /// Upsert one INDI property payload into `indi_properties` (generic
    /// mirror for the Devices tab). Full payloads (non-compact — detected by
    /// the top-level `label` KStars only adds in that mode, indistd.cpp:1709)
    /// replace the record; compact ones merge element values into the
    /// existing record, or insert a label-less record when the property is
    /// still unknown (push arriving before `device_get`).
    fn upsert_indi_property(&self, payload: &serde_json::Value) {
        let Some(device) = payload["device"].as_str().filter(|d| !d.is_empty()) else {
            return;
        };
        let Some(name) = payload["name"].as_str().filter(|n| !n.is_empty()) else {
            return;
        };
        let is_full = payload["label"].is_string();
        self.indi_properties.update(|m| {
            let props = m.entry(device.to_string()).or_default();
            let idx = props.iter().position(|p| p.name == name);
            match idx {
                Some(i) if !is_full => props[i].merge_compact(payload),
                _ => {
                    if let Some(parsed) = IndiProperty::from_json(payload) {
                        match idx {
                            Some(i) => props[i] = parsed,
                            None => props.push(parsed),
                        }
                    }
                }
            }
        });
    }

    pub(super) fn apply_ekos_event(&self, type_str: &str, payload: &serde_json::Value) {
        match type_str {
            "file_default_path" => {
                if let Some(s) = payload.as_str() {
                    if !s.is_empty() {
                        self.home_dir.set(s.to_string());
                    }
                }
            }

            // KStars' observer site, answered from our `astro_get_location`
            // prime on connect. Adopted as the authoritative planetarium
            // location (see the Effect in main.rs). Not gated on Ekos-online.
            "astro_get_location" => {
                if payload.is_object() {
                    self.site.set(Some(SiteInfo::from_json(payload)));
                }
            }

            // KStars' Artificial Horizon regions (an array payload). Not
            // gated on Ekos-online (message.cpp:416).
            "artificial_horizon_get" => {
                if let Some(mask) = crate::horizon::HorizonMask::from_reply(payload) {
                    self.horizon.set(Some(mask));
                }
            }

            "new_connection_state" => {
                let connected = payload["connected"].as_bool().unwrap_or(false);
                let online = payload["online"].as_bool().unwrap_or(false);
                self.connected.set(connected);
                self.online.set(connected && online);
                if let Some(h) = payload["home_dir"].as_str() {
                    if !h.is_empty() {
                        self.home_dir.set(h.to_string());
                    }
                }
                if !connected {
                    self.mount_status.set(None);
                    self.camera_status.set(None);
                    self.filter_wheel_status.set(None);
                    self.filter_manager.set(None);
                    self.flat_sync_focus.set(None);
                    self.filter_offsets.set(None);
                    self.filter_offsets_progress.set(None);
                    self.filter_offsets_phase.set(BfoPhase::Idle);
                    self.focus_status.set(None);
                    self.focus_preview_url.set(None);
                    self.focus_hfr_history.set(Vec::new());
                    self.abins_status.set(None);
                    self.abins_result.set(None);
                    self.polar_state.set(PolarStateData::default());
                    self.align_settings.set(serde_json::Value::Null);
                    self.stellarsolver_profiles.set(Vec::new());
                    self.align_solution.set(AlignSolutionData::default());
                    self.align_preview_url.set(None);
                    self.align_frame_pending.set_value(None);
                    self.guide_status.set(None);
                    self.guide_preview_url.set(None);
                    // guide_settings / options left intact so the
                    // Guide tab doesn't flicker between blank and populated
                    // on transient disconnects.
                    self.scheduler_status.set(SchedulerStatusData::default());
                    self.scheduler_jobs.set(Vec::new());
                    self.mosaic_tiles.set(None);
                    self.livestacker_state.set(None);
                    self.stack_preview_url.set(None);
                    self.indi_properties.set(std::collections::HashMap::new());
                    self.indi_messages.set(std::collections::HashMap::new());
                }
            }

            // KStars device inventory (message.cpp:342). Payload is an array
            // of `{name, connected, version, interface}` — `interface` is an
            // INDI driver-interface bitfield (libindi/basedevice.h). Retained
            // for the rig (optical-train) editor's per-role dropdowns.
            "get_devices" => {
                if let Some(arr) = payload.as_array() {
                    self.devices
                        .set(arr.iter().map(DeviceInfo::from_json).collect());
                }
            }

            "mount_get_all_settings" => {
                // Reply to our `mount_get_all_settings` request, also sent
                // (debounced) after a `mount_set_all_settings`. Payload is the
                // full Mount widget map; we only care about the meridian-flip
                // pair. Cf. message.cpp:604-608 (sendMountSettings).
                self.mount_status.update(|opt| {
                    let ms = opt.get_or_insert_with(MountStatusData::default);
                    if let Some(b) = payload["executeMeridianFlip"].as_bool() {
                        ms.meridian_flip_enabled = Some(b);
                    }
                    if let Some(v) = payload["meridianFlipOffsetDegrees"].as_f64() {
                        ms.meridian_flip_offset_deg = Some(v);
                    }
                });
            }

            "new_mount_state" => {
                self.mount_status.update(|opt| {
                    let ms = opt.get_or_insert_with(MountStatusData::default);
                    if let Some(dev) = payload["device"].as_str() {
                        if !dev.is_empty() {
                            ms.device = dev.to_string();
                        }
                    }
                    // KStars' states, untranslated (indimount.cpp:30-33), the
                    // manual move with its direction after it ("Moving NE",
                    // :1376). A word we don't know is a translated status
                    // (sendModuleState sends the LED text, message.cpp:3278):
                    // keep the flags.
                    if let Some(status) = payload["status"].as_str() {
                        let word = status.split_whitespace().next().unwrap_or("").to_lowercase();
                        let known = matches!(word.as_str(),
                            "idle" | "moving" | "slewing" | "tracking" | "parking" | "parked" | "error");
                        if known {
                            ms.slewing = word == "slewing";
                            ms.tracking = word == "tracking";
                            ms.parked = word == "parked";
                            ms.parking = word == "parking";
                            ms.moving = word == "moving";
                        }
                        ms.connected = true;
                    }
                    // KStars sends RA and Dec in degrees.
                    if let Some(ra_deg) = payload["ra"].as_f64() {
                        ms.ra_h = Some(ra_deg / 15.0);
                    }
                    if let Some(dec) = payload["de"].as_f64() {
                        ms.dec_deg = Some(dec);
                    }
                    // HA in degrees (manager.cpp:3189). Sent with the coord
                    // payload and throttled to 1 s (message.cpp:2552).
                    if let Some(ha) = payload["ha"].as_f64() {
                        ms.ha_deg = Some(ha);
                    }
                    // Pier side: -1/0/1 per kstars/indi/indimount.h:39.
                    // Emitted standalone on pierSideChanged (manager.cpp:2698).
                    if let Some(p) = payload["pierSide"].as_i64() {
                        ms.pier_side = Some(p as i32);
                    }
                    // Az/Alt and J2000 coords come with the throttled coord payload.
                    if let Some(v) = payload["az"].as_f64() {
                        ms.az_deg = Some(v);
                    }
                    if let Some(v) = payload["at"].as_f64() {
                        ms.alt_deg = Some(v);
                    }
                    if let Some(v) = payload["ra0"].as_f64() {
                        ms.ra0_h = Some(v / 15.0);
                    }
                    if let Some(v) = payload["de0"].as_f64() {
                        ms.dec0_deg = Some(v);
                    }
                    // Slew rate index, target name, and info banners.
                    if let Some(v) = payload["slewRate"].as_i64() {
                        ms.slew_rate = Some(v as i32);
                    }
                    if let Some(v) = payload["target"].as_str() {
                        if !v.is_empty() {
                            ms.target = v.to_string();
                        }
                    }
                    // `meridianFlipStatus` is the MeridianFlipMountState enum
                    // (a number); the readable line is `meridianFlipText`
                    // (manager.cpp:2837).
                    if let Some(v) = payload["meridianFlipText"].as_str() {
                        ms.meridian_flip_status = v.to_string();
                    }
                    if let Some(v) = payload["autoParkCountdown"].as_str() {
                        ms.auto_park_countdown = v.to_string();
                    }
                    if let Some(s) = payload["status"].as_str() {
                        ms.status_str = s.to_string();
                    }
                });
            }

            "get_profiles" => {
                // Equipment profile list. Wire shape from message.cpp:1322-1339:
                //   { selectedProfile: "<name>", profiles: [ProfileInfo.toJson, …] }
                if let Some(arr) = payload["profiles"].as_array() {
                    let list: Vec<ProfileInfo> = arr.iter().map(ProfileInfo::from_json).collect();
                    self.profiles.set(list);
                }
                if let Some(s) = payload["selectedProfile"].as_str() {
                    let s = (!s.is_empty()).then(|| s.to_string());
                    // The combo is locked while a profile runs (manager.cpp:280),
                    // so the first answer seen online names the running one.
                    if self.online.get_untracked() && self.running_profile.get_untracked().is_none() {
                        self.running_profile.set(s.clone());
                    }
                    self.selected_profile.set(s);
                }
            }

            "get_drivers" => {
                // INDI driver list. Wire shape: payload is an array of
                // {name, label, binary, version, manufacturer, skel, family}
                // (driverinfo.h:57). We keep only the fields the UI needs.
                if let Some(arr) = payload.as_array() {
                    let list: Vec<DriverInfo> = arr.iter().map(DriverInfo::from_json).collect();
                    self.drivers.set(list);
                }
            }

            "get_scopes" => {
                // OAL scope DB — full list, not just the active one.
                // Shape: [{ id, model, vendor, type, name, focal_length, aperture }].
                if let Some(arr) = payload.as_array() {
                    let scopes: Vec<ScopeInfo> = arr.iter().map(ScopeInfo::from_json).collect();
                    self.scopes.set(scopes);
                }
            }

            "train_get_all" => {
                if let Some(arr) = payload.as_array() {
                    let trains: Vec<OpticalTrain> =
                        arr.iter().map(OpticalTrain::from_json).collect();
                    for t in &trains {
                        debug_log!(
                            "[ws] train: name={:?} mount={:?} scope={:?} camera={:?}",
                            t.name,
                            t.mount,
                            t.scope,
                            t.camera
                        );
                    }
                    // Per-module device names (camera, filterwheel, mount,
                    // focuser, guide camera) are seeded from each module's
                    // assigned train by the bootstrap effect in `ws/mod.rs`,
                    // which resolves `module_trains` → device. Don't seed from
                    // `trains.first()` here — that ignored the assignment.
                    self.optical_trains.set(trains);
                }
            }

            // Per-module train assignment (message.cpp:381). Map keyed by the
            // ProfileSettings enum value as a string ("0".."6"), value = train
            // id. The rig tab resolves ids to names via `optical_trains`.
            "train_get_profiles" => {
                self.module_trains.set(payload.clone());
            }

            // INDI property reply — either a direct get response, or a
            // pushed update from a prior device_property_subscribe.
            // We only consume two properties: CCD_INFO (camera sensor specs)
            // and EQUATORIAL_EOD_COORD (mount RA/Dec fast path).
            "device_property_get" | "device_property_set" => {
                let prop = payload["name"].as_str().unwrap_or("");
                debug_log!(
                    "[ws] recv {} device={} prop={}",
                    type_str,
                    payload["device"].as_str().unwrap_or("?"),
                    prop
                );

                // Generic mirror for the Devices tab — runs before the
                // named-property whitelist below (which stays untouched).
                self.upsert_indi_property(payload);

                // KStars pushes every subscribed device to every browser (the
                // Devices tab subscribes to all of the selected one's
                // properties), so another camera's CCD_* — the guide camera's
                // — must not land on the capture camera: its name keys the
                // sky's measured frame (sky/calib.rs), its geometry the FOV.
                if prop.starts_with("CCD_") {
                    let device = payload["device"].as_str().unwrap_or("");
                    if !self.is_capture_camera(device) {
                        return;
                    }
                    // Name it from any of its properties: a reconnect clears
                    // `camera_status`, and not every camera has CCD_TEMPERATURE.
                    let needs_name = self
                        .camera_status
                        .with_untracked(|o| o.as_ref().map_or(true, |c| c.device != device));
                    if !device.is_empty() && needs_name {
                        self.camera_status.update(|opt| {
                            opt.get_or_insert_with(CameraStatusData::default).device = device.to_string();
                        });
                    }
                }

                if prop == "CCD_INFO" {
                    let max_x = extract_indi_number(payload, "CCD_MAX_X");
                    let max_y = extract_indi_number(payload, "CCD_MAX_Y");
                    let pix_x = extract_indi_number(payload, "CCD_PIXEL_SIZE_X");
                    let pix_y = extract_indi_number(payload, "CCD_PIXEL_SIZE_Y");
                    let pix_any = extract_indi_number(payload, "CCD_PIXEL_SIZE");
                    let pix = pix_x.or(pix_y).or(pix_any);
                    let sw = max_x.map(|v| v as u32);
                    let sh = max_y.map(|v| v as u32);
                    // Diagnostic: dump the raw sensor geometry so a real driver's
                    // (possibly wrong / binned) CCD_INFO can be compared against
                    // KStars' Align FOV readout.
                    debug_log!(
                        "[ws] CCD_INFO device={} max_x={:?} max_y={:?} pix_x={:?} pix_y={:?} pix_any={:?}",
                        payload["device"].as_str().unwrap_or("?"),
                        max_x, max_y, pix_x, pix_y, pix_any
                    );
                    if pix.is_some() || sw.is_some() || sh.is_some() {
                        self.camera_status.update(|opt| {
                            let cs = opt.get_or_insert_with(CameraStatusData::default);
                            if pix.is_some() {
                                cs.pixel_size_um = pix;
                            }
                            if sw.is_some() {
                                cs.sensor_width = sw;
                            }
                            if sh.is_some() {
                                cs.sensor_height = sh;
                            }
                        });
                    }
                } else if prop == "CCD_BINNING" {
                    // Binning factor (HOR_BIN/VER_BIN). Needed to turn a solve's
                    // per-binned-pixel scale into an effective focal length.
                    let bx = extract_indi_number(payload, "HOR_BIN").map(|v| v as u32);
                    let by = extract_indi_number(payload, "VER_BIN").map(|v| v as u32);
                    debug_log!(
                        "[ws] CCD_BINNING device={} hor={:?} ver={:?}",
                        payload["device"].as_str().unwrap_or("?"),
                        bx, by
                    );
                    if bx.is_some() || by.is_some() {
                        self.camera_status.update(|opt| {
                            let cs = opt.get_or_insert_with(CameraStatusData::default);
                            if bx.is_some() {
                                cs.bin_x = bx;
                            }
                            if by.is_some() {
                                cs.bin_y = by;
                            }
                        });
                    }
                } else if prop == "ABS_FOCUS_POSITION" {
                    let pos =
                        extract_indi_number(payload, "FOCUS_ABSOLUTE_POSITION").map(|v| v as i64);
                    if pos.is_some() {
                        self.focus_status.update(|opt| {
                            let fs = opt.get_or_insert_with(FocusStatusData::default);
                            if let Some(dev) = payload["device"].as_str() {
                                if !dev.is_empty() {
                                    fs.device = dev.to_string();
                                }
                            }
                            if pos.is_some() {
                                fs.position = pos;
                            }
                        });
                    }
                } else if prop == "FOCUS_TEMPERATURE" {
                    let temp = extract_indi_number(payload, "TEMPERATURE");
                    if temp.is_some() {
                        self.focus_status.update(|opt| {
                            let fs = opt.get_or_insert_with(FocusStatusData::default);
                            if let Some(dev) = payload["device"].as_str() {
                                if !dev.is_empty() {
                                    fs.device = dev.to_string();
                                }
                            }
                            fs.temperature = temp;
                        });
                    }
                } else if prop == "CCD_TEMPERATURE" {
                    let t = extract_indi_number(payload, "CCD_TEMPERATURE_VALUE");
                    if t.is_some() {
                        self.camera_status.update(|opt| {
                            opt.get_or_insert_with(CameraStatusData::default).temperature = t;
                        });
                    }
                } else if prop == "CCD_COOLER" {
                    // `state` is the raw ISState (1 = on), not a string.
                    let on = payload["switches"].as_array()
                        .and_then(|arr| arr.iter().find(|el| el["name"] == "COOLER_ON"))
                        .map(switch_state_from_json);
                    if on.is_some() {
                        self.camera_status.update(|opt| {
                            let cs = opt.get_or_insert_with(CameraStatusData::default);
                            cs.cooler_on = on;
                        });
                    }
                } else if prop == "CCD_CAPTURE_FORMAT"
                    || prop == "CCD_TRANSFER_FORMAT"
                    || prop == "CCD_ISO"
                    || prop == "CCD_FRAME_TYPE"
                {
                    // Switch property — option list comes from element labels
                    // (compact:false). See indicamera.cpp:141 for the canonical
                    // example: m_CaptureFormats is built from getLabel(). KStars
                    // matches sequence values against these labels, never names.
                    let switches: &[serde_json::Value] = payload["switches"].as_array().map_or(&[], Vec::as_slice);
                    let labels: Vec<String> = switches.iter()
                        .filter_map(|el| el["label"].as_str().filter(|l| !l.is_empty()))
                        .map(str::to_string)
                        .collect();
                    // Subscription pushes are compact (no labels): keep the labels
                    // we have rather than swapping in the switch names.
                    let compact = labels.len() != switches.len();
                    let names: Vec<String> = switches.iter()
                        .filter_map(|el| el["name"].as_str().filter(|n| !n.is_empty()))
                        .map(str::to_string)
                        .collect();
                    // ISS_ON is 1 (`switchToJson` sends the raw ISState).
                    let on = switches.iter().position(|el| el["state"].as_i64() == Some(1));
                    if !switches.is_empty() {
                        self.camera_status.update(|opt| {
                            let cs = opt.get_or_insert_with(CameraStatusData::default);
                            let list = match prop {
                                "CCD_CAPTURE_FORMAT" => &mut cs.capture_format_options,
                                "CCD_TRANSFER_FORMAT" => &mut cs.transfer_format_options,
                                "CCD_ISO" => &mut cs.iso_options,
                                _ => &mut cs.frame_type_options,
                            };
                            if !compact {
                                *list = labels;
                            } else if list.len() != switches.len() && !names.is_empty() {
                                *list = names;
                            }
                            if prop == "CCD_CAPTURE_FORMAT" {
                                if let Some(cur) = on.and_then(|i| list.get(i)).cloned() {
                                    cs.capture_format = Some(cur);
                                }
                            }
                        });
                    }
                } else if (prop == "FILTER_NAME" || prop == "FILTER_SLOT")
                    && payload["device"].as_str().is_some_and(|d| !d.is_empty() && !self.is_capture_wheel(d))
                {
                    // Another wheel's property (Devices tab) — not ours.
                } else if prop == "FILTER_NAME" {
                    // Text property — `texts:[{name, text}, …]`. The `text`
                    // field is the user-visible filter label (e.g. "Ha", "OIII").
                    let mut names: Vec<String> = Vec::new();
                    if let Some(arr) = payload["texts"].as_array() {
                        for el in arr {
                            if let Some(s) = el["text"].as_str() {
                                names.push(s.to_string());
                            }
                        }
                    }
                    if !names.is_empty() {
                        self.filter_wheel_status.update(|opt| {
                            let fs = opt.get_or_insert_with(FilterWheelStatusData::default);
                            if let Some(dev) = payload["device"].as_str() {
                                if !dev.is_empty() {
                                    fs.device = dev.to_string();
                                }
                            }
                            fs.filter_names = names;
                        });
                    }
                } else if prop == "FILTER_SLOT" {
                    let slot = extract_indi_number(payload, "FILTER_SLOT_VALUE").map(|v| v as i32);
                    if slot.is_some() {
                        self.filter_wheel_status.update(|opt| {
                            let fs = opt.get_or_insert_with(FilterWheelStatusData::default);
                            if let Some(dev) = payload["device"].as_str() {
                                if !dev.is_empty() {
                                    fs.device = dev.to_string();
                                }
                            }
                            fs.current_slot = slot;
                        });
                    }
                } else if prop == "TELESCOPE_SLEW_RATE"
                    && payload["device"].as_str().is_some_and(|d| self.is_mount(d))
                {
                    // The driver's own rates: Ekos' `mount_set_slew_rate {rate}`
                    // and `slewRate` are an index into this switch
                    // (indimount.cpp:1213), whose count and labels vary by driver.
                    let switches: &[serde_json::Value] = payload["switches"].as_array().map_or(&[], Vec::as_slice);
                    let labels: Vec<String> = switches.iter()
                        .filter_map(|el| el["label"].as_str().filter(|l| !l.is_empty()))
                        .map(str::to_string)
                        .collect();
                    // Subscription pushes are compact (no labels): they only
                    // move the ON index. Element names are never shown — they
                    // would end the label fetch (`slew_rates` non-empty) and
                    // stay. A compact list of another length means the driver
                    // redefined the switch: drop the labels so they are fetched
                    // again.
                    let compact = labels.len() != switches.len();
                    let on = switches.iter().position(|el| el["state"].as_i64() == Some(1));
                    if !switches.is_empty() {
                        self.mount_status.update(|opt| {
                            let ms = opt.get_or_insert_with(MountStatusData::default);
                            if !compact {
                                ms.slew_rates = labels;
                            } else if ms.slew_rates.len() != switches.len() {
                                ms.slew_rates.clear();
                            }
                            if let Some(i) = on {
                                ms.slew_rate = Some(i as i32);
                            }
                        });
                    }
                } else if prop == "EQUATORIAL_EOD_COORD" {
                    // INDI mount coord property: RA in hours, DEC in degrees.
                    let ra_h = extract_indi_number(payload, "RA");
                    let de_d = extract_indi_number(payload, "DEC");
                    if ra_h.is_some() || de_d.is_some() {
                        self.mount_status.update(|opt| {
                            let ms = opt.get_or_insert_with(MountStatusData::default);
                            if let Some(dev) = payload["device"].as_str() {
                                if !dev.is_empty() {
                                    ms.device = dev.to_string();
                                }
                            }
                            if ra_h.is_some() {
                                ms.ra_h = ra_h;
                            }
                            if de_d.is_some() {
                                ms.dec_deg = de_d;
                            }
                        });
                    }
                }
            }

            // Full property enumeration for one device (Devices tab).
            // Reply to `device_get` — payload `{device, properties:[...]}`,
            // each entry non-compact (message.cpp:1680).
            "device_get" => {
                let Some(device) = payload["device"].as_str().filter(|d| !d.is_empty()) else {
                    return;
                };
                let props: Vec<IndiProperty> = payload["properties"]
                    .as_array()
                    .map(|arr| arr.iter().filter_map(IndiProperty::from_json).collect())
                    .unwrap_or_default();
                let device = device.to_string();
                self.indi_properties.update(|m| {
                    m.insert(device, props);
                });
            }

            // New INDI property defined after initial enumeration — payload
            // is a full non-compact property object (message.cpp:2738).
            "device_property_add" => {
                self.upsert_indi_property(payload);
            }

            // INDI property deleted — payload `{device, name}` (message.cpp:2757).
            "device_property_remove" => {
                let (Some(device), Some(name)) =
                    (payload["device"].as_str(), payload["name"].as_str())
                else {
                    return;
                };
                self.indi_properties.update(|m| {
                    if let Some(props) = m.get_mut(device) {
                        props.retain(|p| p.name != name);
                    }
                });
            }

            // Driver INFO/WARNING/ERROR log line — payload `{device, message}`
            // (message.cpp:2769, gated on ekosLiveNotifications in KStars).
            "device_message" => {
                let (Some(device), Some(msg)) =
                    (payload["device"].as_str(), payload["message"].as_str())
                else {
                    return;
                };
                let device = device.to_string();
                let msg = msg.to_string();
                self.indi_messages.update(|m| {
                    let log = m.entry(device).or_default();
                    log.push(msg);
                    if log.len() > 100 {
                        let excess = log.len() - 100;
                        log.drain(0..excess);
                    }
                });
            }

            // Focus module state. Partial payloads: any subset of
            // {status, hfr, pos, log, focusAdvisorMessage, focusAdvisorStage,
            //  focusinitHFRPlot, title}. See kstars manager.cpp:2530+ for the
            // emission sites.
            "new_focus_state" => {
                let hfr = payload["hfr"].as_f64();
                // KStars sends `pos: -1` for relative focusers, which have no
                // absolute position (focus.cpp:2881). Normalise the sentinel
                // away here, at the wire boundary, so no consumer has to know
                // about it: the chart then falls back to sample index instead
                // of plotting a column at -1, and the header shows "—" rather
                // than "Position: -1". Note `>= 0` — position 0 is legal.
                let pos = payload["pos"]
                    .as_i64()
                    .or_else(|| payload["pos"].as_f64().map(|v| v as i64))
                    .filter(|p| *p >= 0);

                // Detect the start of a new autofocus run: a transition from a
                // non-running status into a running one ("In Progress" /
                // "Framing", ekos.h:119; autofocus first emits "In Progress",
                // focus.cpp:1395). Clear the HFR history so the chart shows only
                // the new run. Covers both the Start button and scheduler-
                // triggered runs. Done before the push below so the run's first
                // sample survives.
                let is_running = |s: &str| {
                    let s = s.to_lowercase();
                    s.contains("progress") || s.contains("framing")
                };
                if let Some(new_status) = payload["status"].as_str() {
                    let prev_running = self
                        .focus_status
                        .with_untracked(|opt| opt.as_ref().map_or(false, |fs| is_running(&fs.status)));
                    if !prev_running && is_running(new_status) {
                        self.focus_hfr_history.set(Vec::new());
                    }
                }
                // KStars' own "clear the plot" signal (manager.cpp:2582). It
                // only fires for autofocus runs, so the status heuristic above
                // stays as the fallback for manual Loop captures.
                if payload["focusinitHFRPlot"].as_bool() == Some(true) {
                    self.focus_hfr_history.set(Vec::new());
                }

                self.focus_status.update(|opt| {
                    let fs = opt.get_or_insert_with(FocusStatusData::default);
                    fs.connected = true;
                    if let Some(s) = payload["status"].as_str() {
                        fs.status = s.to_string();
                    }
                    if let Some(h) = hfr {
                        fs.hfr = Some(h);
                    }
                    if let Some(p) = pos {
                        fs.position = Some(p);
                    }
                    if let Some(l) = payload["log"].as_str() {
                        if !l.is_empty() {
                            fs.log = l.to_string();
                        }
                    }
                    // Human-readable run summary KStars shows above its own
                    // V-curve (manager.cpp:2597); reused as the chart caption.
                    if let Some(t) = payload["title"].as_str() {
                        fs.plot_title = t.to_string();
                    }
                });
                if let Some(h) = hfr {
                    if h > 0.0 && h.is_finite() {
                        let t_ms = web_sys::js_sys::Date::now();
                        self.focus_hfr_history.update(|v| {
                            v.push(HfrSample {
                                t_ms,
                                hfr: h,
                                position: pos,
                            });
                            if v.len() > 200 {
                                let drop = v.len() - 200;
                                v.drain(..drop);
                            }
                        });
                    }
                }
            }

            // Debounced settings snapshot reply (see message.cpp:734).
            "focus_get_all_settings" => {
                self.focus_settings.set(payload.clone());
            }

            // Ekos' Filter Settings table (filtermanager.cpp:952). `{}` when
            // the Capture main camera has no wheel — keep the last table then
            // only if the wheel is gone too, so a transient `{}` during
            // startup doesn't blank the sheet.
            "fm_get_data" => {
                match FilterManagerData::from_json(payload).filter(|d| !d.filters.is_empty()) {
                    Some(d) => self.filter_manager.set(Some(d)),
                    None => {
                        if self.filter_wheel_status.with_untracked(|f| f.as_ref().map_or(true, |f| f.filter_names.is_empty())) {
                            self.filter_manager.set(None);
                        }
                    }
                }
            }

            // Build Filter Offsets table (buildfilteroffsets.cpp:1085). Only
            // ever a reply — the wizard polls it while a run is on.
            "filter_offset_get_all_settings" => {
                if let Some(d) = FilterOffsetsData::from_json(payload) {
                    if d.table_in_edit_mode {
                        self.filter_offsets_phase.set(BfoPhase::Done);
                    } else if !d.has_results() && self.filter_offsets_phase.get_untracked() == BfoPhase::Done {
                        // The desktop dialog re-initialised the table.
                        self.filter_offsets_phase.set(BfoPhase::Idle);
                    }
                    self.filter_offsets.set(Some(d));
                }
            }

            // `{current, total, status}` on every status change; `total == 0`
            // is the remote-stop acknowledgement (buildfilteroffsets.cpp:521).
            "filter_offset_progress" => {
                let prog = FilterOffsetsProgress {
                    current: payload["current"].as_i64().unwrap_or(0),
                    total: payload["total"].as_i64().unwrap_or(0),
                    status: payload["status"].as_str().unwrap_or("").to_string(),
                };
                if prog.total == 0 {
                    self.filter_offsets_phase.set(BfoPhase::Stopped);
                } else if self.filter_offsets_phase.get_untracked() != BfoPhase::Done {
                    self.filter_offsets_phase.set(BfoPhase::Running);
                }
                self.filter_offsets_progress.set(Some(prog));
            }

            // `{filter, newOffset, average}` after each filter's runs — patch
            // the row at once; the next poll brings the full table.
            "filter_offset_calculated" => {
                let Some(name) = payload["filter"].as_str() else { return };
                self.filter_offsets.update(|opt| {
                    let Some(d) = opt.as_mut() else { return };
                    if let Some(row) = d.filters.iter_mut().find(|f| f.filter == name) {
                        if let Some(v) = payload["newOffset"].as_i64() { row.new_offset = v; }
                        if let Some(v) = payload["average"].as_i64() { row.average = v; }
                        row.save = true;
                    }
                });
            }

            // Aberration Inspector (a KStars fork, message.cpp
            // processAbInsCommands). The status is pushed on start, after
            // analysis and at end, sent in `get_states`, and is the reply to
            // `focus_abins_start` — then with `startAccepted`. An accepted
            // start pushes a plain status (running) before that reply.
            "focus_abins_status" => {
                self.abins_status.set(Some(AbInsStatus::from_json(payload)));
            }
            // Pushed once analysed, and the reply to `focus_abins_get_result`
            // (`{"available": false}` before the first run).
            "focus_abins_result" => {
                self.abins_result.set(AbInsResult::from_json(payload));
            }
            // The reply to both `focus_abins_get_all_settings` and
            // `focus_abins_set_all_settings` (the effective values: an
            // invalid key is dropped silently, so the echo is the truth).
            "focus_abins_get_all_settings" => {
                self.abins_settings.set(payload.clone());
            }

            // Camera state: temperature (see message.cpp:446 sendTemperature).
            // Payload is {name, temperature}.
            "new_camera_state" => {
                self.camera_status.update(|opt| {
                    let cs = opt.get_or_insert_with(CameraStatusData::default);
                    if let Some(dev) = payload["name"].as_str() {
                        if !dev.is_empty() {
                            cs.device = dev.to_string();
                        }
                    }
                    if let Some(t) = payload["temperature"].as_f64() {
                        cs.temperature = Some(t);
                    }
                });
            }

            // Capture module status (message.cpp:2567). Partial payloads.
            "new_capture_state" => {
                self.capture_status.update(|c| {
                    if let Some(s) = payload["status"].as_str() {
                        c.status = s.to_string();
                    }
                    if let Some(t) = payload["target"].as_str() {
                        c.target = t.to_string();
                    }
                    if let Some(v) = payload["seqr"].as_i64() {
                        c.seq_total = Some(v);
                    }
                    if let Some(v) = payload["seqv"].as_i64() {
                        c.seq_current = Some(v);
                    }
                    if let Some(v) = payload["ovp"].as_f64() {
                        c.progress = Some(v);
                    }
                    if let Some(s) = payload["seqt"].as_str() {
                        c.seq_remaining_time = s.to_string();
                    }
                    if let Some(s) = payload["ovt"].as_str() {
                        c.overall_remaining_time = s.to_string();
                    }
                    if let Some(v) = payload["expv"].as_f64() {
                        c.exposure_left = Some(v);
                    }
                    if let Some(v) = payload["expr"].as_f64() {
                        c.exposure_total = Some(v);
                    }
                    // The whole log text; "" once cleared (capture.cpp:367).
                    if let Some(l) = payload["log"].as_str() {
                        c.log = l.to_string();
                    }
                });
            }

            "capture_get_all_settings" => {
                self.capture_settings.set(payload.clone());
            }

            "capture_get_sequences" => {
                self.capture_sequence.set(payload.clone());
            }

            // Polar alignment state (PAA). Partial payloads: any subset of
            // {stage, message, enabled, vector, updatedError*}. See
            // kstars/ekos/ekoslive/message.cpp:1157-1263.
            "new_polar_state" => {
                self.polar_state.update(|p| {
                    if let Some(s) = payload["stage"].as_str() {
                        p.stage = s.to_string();
                    }
                    if let Some(m) = payload["message"].as_str() {
                        p.message = m.to_string();
                    }
                    if let Some(e) = payload["enabled"].as_bool() {
                        p.enabled = e;
                    }
                    if let Some(obj) = payload.get("vector").and_then(|v| v.as_object()) {
                        p.vector = Some(PolarVectorData {
                            center_x: obj.get("center_x").and_then(|x| x.as_f64()).unwrap_or(0.0),
                            center_y: obj.get("center_y").and_then(|x| x.as_f64()).unwrap_or(0.0),
                            mag: obj.get("mag").and_then(|x| x.as_f64()).unwrap_or(0.0),
                            pa: obj.get("pa").and_then(|x| x.as_f64()).unwrap_or(0.0),
                            error: obj.get("error").and_then(|x| x.as_f64()).unwrap_or(0.0),
                            az_error: obj.get("azError").and_then(|x| x.as_f64()).unwrap_or(0.0),
                            alt_error: obj.get("altError").and_then(|x| x.as_f64()).unwrap_or(0.0),
                        });
                        // Sent once per run, after the third solve
                        // (polaralignmentassistant.cpp:1019): a previous
                        // run's refresh no longer applies.
                        p.updated_error = None;
                        p.updated_az_error = None;
                        p.updated_alt_error = None;
                    }
                    if let Some(v) = payload.get("updatedError").and_then(|x| x.as_f64()) {
                        p.updated_error = Some(v);
                    }
                    if let Some(v) = payload.get("updatedAZError").and_then(|x| x.as_f64()) {
                        p.updated_az_error = Some(v);
                    }
                    if let Some(v) = payload.get("updatedALTError").and_then(|x| x.as_f64()) {
                        p.updated_alt_error = Some(v);
                    }
                });
            }

            // Align module settings snapshot (reply to align_get_all_settings
            // and echoed after align_set_all_settings). See message.cpp:576-580.
            // Payload is the settings map directly.
            "align_get_all_settings" => {
                self.align_settings.set(payload.clone());
            }

            // The solver option profiles, `{align: [names], focus: [names]}`
            // (message.cpp:481). Only the Align list is used.
            "get_stellarsolver_profiles" => {
                let names = payload["align"].as_array().map(|a| {
                    a.iter().filter_map(|v| v.as_str().map(String::from)).collect()
                }).unwrap_or_default();
                self.stellarsolver_profiles.set(names);
            }

            // Align state. KStars emits this from two places:
            //   - setAlignStatus  → {status}
            //   - setAlignSolution → {solution: {ra.Hours, de.Degrees, PA, pix, fov, ...}}
            // (see message.cpp:927, 943; align.cpp:2351 for the solution map).
            // RA/Dec in the solution are JNow.
            "new_align_state" => {
                if let Some(s) = payload.get("status").and_then(|v| v.as_str()) {
                    let s = s.to_string();
                    self.align_solution.update(|a| {
                        // Record a timeline entry only when the status actually
                        // changes, so the process log stays readable. Bound the
                        // history to the last 200 transitions.
                        let changed = a.history.last().map(|e| e.status != s).unwrap_or(true);
                        if changed {
                            a.history.push(AlignStateSample {
                                t_ms: web_sys::js_sys::Date::now(),
                                status: s.clone(),
                            });
                            if a.history.len() > 200 {
                                let drop = a.history.len() - 200;
                                a.history.drain(0..drop);
                            }
                        }
                        a.status = Some(s);
                    });
                }
                // Full accumulated solver log (manager.cpp:2500 sends getLogText()).
                if let Some(log) = payload.get("log").and_then(|v| v.as_str()) {
                    let log = log.to_string();
                    self.align_solution.update(|a| a.log = log);
                }
                // Remote-solver download progress (manager.cpp:2509).
                if let Some(dp) = payload.get("downloadProgress").and_then(|v| v.as_str()) {
                    let dp = dp.to_string();
                    self.align_solution.update(|a| a.download_progress = Some(dp));
                }
                if let Some(sol) = payload.get("solution").and_then(|v| v.as_object()) {
                    debug_log!(
                        "[ws] new_align_state solution: {}",
                        serde_json::to_string(sol).unwrap_or_default()
                    );
                    let ra_h = sol.get("ra.Hours").and_then(|x| x.as_f64());
                    let de_d = sol.get("de.Degrees").and_then(|x| x.as_f64());
                    let pa = sol.get("PA").and_then(|x| x.as_f64());
                    let pix = sol.get("pix").and_then(|x| x.as_f64());
                    let fov = sol.get("fov").and_then(|x| x.as_str()).and_then(parse_fov_arcmin);
                    if ra_h.is_some() || de_d.is_some() || pa.is_some() || pix.is_some() {
                        self.align_solution.update(|a| {
                            if let Some(v) = ra_h {
                                a.ra_jnow_deg = Some(v * 15.0);
                            }
                            if let Some(v) = de_d {
                                a.dec_jnow_deg = Some(v);
                            }
                            if let Some(v) = pa {
                                a.orientation_deg = Some(v);
                            }
                            if let Some(v) = pix {
                                a.pixscale_arcsec = Some(v);
                            }
                            a.fov_arcmin = fov;
                            a.image = self.align_frame_pending.try_update_value(Option::take).flatten();
                            a.solved_at_ms = Some(web_sys::js_sys::Date::now());
                        });
                    }
                    // Diagnostic for the post-sync mount shift: compare the
                    // solve's JNow RA/Dec against the mount's currently-reported
                    // EQUATORIAL_EOD_COORD and the site lat/long the renderer
                    // uses. If mount≈solve but both sit off the star field →
                    // site/LST; if mount lags the solve by a few degrees →
                    // stale post-sync mount coords (CLAUDE.md pitfalls #4/#5).
                    let (m_ra_h, m_de) = self
                        .mount_status
                        .with_untracked(|o| o.as_ref().map_or((None, None), |m| (m.ra_h, m.dec_deg)));
                    let (site_lat, site_lon) = self
                        .site
                        .with_untracked(|o| o.as_ref().map_or((None, None), |s| (Some(s.latitude), Some(s.longitude))));
                    debug_log!(
                        "[ws] sync-diag solve(JNow) ra_h={:?} de={:?} | mount(EOD) ra_h={:?} de={:?} | site lat={:?} lon={:?}",
                        ra_h, de_d, m_ra_h, m_de, site_lat, site_lon
                    );
                }
            }

            // Guide module status. KStars emits `new_guide_state` from
            // multiple sites (see manager.cpp:2769-2786) with **partial
            // payloads**. Only `setStatus`/`updateGuideStatus` include a
            // `status` field; the other emissions carry just {rarms,derms},
            // {drift_ra,drift_de}, or {log}. So we must treat every field
            // as optional and never reset state from a missing field.
            "new_guide_state" => {
                self.guide_status.update(|opt| {
                    let gs = opt.get_or_insert_with(GuideStatusData::default);
                    gs.connected = true;

                    if let Some(status) = payload["status"].as_str() {
                        if gs.status != status {
                            let t_ms = web_sys::js_sys::Date::now();
                            gs.history.push(GuideStateSample {
                                t_ms,
                                status: status.to_string(),
                            });
                            if gs.history.len() > 256 {
                                let drop = gs.history.len() - 256;
                                gs.history.drain(..drop);
                            }
                            gs.status = status.to_string();
                        }
                    }

                    // Drift + RMS samples — pushed per-frame from
                    // manager.cpp:2664 (updateSigmas) and the
                    // newAxisDelta lambda at :2772-2776.
                    let drift_ra = payload["drift_ra"].as_f64();
                    let drift_de = payload["drift_de"].as_f64();
                    if drift_ra.is_some() || drift_de.is_some() {
                        let t_ms = web_sys::js_sys::Date::now();
                        gs.drift.push(GuideDriftSample {
                            t_ms,
                            ra: drift_ra.unwrap_or(f64::NAN),
                            de: drift_de.unwrap_or(f64::NAN),
                        });
                        if gs.drift.len() > 600 {
                            let drop = gs.drift.len() - 600;
                            gs.drift.drain(..drop);
                        }
                    }
                    if let Some(v) = payload["rarms"].as_f64() {
                        gs.ra_rms = Some(v);
                    }
                    if let Some(v) = payload["derms"].as_f64() {
                        gs.de_rms = Some(v);
                    }

                    if let Some(l) = payload["log"].as_str() {
                        if !l.is_empty() {
                            gs.log = l.to_string();
                        }
                    }
                });
            }

            // Guide settings snapshot — debounced reply to
            // guide_get_all_settings (message.cpp:585-590). Flat widget map.
            "guide_get_all_settings" => {
                // `countSpin` (frames per dark) is a Dark Library widget only.
                if payload.get("countSpin").is_some() {
                    self.dark_library_settings.set(payload.clone());
                } else {
                    self.guide_settings.set(payload.clone());
                }
            }

            // junos-guider, through the relay (`junos-server/src/guider.rs`).
            // `attached:false` is the relay's: the daemon is gone.
            "guider_state" => match GuiderStatusData::from_json(payload) {
                None => self.guider_detach(),
                Some(state) => {
                    if let Some(app) = state.app_state.clone() {
                        let t_ms = state.timestamp * 1000.0;
                        if self.guider_states.with_untracked(|v| v.last().map(|s| &s.status) != Some(&app)) {
                            self.guider_states.update(|v| {
                                v.push(GuideStateSample { t_ms, status: app });
                                prune_states(v, t_ms);
                            });
                        }
                    }
                    self.guider_state.set(Some(state));
                }
            },
            "guider_event" => self.guider_event(payload),
            "guider_history" => self.guider_history(payload),
            "guider_calibration" => self.guider_calibration.set(payload.clone()),
            "guider_settings" => self.guider_settings.set(payload.clone()),
            "guider_profiles" => self.guider_profiles.set(payload.clone()),
            "guider_devices" => self.guider_devices.set(payload.clone()),
            "guider_darks" => self.guider_darks.set(payload.clone()),
            "guider_ga" => self.guider_ga.set(payload.clone()),
            "guider_pa" => self.guider_pa.set(payload.clone()),
            "guider_tools" => self.guider_tools.set(payload.clone()),
            "guider_alert" => {
                let alert = GuiderAlert {
                    t_ms: web_sys::js_sys::Date::now(),
                    kind: payload["Type"].as_str().unwrap_or("info").to_string(),
                    msg: payload["Msg"].as_str().unwrap_or_default().to_string(),
                };
                self.guider_alerts.update(|v| {
                    v.insert(0, alert);
                    v.truncate(50);
                });
            }
            "guider_log" => {
                if let Some(line) = payload["line"].as_str() {
                    self.guider_log.update(|v| {
                        v.insert(0, line.to_string());
                        v.truncate(200);
                    });
                }
            }
            // Every browser gets every reply; only this one's ids are pending.
            "guider_rpc_result" => {
                let id = payload["id"].as_str().unwrap_or_default();
                if let Some(reply) = self.guider_pending.try_update_value(|m| m.remove(id)).flatten() {
                    reply.set(Some(match payload.get("error") {
                        Some(e) => Err(GuiderRpcError {
                            code: e["code"].as_i64().unwrap_or(0),
                            message: e["message"].as_str().unwrap_or_default().to_string(),
                        }),
                        None => Ok(payload["result"].clone()),
                    }));
                }
            }

            // junos-server's scheduler (`junos-server/src/sched.rs`): the
            // stickies the relay replays, the log's deltas, and the replies
            // (every browser gets every reply; a page waits for its `req`).
            "junos_sched_plan" => self.sched_plan.set(payload["plan"].clone()),
            "junos_sched_state" => self.sched_state.set(payload.clone()),
            "junos_sched_library" => self.sched_library.set(payload.clone()),
            "junos_sched_log" => self.sched_log.set(payload["lines"].clone()),
            "junos_sched_event" => self.sched_log.update(|lines| {
                if !lines.is_array() {
                    *lines = serde_json::Value::Array(Vec::new());
                }
                if let Some(v) = lines.as_array_mut() {
                    v.push(payload.clone());
                    let extra = v.len().saturating_sub(300);
                    v.drain(..extra);
                }
            }),
            "junos_sched_reply" => {
                let req = payload["req"].as_str().unwrap_or_default().to_string();
                self.sched_replies.update(|v| {
                    v.retain(|(r, _)| *r != req);
                    v.push((req, payload.clone()));
                    let extra = v.len().saturating_sub(20);
                    v.drain(..extra);
                });
            }

            // Reply to option_get — array of {name, value}, merged into the
            // `options` map so each tab finds what it asked for.
            "option_get" => {
                if let Some(arr) = payload.as_array() {
                    self.options.update(|opt| {
                        let map = match opt {
                            serde_json::Value::Object(m) => m,
                            _ => {
                                *opt = serde_json::Value::Object(serde_json::Map::new());
                                opt.as_object_mut().unwrap()
                            }
                        };
                        for el in arr {
                            let Some(name) = el["name"].as_str() else {
                                continue;
                            };
                            if name == "flatSyncFocus" {
                                if let Some(b) = el["value"].as_bool() {
                                    self.flat_sync_focus.set(Some(b));
                                }
                            }
                            if let Some(v) = el.get("value") {
                                map.insert(name.to_string(), v.clone());
                            }
                        }
                    });
                }
            }

            // Binary media frames come through as JSON after server-side
            // decoding (junos-server/src/kstars_ws.rs:169-198). Metadata is the
            // parsed header; we only consume focus frames (uuid starts with
            // "+F", see kstars media.cpp:752).
            "new_preview_image" => {
                let uuid = payload["metadata"]["uuid"].as_str().unwrap_or("");
                if let Some(b64) = payload["data"].as_str() {
                    let ext = payload["metadata"]["ext"].as_str().unwrap_or("jpg");
                    let mime = if ext == "jpg" {
                        "image/jpeg"
                    } else {
                        "image/png"
                    };
                    let url = format!("data:{};base64,{}", mime, b64);
                    // Frame uuid prefixes come from kstars/ekos/ekoslive/media.cpp:
                    //   "+F" focus (line 752)
                    //   "+A" align / polar align (line 587, 640 — sendUpdatedFrame)
                    //   "+G" guide (line 753)
                    // Everything else → capture preview target.
                    if uuid.starts_with("+F") {
                        self.focus_preview_url.set(Some(url));
                        // Optional server-side star detection (kstars_ws.rs).
                        // Absent on older servers / non-JPEG frames → clear.
                        match payload["stars"].as_array() {
                            Some(arr) => {
                                let stars: Vec<FocusStar> = arr
                                    .iter()
                                    .filter_map(|s| {
                                        Some(FocusStar {
                                            x: s["x"].as_f64()?,
                                            y: s["y"].as_f64()?,
                                            hfr: s["hfr"].as_f64()?,
                                        })
                                    })
                                    .collect();
                                let img_w = payload["star_w"].as_f64().unwrap_or(0.0);
                                let img_h = payload["star_h"].as_f64().unwrap_or(0.0);
                                // `star_scale` (kstars_ws.rs, from KStars'
                                // `metadata.resolution`) converts our
                                // preview-pixel HFR to the frame's own binned
                                // sensor pixels — the unit KStars publishes HFR
                                // in. Reject it when the JPEG isn't a plain
                                // rescale of the frame: with an ImageMosaicMask
                                // active the pixmap is a 3×3 tile montage
                                // (fitsview.cpp:1105), so the aspect ratios
                                // diverge and the star coordinates are wrong
                                // too. The overlay then says "preview px".
                                let sensor_scale = payload["star_scale"]
                                    .as_f64()
                                    .filter(|v| *v > 0.0 && v.is_finite())
                                    .filter(|sx| {
                                        match payload["metadata"]["resolution"]
                                            .as_str()
                                            .and_then(|r| r.split_once('x'))
                                            .and_then(|(_, h)| h.trim().parse::<f64>().ok())
                                        {
                                            Some(res_h) if img_h > 0.0 && res_h > 0.0 => {
                                                let sy = res_h / img_h;
                                                (sx - sy).abs() <= 0.02 * sx.max(sy)
                                            }
                                            _ => false,
                                        }
                                    });
                                self.focus_stars.set(Some(FocusStars {
                                    img_w,
                                    img_h,
                                    stars,
                                    sensor_scale,
                                    kstars_hfr: payload["metadata"]["hfr"]
                                        .as_f64()
                                        .filter(|v| *v > 0.0 && v.is_finite()),
                                }));
                            }
                            None => self.focus_stars.set(None),
                        }
                    } else if uuid.starts_with("+A") {
                        // Only `Media::upload` frames carry `view`; polar-align
                        // refresh/zoom frames (`sendUpdatedFrame`, media.cpp:628)
                        // are cropped, so they don't stand for a solve.
                        let meta = &payload["metadata"];
                        let res = meta["resolution"].as_str().and_then(|r| {
                            let (w, h) = r.split_once('x')?;
                            Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?))
                        });
                        if let (Some(_), Some((width, height))) = (meta["view"].as_str(), res) {
                            if width > 0 && height > 0 {
                                self.align_frame_pending.set_value(Some(AlignFrame {
                                    url: url.clone(),
                                    width,
                                    height,
                                }));
                            }
                        }
                        self.align_preview_url.set(Some(url));
                    } else if uuid.starts_with("+G") {
                        self.guide_preview_url.set(Some(url));
                    } else if uuid.starts_with("+J") {
                        // junos-guider's frame and overlay, from the relay.
                        self.guider_frame.set(Some(GuiderFrame::from_preview(payload, url)));
                    } else if uuid.starts_with("+S") {
                        // The live stack, from the relay (never KStars).
                        self.stack_preview_url.set(Some(url));
                    } else {
                        self.capture_preview_stats.set(parse_frame_stats(&payload["metadata"]));
                        self.capture_preview_url.set(Some(url));
                    }
                }
            }

            // Scheduler status push: {status: int} or {log: string}.
            // Both emitted from manager.cpp:417 and :427 via sendSchedulerStatus.
            "new_scheduler_state" => {
                self.scheduler_status.update(|s| {
                    if let Some(v) = payload["status"].as_i64() {
                        s.status = v;
                    }
                    // The whole log text; "" once cleared (schedulerprocess.cpp:3938).
                    if let Some(l) = payload["log"].as_str() {
                        s.log = l.to_string();
                    }
                });
            }

            // Reply to scheduler_get_jobs — {"jobs": [...]}
            "scheduler_get_jobs" => {
                if let Some(arr) = payload["jobs"].as_array() {
                    // KStars only emits `new_scheduler_state` on transitions, so a
                    // browser that connects after the scheduler started never sees
                    // RUNNING. Recover by inspecting per-job states: SCHEDJOB_BUSY
                    // (3) means the scheduler is actively processing that job.
                    // Only promote when we still hold the default IDLE so a real
                    // PAUSED/ABORTED push isn't overwritten.
                    if self.scheduler_status.with(|s| s.status) == 0
                        && arr.iter().any(|j| j["state"].as_i64() == Some(3))
                    {
                        self.scheduler_status.update(|s| s.status = 2);
                    }
                    self.scheduler_jobs.set(arr.clone());
                }
            }

            // File commands (message.cpp:683, 1205, 1240): `{result, path}`,
            // except the saves.
            "scheduler_load_file" | "capture_load_sequence_file" | "scheduler_save_sequence_file" => {
                self.file_reply.set(Some(FileReply {
                    cmd: type_str.to_string(),
                    ok: payload["result"].as_bool().unwrap_or(false),
                    path: payload["path"].as_str().unwrap_or("").to_string(),
                }));
            }
            // Both answer only once written (capture: the file's text,
            // message.cpp:681-691).
            "scheduler_save_file" | "capture_save_sequence_file" => {
                self.file_reply.set(Some(FileReply { cmd: type_str.to_string(), ok: true, path: String::new() }));
            }

            // Debounced settings reply (message.cpp:623).
            "scheduler_get_all_settings" => {
                self.scheduler_settings.set(payload.clone());
            }

            // Mosaic tile grid pushed by KStars Framing Assistant.
            "new_mosaic_tiles" => {
                self.mosaic_tiles.set(Some(payload.clone()));
            }

            // LiveStacker push: either {state:"..."} or {state:"stacking", ok,
            // frames_stacked, total_frames, mean_snr, min_snr, max_snr}.
            // Merge — preserve previous numeric stats when only state changes.
            // `complete` follows every stack update, a cancel and a failure
            // (FITSView::resetStack), so it only counts while a stack runs;
            // `started` is a fresh stack, `restarted` the next sequence job
            // (its target and filter become the message).
            "new_livestacker_state" => {
                let state = payload["state"].as_str().unwrap_or_default();
                if state == "started" || state == "initialized" {
                    self.stack_preview_url.set(None);
                }
                self.livestacker_state.update(|opt| {
                    let s = opt.get_or_insert_with(LiveStackerState::default);
                    match state {
                        "" => {}
                        "started" | "initialized" => {
                            *s = LiveStackerState { state: state.to_string(), ..Default::default() };
                        }
                        "complete" if matches!(s.state.as_str(), "stopped" | "closed" | "initialized" | "error") => {}
                        "restarted" => {
                            s.state = state.to_string();
                            s.message = match (payload["target"].as_str(), payload["filter"].as_str()) {
                                (Some(t), Some(f)) if !f.is_empty() => Some(format!("{t} \u{00B7} {f}")),
                                (Some(t), _) => Some(t.to_string()),
                                _ => None,
                            };
                            s.frames_stacked = 0;
                            s.total_frames = 0;
                        }
                        // A message belongs to its state (an error's reason).
                        _ => {
                            s.state = state.to_string();
                            s.message = payload["message"].as_str().map(str::to_string);
                        }
                    }
                    if let Some(v) = payload["ok"].as_bool() {
                        s.ok = v;
                    }
                    if let Some(v) = payload["frames_stacked"].as_u64() {
                        s.frames_stacked = v as u32;
                    }
                    if let Some(v) = payload["total_frames"].as_u64() {
                        s.total_frames = v as u32;
                    }
                    if let Some(v) = payload["mean_snr"].as_f64() {
                        s.mean_snr = v;
                    }
                    if let Some(v) = payload["min_snr"].as_f64() {
                        s.min_snr = v;
                    }
                    if let Some(v) = payload["max_snr"].as_f64() {
                        s.max_snr = v;
                    }
                });
            }

            "livestacker_get_all_settings" => {
                self.livestacker_settings.set(payload.clone());
            }

            // junos-server app launcher status: {"kstars":"running"|"stopped",
            // "phd2":"running"|"stopped", "junos_guider":"running"|"stopped"}.
            "app_state" => {
                if let Some(s) = payload["kstars"].as_str() {
                    self.kstars_running.set(s == "running");
                }
                if let Some(s) = payload["phd2"].as_str() {
                    self.phd2_running.set(s == "running");
                }
                if let Some(s) = payload["junos_guider"].as_str() {
                    self.junos_guider_running.set(s == "running");
                }
                self.kstars_state_known.set(true);
            }

            // KStars-side modal dialog (KSMessageBox). Payload schema
            // (kstars/auxiliary/ksmessagebox.cpp:275): {title, message,
            // icon, timeout, buttons:[label,...], default}. When the
            // dialog closes (accepted or rejected) KStars sends an empty
            // `{}` — treat that as a dismiss signal so the web modal
            // disappears in sync with the KStars one. Respond via
            // `dialog_get_response {button: "<label>"}` (mnemonic `&`
            // stripped — see message.cpp:2734 + ksmessagebox.cpp:301).
            "dialog_get_info" => {
                let has_dialog = payload
                    .as_object()
                    .map(|o| o.contains_key("buttons") || o.contains_key("message"))
                    .unwrap_or(false);
                if has_dialog {
                    self.active_dialog.set(Some(payload.clone()));
                } else {
                    self.active_dialog.set(None);
                }
            }

            _ => {}
        }
    }
}

/// Parses the align solution's `fov` text, `"62.3' x 41.5'"` (align_fov.cpp:210,
/// plain `QString::arg` so always a `.` decimal), into (width, height) arcmin —
/// the same split as KStars' own `Align::syncFOV`. `None` unless both are > 0.
fn parse_fov_arcmin(s: &str) -> Option<(f64, f64)> {
    let num = |part: &str| {
        part.trim()
            .trim_matches(|c: char| !c.is_ascii_digit() && c != '.')
            .parse::<f64>()
            .ok()
            .filter(|v| *v > 0.0)
    };
    let (w, h) = s.split_once('x')?;
    Some((num(w)?, num(h)?))
}

/// A capture frame's raw statistics from its media metadata (media.cpp:446).
/// `None` unless all five numbers are there.
fn parse_frame_stats(meta: &serde_json::Value) -> Option<FrameStats> {
    let num = |k: &str| meta[k].as_f64();
    Some(FrameStats {
        median: num("median")?,
        mean: num("mean")?,
        stddev: num("stddev")?,
        min: num("min")?,
        max: num("max")?,
        // Sent as a string (QString::number).
        bpp: meta["bpp"].as_str().and_then(|b| b.parse().ok()).unwrap_or(0),
        shadows: num("shadows").unwrap_or(0.0),
        midtones: num("midtones").unwrap_or(0.5),
        highlights: num("highlights").unwrap_or(1.0),
    })
}
