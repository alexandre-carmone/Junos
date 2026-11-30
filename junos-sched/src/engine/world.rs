//! What the engine knows of KStars and junos-guider: the raw Ekos Live text
//! folded into module states, and the events the steps react to.
//!
//! One KStars message is one `World::apply`; it returns what changed as
//! [`Ev`]s, which the engine hands to the active step. Statuses are kept as
//! KStars' English text (`get_states` and the module signals send the
//! untranslated one; the mount's first word is what counts, CLAUDE.md
//! pitfall 28).

use std::collections::BTreeMap;

use serde_json::Value;

use crate::astro::horizon::HorizonMask;

/// The message types the engine reads; anything else is skipped before
/// parsing (`World::wants`).
const TYPES: &[&str] = &[
    "artificial_horizon_get",
    "new_connection_state",
    "new_capture_state",
    "new_mount_state",
    "new_guide_state",
    "new_focus_state",
    "new_align_state",
    "new_scheduler_state",
    "capture_load_sequence_file",
    "dialog_get_info",
    "device_property_get",
    "astro_get_location",
    "get_profiles",
];

/// What one KStars message changed.
#[derive(Clone, Debug, PartialEq)]
pub enum Ev {
    /// `connected` / `online` may have changed.
    Connection,
    /// A `new_capture_state {status}`.
    Capture(String),
    /// A `{seqv, seqr}` frame count.
    CaptureProgress,
    /// An `{expv, expr}` exposure countdown.
    Exposure,
    /// The `capture_load_sequence_file {result, path}` reply.
    LoadReply { result: bool, path: String },
    /// A `new_mount_state {status}`.
    Mount(String),
    /// A `new_mount_state` with coordinates.
    Coords,
    /// A `new_mount_state {meridianFlipStatus}`.
    Flip(i64),
    /// A `new_guide_state {status}`.
    Guide(String),
    /// A `new_focus_state {status}`.
    Focus(String),
    /// A `new_align_state {status}`.
    Align(String),
    /// Any `new_guide_state` / `new_focus_state` / `new_align_state`
    /// (`"guide"`, `"focus"`, `"align"`): a log line, an HFR, a drift — the
    /// module is alive.
    Activity(&'static str),
    /// `dialog_get_info`: a KStars message box, or `{}` when it closes.
    Dialog(Value),
    /// A `device_property_get` reply or push.
    Prop { device: String, name: String },
    Profiles,
    Scheduler,
    Site,
    /// An `artificial_horizon_get` reply.
    Horizon,
    /// A junos-guider `guider_event`: the PHD2 event's name and payload.
    GuiderEvent { name: String, payload: Value },
    /// junos-guider's link or app state changed.
    GuiderState,
    /// The reply to an `Out::GuiderRpc`.
    GuiderReply { id: String, result: Option<Value>, error: Option<Value> },
}

#[derive(Clone, Debug, Default)]
pub struct World {
    pub attached:   bool,
    pub online:     bool,
    /// `new_capture_state.status`; empty until KStars says.
    pub capture:    String,
    pub seqv:       Option<u32>,
    pub seqr:       Option<u32>,
    pub expv:       Option<f64>,
    pub expr:       Option<f64>,
    /// `new_mount_state.status`, raw.
    pub mount:      String,
    /// J2000 position, degrees.
    pub ra0:        Option<f64>,
    pub de0:        Option<f64>,
    /// `meridianFlipStatus` (`MeridianFlipMountState`): 0 none, 1 planned,
    /// 2 waiting, 3 accepted, 4 running, 5 completed (6, error, is never set).
    pub flip:       i64,
    pub guide:      String,
    pub focus:      String,
    pub align:      String,
    /// KStars' own scheduler state (`SchedulerState`, ekos.h): 1 startup,
    /// 2 running, 3 paused, 4 shutdown hold the devices.
    pub scheduler:  i64,
    /// (latitude, longitude east), degrees.
    pub site:       Option<(f64, f64)>,
    /// KStars' artificial horizon, from the last `artificial_horizon_get`.
    pub horizon:    Option<HorizonMask>,
    /// The running KStars profile: the first `selectedProfile` seen while
    /// online, forgotten on each online edge (CLAUDE.md pitfall 30).
    pub profile:    Option<String>,
    /// INDI properties by (device, name), with the `prop_seq` they came at.
    pub props:      BTreeMap<(String, String), (u64, Value)>,
    pub prop_seq:   u64,
    /// junos-guider's link, from `guider_state.attached`.
    pub guider:     bool,
    /// junos-guider's PHD2 app state (`guider_state.app_state`: "Stopped",
    /// "Looping", "Guiding", …); empty while detached or unknown.
    pub guider_app: String,
}

impl World {
    /// Whether the engine reads this KStars message at all: a substring test
    /// before any parse, as `stack.rs` does.
    pub fn wants(text: &str) -> bool {
        TYPES.iter().any(|t| text.contains(t))
    }

