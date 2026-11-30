//! Server entry point: builds the shared state and mounts every route.

mod apps;
mod auth;
mod config;
mod files;
mod guider;
mod http_cache;
mod hub;
mod kstars_ws;
mod planning;
mod proxy;
mod sched;
mod sched_library;
mod skymap;
mod stack;
mod starfind;
mod taskqueue;
mod tls;

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;
use axum::{
    extract::State,
    middleware,
    response::Json,
    routing::{delete, get, post},
    Router,
};
use clap::Parser;
use serde_json::json;
use tower_http::compression::{CompressionLayer, CompressionLevel};
use tower_http::services::ServeDir;
use tracing::{error, info};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

use crate::apps::AppManager;
use crate::config::Config;
use crate::hub::Hub;

#[derive(Clone)]
pub struct AppState {
    pub hub:         Hub,
    pub config:      Arc<Config>,
    pub app_manager: AppManager,
    pub skymap:      Arc<skymap::SkymapState>,
    /// The live stack relay (`stack.rs`), fed by the KStars message handler.
    pub stack:       stack::StackWatch,
    /// The link to junos-guider (`guider.rs`), fed by the browser handler.
    pub guider:      guider::GuiderLink,
    /// The internal scheduler (`sched.rs`), fed by the KStars and browser
    /// handlers.
    pub sched:       sched::SchedHandle,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| "junos_server=info".into()))
        .with(tracing_subscriber::fmt::layer())
        .init();

    let config = Arc::new(Config::parse());

    // KStars writes the Scheduler tab's sequences and schedules here but
    // doesn't create folders (`QFile::open`).
    for dir in [planning::sequences_dir(), planning::schedules_dir()].into_iter().flatten() {
        let _ = std::fs::create_dir_all(&dir);
    }

    info!("Serving frontend from: {}", config.dist_dir);

    // Files tab sandbox. Create it when missing so a fresh install (or a
    // service unit pointing at a folder KStars hasn't written to yet) doesn't
    // make every /api/files request fail with an opaque 500.
    {
        let captures = config.resolved_captures_dir();
        if !captures.is_dir() {
            if let Err(e) = std::fs::create_dir_all(&captures) {
                error!("Captures dir {} is missing and could not be created: {e} \
                        — the Files tab will not work", captures.display());
            }
        }
        match captures.canonicalize() {
            Ok(c) => info!("Files tab captures dir: {}", c.display()),
            Err(e) => error!("Files tab captures dir {} unusable: {e}", captures.display()),
        }
    }
    info!("Scheduler task-queue dir: {}", config.resolved_taskqueue_dir().display());
    let skymap = Arc::new(skymap::SkymapState::new(&config.resolved_skymap_dir(), config.skymap_online));

    let hub = Hub::new();

    // The internal scheduler's inbox, which the guider link taps.
    let (sched, sched_inbox) = sched::inbox();

    info!("junos-guider link → {}", config.guider_ws);
    let guider = guider::GuiderLink::spawn(hub.clone(), config.guider_ws.clone(), Some(sched.clone()));

    let guider_unit = config.guider_unit.clone().map(|name| apps::GuiderUnit { name, user: config.guider_user_unit });
    let app_manager = AppManager::new(hub.clone(), guider.clone(), &config.guider_ws, guider_unit);
    app_manager.clone().start_monitor();

    let stack = stack::StackWatch::new();
    stack.clone().spawn(hub.clone());

    // The internal scheduler; creates ~/.junos-scheduler/esq/.
    sched::spawn(hub.clone(), sched::dir(), config.resolved_captures_dir(), guider.clone(), sched_inbox);

    let state = AppState {
        hub,
        config: config.clone(),
        app_manager,
        skymap,
        stack,
        guider,
        sched,
    };

    let dist_dir = config.dist_dir.clone();

    // The three WebSocket routes stay outside the compression / cache layers:
    // an upgrade has no body to compress and must not be cached.
    let ws_routes = Router::new()
        .route("/ws", get(proxy::ws_handler))
        .route("/message/ekos", get(kstars_ws::message_handler))
        .route("/media/ekos", get(kstars_ws::media_handler));

    // Everything else is compressed on the fly (gzip / brotli, level 4: the
    // default brotli 11 would take seconds per MB on a Pi) unless the dist
    // holds a pre-compressed sibling (`scripts/precompress_dist.sh` writes
    // `.br` / `.gz` next to the wasm, js, css and catalogs), which
    // `ServeDir` serves as-is. `http_cache::apply` adds the browser-cache
    // policy for the static files. The default compression predicate skips
    // `image/*`, so the sky-map tiles pass through untouched.
    let http_routes = Router::new()
        .route("/api/config", get(api_config))
        .route("/api/authenticate", post(auth::authenticate))
        .route("/api/apps/launch", post(apps::launch_handler))
        .route("/api/apps/stop",   post(apps::stop_handler))
        .route("/api/apps/restart", post(apps::restart_handler))
        .route("/api/apps/state",  get(apps::state_handler))
        .route("/api/apps/power",  post(apps::power_handler))
        .route("/api/apps/guider", post(apps::guider_handler))
        .route("/api/skymap/info",             get(skymap::info))
        .route("/api/skymap/properties",       get(skymap::properties))
        .route("/api/skymap/allsky.jpg",       get(skymap::allsky))
        .route("/api/skymap/allsky_small.jpg", get(skymap::allsky_small))
        .route("/api/skymap/:norder/:dir/:npix", get(skymap::tile))
        .route("/api/files/list",     get(files::list))
        .route("/api/files/meta",     get(files::meta))
        .route("/api/files/thumb",    get(files::thumb))
        .route("/api/files/raw",      get(files::raw))
        .route("/api/files/download", get(files::download))
        .route("/api/files/rename",   post(files::rename))
        .route("/api/files/delete",   delete(files::delete))
        .route("/api/files/mkdir",    post(files::mkdir))
        .route("/api/files/resolve",  get(files::resolve_abs))
        .route("/api/taskqueue/list",         get(taskqueue::list))
        .route("/api/taskqueue/queue/:name",
               get(taskqueue::get_queue).put(taskqueue::put_queue).delete(taskqueue::delete_queue))
        .route("/api/taskqueue/script/:name",
               get(taskqueue::get_script).put(taskqueue::put_script))
        .route("/api/planning/list",   get(planning::list))
        .route("/api/planning/raw",    get(planning::raw))
        .route("/api/planning/rename", post(planning::rename))
        .route("/api/planning/delete", delete(planning::delete))
        .fallback_service(
            ServeDir::new(&dist_dir)
                .append_index_html_on_directories(true)
                .precompressed_br()
                .precompressed_gzip(),
        )
        .layer(middleware::from_fn(http_cache::apply))
        .layer(
            CompressionLayer::new()
                .br(true)
                .gzip(true)
                .quality(CompressionLevel::Precise(4)),
        );

    // The packed sky map (`scripts/pack_skymap.py pack`): plain tar files
    // under `<skymap-dir>/archive/`, served as-is for `pack_skymap.py pull`
    // on another machine. Outside the compression layer — it would gzip a
    // 1 GB tar of JPEGs on the fly for nothing — and `ServeDir` answers
    // Range requests, so an interrupted pull resumes where it stopped.
    let archive_routes = Router::new().nest_service(
        "/api/skymap/archive",
        ServeDir::new(config.resolved_skymap_dir().join("archive")),
    );

    let app = Router::new()
        .merge(ws_routes)
        .merge(archive_routes)
        .merge(http_routes)
        .with_state(state);

    // ── Bind before spawning ────────────────────────────────────────────
    //
    // Both listeners are bound here, in `main`, so that a failure to bind is a
    // startup error that propagates out of `main` with a non-zero exit status.
    // Binding inside the spawned tasks made a bind failure a `JoinError` that
    // `log_exit` only logged, after which `main` returned normally and the
    // process exited 0 — which `Restart=on-failure` in both packaged service
    // units (nix/module.nix, packaging/arch/junos-web.service) reads as a clean
    // shutdown and refuses to restart. A port still in TIME_WAIT after a reboot,
    // or a stray `cargo run`, then silently left the observatory unreachable.
    let http_addr: SocketAddr = config
        .http_addr
        .parse()
        .with_context(|| format!("--http-addr {:?} must parse as host:port", config.http_addr))?;
    let http_listener = tokio::net::TcpListener::bind(http_addr)
        .await
        .with_context(|| format!("failed to bind HTTP address {http_addr}"))?;
    info!("HTTP  (KStars)  → http://{}", http_addr);

    // TLS material and the HTTPS socket are also resolved up front, so a bad
    // cert path or an occupied :8443 fails the unit instead of leaving the
    // browser-facing listener quietly absent while HTTP keeps serving.
    let https_bound = if config.no_https {
        info!("HTTPS disabled (--no-https). Browsers will lose WebGPU support.");
        None
    } else {
        let tls_cfg = tls::ensure_cert(config.tls_cert.as_deref(), config.tls_key.as_deref())
            .await
            .context("failed to prepare TLS material")?;
        let https_addr: SocketAddr = config
            .https_addr
            .parse()
            .with_context(|| format!("--https-addr {:?} must parse as host:port", config.https_addr))?;
        // `std` listener: axum-server takes ownership and switches it to
        // non-blocking itself (`Listener::Std` in its `bind_incoming`).
        let https_listener = std::net::TcpListener::bind(https_addr)
            .with_context(|| format!("failed to bind HTTPS address {https_addr}"))?;
        info!("HTTPS (browser) → https://{}", https_addr);
        Some((https_listener, tls_cfg))
    };

    let http_app = app.clone();
    let http_task = tokio::spawn(async move {
        axum::serve(http_listener, http_app)
            .await
            .map_err(|e| anyhow::anyhow!("HTTP serve error: {e}"))
    });

    let https_task = https_bound.map(|(listener, tls_cfg)| {
        let https_app = app;
        tokio::spawn(async move {
            axum_server::from_tcp_rustls(listener, tls_cfg)
                .serve(https_app.into_make_service())
                .await
                .map_err(|e| anyhow::anyhow!("HTTPS serve error: {e}"))
        })
    });

    // If either listener exits (cleanly or otherwise), tear down the process.
    // We don't try to recover — both are critical.
    match https_task {
        Some(https) => tokio::select! {
            r = http_task  => log_exit("HTTP",  r),
            r = https      => log_exit("HTTPS", r),
        },
        None => {
            let r = http_task.await;
            log_exit("HTTP", r)
        }
    }
}

/// Turn a listener task's outcome into the process exit status. A listener that
/// errors or panics must leave `main` with `Err` so the exit code is non-zero;
/// only a clean exit returns `Ok`.
fn log_exit(
    name: &str,
    r: Result<Result<(), anyhow::Error>, tokio::task::JoinError>,
) -> anyhow::Result<()> {
    match r {
        Ok(Ok(())) => {
            info!("{name} listener exited cleanly");
            Ok(())
        }
        Ok(Err(e)) => {
            error!("{name} listener error: {e}");
            Err(e.context(format!("{name} listener failed")))
        }
        Err(e) => {
            error!("{name} task panicked: {e}");
            Err(anyhow::Error::new(e).context(format!("{name} listener task panicked")))
        }
    }
}

async fn api_config(State(state): State<AppState>) -> Json<serde_json::Value> {
    let dir = state.config.resolved_captures_dir();
    let dir = dir.canonicalize().unwrap_or(dir);
    Json(json!({
        "server": "junos-server",
        "captures_dir": dir.to_string_lossy(),
    }))
}
