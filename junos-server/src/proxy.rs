//! Outbound WebSocket handler for browsers (`/ws`).
//!
//! Browsers subscribe to the KStars event broadcast and push commands into
//! the per-session KStars queue via the shared `Hub`.
//!
//! One exception to "the relay translates nothing": messages whose type
//! starts with `junos_` are for the relay itself and never reach KStars.
//! There is one, `junos_media_filter`, by which a browser says which preview
//! kinds it is displaying and whether it wants the lite re-encode:
//!
//! ```json
//! {"type":"junos_media_filter","payload":{"kinds":["+G"],"max_width":960,"quality":70}}
//! ```
//!
//! Until a browser has sent it, it receives no preview at all — KStars pushes
//! a 1920 px guide frame every few seconds whether or not anyone looks at it,
//! and the field use case is a phone on a weak wifi link. The same filter
//! tells junos-guider whether to encode its `+J` frames at all (`guider.rs`),
//! with an optional `"profile": false` when the star crop isn't shown.
//!
//! Messages whose type starts with `guider_` (`guider_rpc`) are for
//! junos-guider: they go to the daemon link, never to KStars, and the
//! `guider_rpc_result` comes back to this browser alone (`guider.rs`).
//!
//! Messages whose type starts with `junos_sched_` are for the internal
//! scheduler (`sched.rs`) and never reach KStars either. A browser's stop
//! (`capture_stop`, `mount_abort`, …, and junos-guider's `stop_capture` or a
//! pause) is noted by the scheduler on its way, so the run pauses rather
//! than retries what the user stopped.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    response::IntoResponse,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tracing::{debug, warn};

use crate::guider::FrameWant;
use crate::hub::{FrameKind, Hub, Outbound, GUIDER_PREFIX};
use crate::sched::SchedHandle;
use crate::AppState;

const FILTER_TYPE: &str = "junos_media_filter";

/// What one browser wants from the preview stream.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct MediaFilter {
    kinds: HashSet<FrameKind>,
    /// The browser asked for the lite re-encode (`max_width` present).
    lite: bool,
}

impl MediaFilter {
    /// Parse a `junos_media_filter` payload. Unknown kinds are ignored.
    fn parse(payload: &Value) -> Self {
        let kinds = payload
            .get("kinds")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).filter_map(FrameKind::parse).collect())
            .unwrap_or_default();
        let lite = payload.get("max_width").and_then(Value::as_u64).is_some_and(|w| w > 0);
        Self { kinds, lite }
    }

    /// The variant of a preview this browser should get, if any.
    fn pick<'a>(&self, kind: FrameKind, full: &'a str, lite: Option<&'a str>) -> Option<&'a str> {
        if !self.kinds.contains(&kind) {
            return None;
        }
        Some(match (self.lite, lite) {
            (true, Some(l)) => l,
            _ => full,
        })
    }
}

/// Holds one slot in the hub's lite-subscriber count while a browser wants
/// lite previews, and releases it however the connection ends.
struct LiteSlot {
    counter: Arc<AtomicUsize>,
    held: bool,
}

impl LiteSlot {
    fn set(&mut self, want: bool) {
        if want && !self.held {
            self.counter.fetch_add(1, Ordering::Relaxed);
        } else if !want && self.held {
            self.counter.fetch_sub(1, Ordering::Relaxed);
        }
        self.held = want;
    }
}

impl Drop for LiteSlot {
    fn drop(&mut self) {
        self.set(false);
    }
}

/// `Some(payload)` when `text` is a relay control message of type
/// `junos_media_filter`. Cheap on the common path: a substring test before
/// any JSON parse.
fn media_filter_payload(text: &str) -> Option<Value> {
    if !text.contains(FILTER_TYPE) {
        return None;
    }
    let v: Value = serde_json::from_str(text).ok()?;
    if v.get("type").and_then(Value::as_str) != Some(FILTER_TYPE) {
        return None;
    }
    Some(v.get("payload").cloned().unwrap_or(Value::Null))
}

/// Whether `text` is a browser message for junos-guider (`guider_rpc`).
/// The same substring-then-parse test as `media_filter_payload`.
fn is_guider_message(text: &str) -> bool {
    if !text.contains("\"guider_") {
        return false;
    }
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get("type")?.as_str().map(|t| t.starts_with(GUIDER_PREFIX)))
        .unwrap_or(false)
}

/// A browser command for KStars, unless it is the scheduler's.
async fn forward(hub: &Hub, sched: &SchedHandle, text: &str) {
    if sched.from_browser(text) {
        return;
    }
    if !hub.send_to_kstars(text.to_string()).await {
        debug!("Dropping browser command — no KStars session attached");
    }
}

/// The largest message a browser may send. Mount › Load & Slew sends a whole
/// FITS as one base64 text frame (`align_load_and_slew {data, ext}`), a third
/// larger than the file: tungstenite's 16 MiB frame / 64 MiB message
/// defaults dropped the socket on any sub over ~12 MB.
const MAX_BROWSER_MESSAGE: usize = 256 << 20;

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
) -> impl IntoResponse {
    ws.max_message_size(MAX_BROWSER_MESSAGE)
        .max_frame_size(MAX_BROWSER_MESSAGE)
        .on_upgrade(move |socket| handle_browser_ws(socket, state))
}