    /// The mount's state word: "Moving NE" is "Moving".
    pub fn mount_state(&self) -> &str {
        self.mount.split_whitespace().next().unwrap_or("")
    }

    /// KStars attached or left. A new session says nothing of the old one's
    /// states, so they go (the site and its horizon stay: they are the
    /// observatory's).
    pub fn set_attached(&mut self, on: bool) {
        let site = self.site;
        let horizon = self.horizon.take();
        let (guider, guider_app) = (self.guider, std::mem::take(&mut self.guider_app));
        *self = World { attached: on, site, horizon, guider, guider_app, ..World::default() };
    }

    /// junos-guider text: a `guider_state` snapshot (the link's detach is a
    /// synthetic `{attached:false}`; `GuiderState` only when the link or the
    /// app state changed) or a `guider_event`.
    pub fn apply_guider(&mut self, text: &str) -> Vec<Ev> {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return Vec::new() };
        let p = &v["payload"];
        match v["type"].as_str() {
            Some("guider_state") => {
                let attached = p["attached"].as_bool().unwrap_or(false);
                let app = if attached { p["app_state"].as_str().unwrap_or_default().to_string() } else { String::new() };
                if attached == self.guider && app == self.guider_app {
                    return Vec::new();
                }
                self.guider = attached;
                self.guider_app = app;
                vec![Ev::GuiderState]
            }
            Some("guider_event") => match p["Event"].as_str() {
                Some(name) => vec![Ev::GuiderEvent { name: name.to_string(), payload: p.clone() }],
                None => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    pub fn apply(&mut self, text: &str) -> Vec<Ev> {
        let mut evs = Vec::new();
        if !Self::wants(text) {
            return evs;
        }
        let Ok(v) = serde_json::from_str::<Value>(text) else { return evs };
        let Some(t) = v["type"].as_str() else { return evs };
        let p = &v["payload"];
        let str_of = |k: &str| p[k].as_str().map(str::to_string);
        match t {
            "new_connection_state" => {
                if let Some(c) = p["connected"].as_bool() {
                    if !c {
                        self.online = false;
                    }
                }
                if let Some(o) = p["online"].as_bool() {
                    if o != self.online {
                        self.profile = None;
                    }
                    self.online = o;
                }
                evs.push(Ev::Connection);
            }
            "new_capture_state" => {
                if let Some(n) = p["seqv"].as_u64() {
                    self.seqv = Some(n as u32);
                    self.seqr = p["seqr"].as_u64().map(|n| n as u32);
                    evs.push(Ev::CaptureProgress);
                }
                if let Some(x) = p["expv"].as_f64() {
                    self.expv = Some(x);
                    self.expr = p["expr"].as_f64();
                    evs.push(Ev::Exposure);
                }
                if let Some(s) = str_of("status") {
                    self.capture = s.clone();
                    evs.push(Ev::Capture(s));
                }
            }
            "new_mount_state" => {
                if let (Some(ra0), Some(de0)) = (p["ra0"].as_f64(), p["de0"].as_f64()) {
                    self.ra0 = Some(ra0);
                    self.de0 = Some(de0);
                    evs.push(Ev::Coords);
                }
                if let Some(f) = p["meridianFlipStatus"].as_i64() {
                    self.flip = f;
                    evs.push(Ev::Flip(f));
                }
                if let Some(s) = str_of("status") {
                    self.mount = s.clone();
                    evs.push(Ev::Mount(s));
                }
            }
            "new_guide_state" | "new_focus_state" | "new_align_state" => {
                let module = match t {
                    "new_guide_state" => "guide",
                    "new_focus_state" => "focus",
                    _ => "align",
                };
                evs.push(Ev::Activity(module));
                if let Some(s) = str_of("status") {
                    match module {
                        "guide" => {
                            self.guide = s.clone();
                            evs.push(Ev::Guide(s));
                        }
                        "focus" => {
                            self.focus = s.clone();
                            evs.push(Ev::Focus(s));
                        }
                        _ => {
                            self.align = s.clone();
                            evs.push(Ev::Align(s));
                        }
                    }
                }
            }
            "new_scheduler_state" => {
                if let Some(s) = p["status"].as_i64() {
                    self.scheduler = s;
                    evs.push(Ev::Scheduler);
                }
            }
            "capture_load_sequence_file" => {
                if let Some(result) = p["result"].as_bool() {
                    evs.push(Ev::LoadReply { result, path: str_of("path").unwrap_or_default() });
                }
            }
            "dialog_get_info" => evs.push(Ev::Dialog(p.clone())),
            "device_property_get" => {
                if let (Some(device), Some(name)) = (str_of("device"), str_of("name")) {
                    self.prop_seq += 1;
                    self.props.insert((device.clone(), name.clone()), (self.prop_seq, p.clone()));
                    evs.push(Ev::Prop { device, name });
                }
            }
            "astro_get_location" => {
                if let (Some(lat), Some(lon)) = (p["latitude"].as_f64(), p["longitude"].as_f64()) {
                    self.site = Some((lat, lon));
                    evs.push(Ev::Site);
                }
            }
            "artificial_horizon_get" => {
                if let Some(mask) = HorizonMask::from_reply(p) {
                    self.horizon = Some(mask);
                    evs.push(Ev::Horizon);
                }
            }
            "get_profiles" => {
                if let Some(s) = p["selectedProfile"].as_str() {
                    if self.online && self.profile.is_none() && !s.is_empty() {
                        self.profile = Some(s.to_string());
                    }
                    evs.push(Ev::Profiles);
                }
            }
            _ => {}
        }
        evs
    }

    /// Whether Capture is doing something a new batch must stop first.
    pub fn capture_busy(&self) -> bool {
        !matches!(self.capture.as_str(), "" | "Idle" | "Complete" | "Aborted")
    }

    /// Whether Ekos' Guide module is doing anything, guiding included: what
    /// `guide_stop` (`Guide::abort`) would stop.
    pub fn guide_busy(&self) -> bool {
        !matches!(self.guide.as_str(),
            "" | "Idle" | "Aborted" | "Connected" | "Disconnected" | "Calibration error" | "Dithering error")
    }

    pub fn focus_busy(&self) -> bool {
        matches!(self.focus.as_str(), "In Progress" | "Framing" | "Changing Filter" | "User Input")
    }

    pub fn align_busy(&self) -> bool {
        matches!(self.align.as_str(), "In Progress" | "Successful" | "Syncing" | "Slewing" | "Rotating" | "Suspended")
    }

    /// A meridian flip is under way: accepted … completed
    /// (`MeridianFlipMountState`, meridianflipstate.h:51). Planned and
    /// waiting are not: the hour angle passed the flip and the mount waits
    /// for Capture to ask for it (meridianflipstate.cpp:249-261), which with
    /// Capture idle may last for ever.
    pub fn flipping(&self) -> bool {
        (3..=5).contains(&self.flip)
    }

    /// The mount's J2000 position, degrees, once KStars sent one.
    pub fn position(&self) -> Option<(f64, f64)> {
        Some((self.ra0?, self.de0?))
    }

    /// Ekos closed `cap` itself before darks or bias (pitfall 11's
    /// `checkDarksCoverReady`): noted as a `CAP_PARK` reply would be, in case
    /// KStars pushes none.
    pub fn mark_cap_closed(&mut self, cap: &str) {
        self.prop_seq += 1;
        let p = serde_json::json!({"device": cap, "name": "CAP_PARK", "state": 1,
            "switches": [{"name": "PARK", "state": 1}, {"name": "UNPARK", "state": 0}]});
        self.props.insert((cap.to_string(), "CAP_PARK".to_string()), (self.prop_seq, p));
    }

    /// A `CAP_PARK` of `cap` came after `seq`.
    pub fn cap_since(&self, cap: &str, seq: u64) -> bool {
        self.props.get(&(cap.to_string(), "CAP_PARK".to_string())).is_some_and(|(s, _)| *s > seq)
    }

    /// The rig's dust cap says it is parked (closed).
    pub fn cap_closed(&self, cap: &str) -> bool {
        self.props.get(&(cap.to_string(), "CAP_PARK".to_string())).is_some_and(|(_, p)| {
            p["switches"].as_array().is_some_and(|sw| {
                sw.iter().any(|s| s["name"] == "PARK" && s["state"].as_i64() == Some(1))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_the_states() {
        let mut w = World::default();
        assert!(w.apply(r#"{"type":"new_focus_ignored","payload":{}}"#).is_empty());
        w.apply(r#"{"type":"new_connection_state","payload":{"connected":true,"online":true}}"#);
        assert!(w.online);
        assert_eq!(w.apply(r#"{"payload":{"profiles":[],"selectedProfile":"Sim"},"type":"get_profiles"}"#),
                   vec![Ev::Profiles]);
        assert_eq!(w.profile.as_deref(), Some("Sim"));
        // The combo moving later doesn't change the running profile.
        w.apply(r#"{"type":"get_profiles","payload":{"selectedProfile":"Other"}}"#);
        assert_eq!(w.profile.as_deref(), Some("Sim"));
        w.apply(r#"{"type":"new_connection_state","payload":{"connected":true,"online":false}}"#);
        assert_eq!(w.profile, None);

        assert_eq!(w.apply(r#"{"type":"new_capture_state","payload":{"seqv":3,"seqr":10,"seql":""}}"#),
                   vec![Ev::CaptureProgress]);
        assert_eq!((w.seqv, w.seqr), (Some(3), Some(10)));
        w.apply(r#"{"type":"new_mount_state","payload":{"status":"Moving NE"}}"#);
        assert_eq!(w.mount_state(), "Moving");
        w.apply(r#"{"type":"new_scheduler_state","payload":{"status":2}}"#);
        assert_eq!(w.scheduler, 2);
        assert_eq!(w.apply(r#"{"type":"capture_load_sequence_file","payload":{"result":false,"path":"/a.esq"}}"#),
                   vec![Ev::LoadReply { result: false, path: "/a.esq".into() }]);
        w.apply(r#"{"type":"device_property_get","payload":{"device":"Cap","name":"CAP_PARK","state":1,"switches":[]}}"#);
        assert_eq!(w.props[&("Cap".to_string(), "CAP_PARK".to_string())].0, 1);
        w.apply(r#"{"type":"astro_get_location","payload":{"latitude":48.8,"longitude":2.3}}"#);
        assert_eq!(w.site, Some((48.8, 2.3)));
        assert_eq!(w.apply(r#"{"type":"artificial_horizon_get","payload":[{"name":"Trees","enabled":true,"ceiling":false,
            "points":[{"az":0,"alt":20},{"az":90,"alt":20}]}]}"#), vec![Ev::Horizon]);
        w.set_attached(false);
        assert_eq!((w.capture.as_str(), w.site), ("", Some((48.8, 2.3))));
        assert!(w.horizon.as_ref().is_some_and(|h| h.blocks(45.0, 10.0) && !h.blocks(180.0, 10.0)));
    }

    #[test]
    fn guider_state_gives_the_link_and_app_state() {
        let mut w = World::default();
        assert_eq!(w.apply_guider(r#"{"type":"guider_state","payload":{"attached":true,"app_state":"Guiding","port":4400}}"#),
                   vec![Ev::GuiderState]);
        assert_eq!((w.guider, w.guider_app.as_str()), (true, "Guiding"));
        // The same state again changes nothing.
        assert!(w.apply_guider(r#"{"type":"guider_state","payload":{"attached":true,"app_state":"Guiding","port":4401}}"#).is_empty());
        let evs = w.apply_guider(r#"{"type":"guider_event","payload":{"Event":"GuidingStopped","Timestamp":1.5}}"#);
        assert!(matches!(&evs[..], [Ev::GuiderEvent { name, .. }] if name == "GuidingStopped"));
        // A KStars session change keeps the guider's.
        w.set_attached(true);
        assert_eq!((w.guider, w.guider_app.as_str()), (true, "Guiding"));
        w.apply_guider(r#"{"type":"guider_state","payload":{"attached":false}}"#);
        assert_eq!((w.guider, w.guider_app.as_str()), (false, ""));
    }
}