async fn handle_browser_ws(socket: WebSocket, state: AppState) {
    let hub = state.hub.clone();
    let mut kstars_rx = hub.subscribe();

    let (mut sink, mut stream) = socket.split();

    // On connect, replay the last connection state from KStars so the browser
    // gets the full connected+online flags even after a page refresh.
    let init = match hub.last_connection_state.lock().await.clone() {
        Some(state) => state,
        None => {
            let connected = hub.kstars_msg_tx.lock().await.is_some();
            let home = std::env::var("HOME").unwrap_or_default();
            format!(
                r#"{{"type":"new_connection_state","payload":{{"connected":{},"home_dir":"{}"}}}}"#,
                connected, home
            )
        }
    };
    let _ = sink.send(Message::Text(init.into())).await;

    // Replay the cached observer site (if KStars is attached and has answered)
    // so this browser gets KStars' real location immediately, even when it
    // opened after KStars was already up.
    if let Some(site) = hub.last_site_location.lock().await.clone() {
        let _ = sink.send(Message::Text(site.into())).await;
    }

    // Also send the current app (KStars / PHD2 / junos-guider) running state so the browser
    // gets an up-to-date badge immediately on (re)connect.
    let app_init = state.app_manager.state_msg().await;
    let _ = sink.send(Message::Text(app_init.into())).await;

    // Replay the cached KStars state (recent guiding metrics, FOV geometry,
    // module states) so a dropped/refreshed browser recovers it immediately
    // instead of waiting for KStars to push again. Previews follow once the
    // browser says which views it shows.
    for msg in hub.replay_snapshot().await {
        if sink.send(Message::Text(msg.into())).await.is_err() {
            return;
        }
    }

    let mut filter = MediaFilter::default();
    let mut lite_slot = LiteSlot { counter: hub.lite_subscribers(), held: false };
    let guider_slot = state.guider.slot();

    loop {
        tokio::select! {
            // KStars event → browser
            result = kstars_rx.recv() => {
                match result {
                    Ok(out) => {
                        let text = match out.as_ref() {
                            Outbound::Text(t) => t.as_str(),
                            Outbound::Preview { kind, full, lite } => {
                                match filter.pick(*kind, full, lite.as_deref()) {
                                    Some(t) => t,
                                    None => continue,
                                }
                            }
                            Outbound::Reply { to, text } if *to == guider_slot.id() => text.as_str(),
                            Outbound::Reply { .. } => continue,
                        };
                        if sink.send(Message::Text(text.to_string())).await.is_err() {
                            debug!("Browser WebSocket closed (send failed)");
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        warn!("Browser lagged behind by {n} messages");
                        // junos-guider re-sends only `guider_state` on its
                        // own, and the scheduler its stickies only on
                        // change: give them back.
                        for msg in hub.replay_guider().await {
                            if sink.send(Message::Text(msg)).await.is_err() {
                                return;
                            }
                        }
                        for msg in hub.replay_sched().await {
                            if sink.send(Message::Text(msg)).await.is_err() {
                                return;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }

            // Browser command → KStars (or the relay, for `junos_*`, or
            // junos-guider, for `guider_*`)
            frame = stream.next() => {
                match frame {
                    Some(Ok(Message::Text(text))) => {
                        if let Some(payload) = media_filter_payload(&text) {
                            let new = MediaFilter::parse(&payload);
                            debug!(?new, "Browser media filter");
                            lite_slot.set(new.lite);
                            guider_slot.set_wanted(FrameWant {
                                frames: new.kinds.contains(&FrameKind::Guider),
                                profile: payload.get("profile").and_then(Value::as_bool).unwrap_or(true),
                                lite: new.lite,
                            });
                            // Push the current frame of every view the browser
                            // just subscribed to (all of them when the variant
                            // changed), so a tab switch shows an image at once.
                            let resend: Vec<FrameKind> = if new.lite != filter.lite {
                                new.kinds.iter().copied().collect()
                            } else {
                                new.kinds.difference(&filter.kinds).copied().collect()
                            };
                            filter = new;
                            for kind in resend {
                                if let Some(out) = hub.last_preview(kind).await {
                                    if let Outbound::Preview { full, lite, .. } = out.as_ref() {
                                        if let Some(t) = filter.pick(kind, full, lite.as_deref()) {
                                            if sink.send(Message::Text(t.to_string())).await.is_err() {
                                                return;
                                            }
                                        }
                                    }
                                }
                            }
                            continue;
                        }
                        if is_guider_message(&text) {
                            state.sched.guider_from_browser(&text);
                            if let Err(reply) = guider_slot.forward(&text) {
                                if sink.send(Message::Text(reply)).await.is_err() {
                                    break;
                                }
                            }
                            continue;
                        }
                        forward(&hub, &state.sched, &text).await;
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(e)) => {
                        warn!("Browser WebSocket error: {e}");
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filter_parses_kinds_and_lite() {
        let f = MediaFilter::parse(&json!({"kinds": ["+G", "capture", "+X"], "max_width": 960, "quality": 70}));
        assert_eq!(f.kinds, HashSet::from([FrameKind::Guide, FrameKind::Capture]));
        assert!(f.lite);
        let f = MediaFilter::parse(&json!({"kinds": ["+F"]}));
        assert!(!f.lite);
        assert!(MediaFilter::parse(&Value::Null).kinds.is_empty());
    }

    #[test]
    fn nothing_is_forwarded_before_a_filter_arrives() {
        let f = MediaFilter::default();
        for kind in FrameKind::ALL {
            assert_eq!(f.pick(kind, "full", Some("lite")), None);
        }
    }

    #[test]
    fn pick_follows_kind_and_variant() {
        let f = MediaFilter { kinds: HashSet::from([FrameKind::Guide]), lite: true };
        assert_eq!(f.pick(FrameKind::Guide, "full", Some("lite")), Some("lite"));
        // No lite variant built (e.g. a PNG frame): the full one goes out.
        assert_eq!(f.pick(FrameKind::Guide, "full", None), Some("full"));
        assert_eq!(f.pick(FrameKind::Focus, "full", Some("lite")), None);
        let f = MediaFilter { kinds: HashSet::from([FrameKind::Guide]), lite: false };
        assert_eq!(f.pick(FrameKind::Guide, "full", Some("lite")), Some("full"));
    }

    #[test]
    fn control_messages_are_recognised_whatever_the_key_order() {
        // serde_json's `json!` on the client writes keys alphabetically, so
        // `type` comes after `payload`.
        let text = r#"{"payload":{"kinds":["+F"]},"type":"junos_media_filter"}"#;
        assert_eq!(media_filter_payload(text).unwrap()["kinds"][0], "+F");
        assert!(media_filter_payload(r#"{"type":"mount_goto_rade","payload":{}}"#).is_none());
        // A KStars command that merely mentions the name is not a control message.
        assert!(media_filter_payload(r#"{"type":"scheduler_add_jobs","payload":{"name":"junos_media_filter"}}"#).is_none());
    }

    #[test]
    fn guider_messages_are_recognised_whatever_the_key_order() {
        // As the browser's `json!` writes it: `payload` before `type`.
        assert!(is_guider_message(r#"{"payload":{"id":3,"method":"loop","params":{}},"type":"guider_rpc"}"#));
        assert!(is_guider_message(r#"{"type":"guider_rpc","payload":{"method":"guide","id":4}}"#));
        // KStars commands, one merely naming a `guider_` value.
        assert!(!is_guider_message(r#"{"payload":{"name":"guider_rpc"},"type":"option_set"}"#));
        assert!(!is_guider_message(r#"{"type":"guide_start","payload":{}}"#));
        assert!(!is_guider_message(r#"not json "guider_rpc""#));
    }

    #[tokio::test]
    async fn scheduler_messages_never_reach_kstars() {
        let hub = Hub::new();
        let (tx, mut kstars) = tokio::sync::mpsc::channel(8);
        *hub.kstars_msg_tx.lock().await = Some(tx);
        let (sched, mut inbox) = SchedHandle::for_test();
        let msg = |ty: &str| format!(r#"{{"payload":{{"req":1,"action":"start"}},"type":"{ty}"}}"#);
        for ty in ["junos_sched_control", "junos_sched_plan_save", "junos_sched_library", "junos_sched_nonsense"] {
            forward(&hub, &sched, &msg(ty)).await;
        }
        assert!(kstars.try_recv().is_err());
        assert_eq!(std::iter::from_fn(|| inbox.try_recv().ok()).count(), 3);
        // A stop goes to KStars and is noted on the way; the rest just goes.
        forward(&hub, &sched, r#"{"type":"capture_stop","payload":{}}"#).await;
        forward(&hub, &sched, r#"{"type":"capture_start","payload":{}}"#).await;
        assert_eq!(kstars.try_recv().unwrap(), r#"{"type":"capture_stop","payload":{}}"#);
        assert_eq!(kstars.try_recv().unwrap(), r#"{"type":"capture_start","payload":{}}"#);
        assert_eq!(std::iter::from_fn(|| inbox.try_recv().ok()).count(), 1);
    }

    #[test]
    fn lite_slot_counts_once_and_releases_on_drop() {
        let counter = Arc::new(AtomicUsize::new(0));
        {
            let mut slot = LiteSlot { counter: counter.clone(), held: false };
            slot.set(true);
            slot.set(true);
            assert_eq!(counter.load(Ordering::Relaxed), 1);
            slot.set(false);
            assert_eq!(counter.load(Ordering::Relaxed), 0);
            slot.set(true);
        }
        assert_eq!(counter.load(Ordering::Relaxed), 0);
    }
}
