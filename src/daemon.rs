#[path = "daemon_modelscope.rs"]
mod modelscope_download;

use crate::adapters::sync_live_adapters;
use crate::config::{OmogConfig, validate_vetting_override};
use crate::db::{Database, SeedRule};
use crate::error::{OmogError, Result};
use crate::mcp::{JsonRpcRequest, handle_rpc};
use crate::theme::{ThemePalette, spawn_theme_watcher};
use crate::web::{APP_CSS, APP_JS, AVATAR_DAEDALUS_WEBP, AVATAR_DAVINCI_WEBP, AVATAR_GIGI_WEBP, AVATAR_HEPHAESTUS_WEBP, AVATAR_MICK_WEBP, AVATAR_MIMIR_WEBP, ICON_SVG, INDEX_HTML, TOKENS_CSS, WORDMARK_SVG};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use futures_util::stream::Stream;
use serde::Deserialize;
use serde_json::json;
use socket2::{Domain, Protocol, Socket, Type};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<RwLock<OmogConfig>>,
    pub db: Database,
    pub events_tx: broadcast::Sender<String>,
    /// Torrent engine used by Library seed / stop-seeding. Defaults to the offline MockEngine.
    pub engine: Arc<dyn crate::engine::TorrentEngine>,
    /// News feed fetcher. Defaults to the real HTTP fetcher (only used on explicit refresh).
    pub news_fetcher: Arc<dyn crate::news::FeedFetcher>,
    /// Theme discovery roots (injectable for tests).
    pub theme_dirs: Arc<RwLock<crate::theme::ThemeDirs>>,
    /// Where settings changes are persisted. None = do not write any config file (tests).
    pub config_path: Option<PathBuf>,
    /// Timestamp of the last upstream News refresh (for soft cooldown).
    pub news_last_refresh: Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    /// Soft cooldown in seconds for POST /v1/news/refresh (default 90s).
    pub news_cooldown_secs: u64,
    /// Single-flight lock so a manual POST /v1/news/refresh and the hourly background
    /// refresh never poll the feeds at the same time.
    pub news_refresh_lock: Arc<tokio::sync::Mutex<()>>,
    /// Increments after every completed news refresh (manual or background) so the
    /// Web UI can notice new stories on its periodic health poll.
    pub news_refresh_seq: Arc<std::sync::atomic::AtomicU64>,
    /// RFC 3339 time of the last completed news refresh (None until one completes).
    pub news_last_refreshed_at: Arc<std::sync::Mutex<Option<String>>>,
    /// Single-flight lock for POST /v1/library/rescan so concurrent clicks never stack scans.
    pub library_rescan_lock: Arc<tokio::sync::Mutex<()>>,
    /// GitHub AI tools discovery client (injectable for offline tests).
    pub tools_client: Arc<dyn crate::adapters::github_tools::RepoSearchClient>,
    /// Single-flight lock for tools discovery.
    pub tools_refresh_lock: Arc<tokio::sync::Mutex<()>>,
    /// Background magnet metadata-resolution tasks keyed by transfer ID so cancelling
    /// a 0-seeder magnet aborts resolution cleanly without leaking staging dirs.
    pub pending_magnets: Arc<tokio::sync::Mutex<std::collections::HashMap<String, tokio::task::AbortHandle>>>,
    /// Flips to true when the daemon starts shutting down, so long-lived responses
    /// (the /v1/events SSE stream) end and axum's graceful shutdown can finish.
    pub shutdown_rx: tokio::sync::watch::Receiver<bool>,
    /// Optional sender to request a graceful daemon shutdown/restart (e.g. POST /v1/daemon/restart).
    pub shutdown_trigger: Option<Arc<tokio::sync::watch::Sender<&'static str>>>,
    /// Release watcher and user-triggered updater.
    pub updater: Arc<crate::updater::Updater>,
}

impl AppState {
    /// Builds state with safe offline defaults: MockEngine, no config persistence.
    pub fn new(cfg: OmogConfig, db: Database, events_tx: broadcast::Sender<String>) -> Self {
        let theme_dirs = crate::theme::ThemeDirs::for_config(&cfg);
        Self {
            cfg: Arc::new(RwLock::new(cfg)),
            db,
            events_tx,
            engine: Arc::new(crate::engine::mock::MockEngine::new()),
            news_fetcher: Arc::new(crate::news::HttpFeedFetcher::new()),
            theme_dirs: Arc::new(RwLock::new(theme_dirs)),
            config_path: None,
            news_last_refresh: Arc::new(std::sync::Mutex::new(None)),
            news_cooldown_secs: 90,
            news_refresh_lock: Arc::new(tokio::sync::Mutex::new(())),
            news_refresh_seq: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            news_last_refreshed_at: Arc::new(std::sync::Mutex::new(None)),
            library_rescan_lock: Arc::new(tokio::sync::Mutex::new(())),
            tools_client: Arc::new(crate::adapters::github_tools::HttpRepoSearchClient::new()),
            tools_refresh_lock: Arc::new(tokio::sync::Mutex::new(())),
            pending_magnets: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
            shutdown_rx: tokio::sync::watch::channel(false).1,
            shutdown_trigger: None,
            updater: Arc::new(crate::updater::Updater::new()),
        }
    }
}

#[derive(Debug, Deserialize)]
struct DropsQuery {
    #[serde(default)]
    item_type: Option<String>,
    #[serde(default)]
    asset_type: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    vetting: Option<String>,
    #[serde(default)]
    live: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ThemeQuery {
    #[serde(default)]
    mode: Option<String>,
}

#[derive(Debug, Deserialize)]
struct VettingFilterQuery {
    #[serde(default)]
    vetting: Option<String>,
    #[serde(default)]
    item_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SyncBody {
    #[serde(default)]
    adapter: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SeedRuleBody {
    enabled: bool,
    #[serde(default)]
    max_ratio: Option<f64>,
    #[serde(default)]
    nvme_quota_gb: Option<u64>,
    #[serde(default)]
    rare_seed_threshold: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct VettingSettingBody {
    vetting_enabled: bool,
    #[serde(default)]
    confirm_disable_vetting: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SetupBody {
    pub storage_layout: String,
    pub staging_dir: Option<String>,
    pub archive_enabled: Option<bool>,
    pub weights_library_dir: Option<String>,
    pub separate_tools_dir: Option<bool>,
    pub tools_library_dir: Option<String>,
    pub separate_datasets_dir: Option<bool>,
    pub datasets_library_dir: Option<String>,
    pub nvme_seeding_quota_gb: Option<u64>,
    pub archive_free_floor_gb: Option<u64>,
    pub rig_vram_gb: Option<f32>,
    pub vetting_enabled: bool,
    #[serde(default)]
    pub confirm_disable_vetting: Option<String>,
    pub give_back_enabled: bool,
    pub give_back_max_ratio: Option<f64>,
    pub give_back_disk_cap_gb: Option<u64>,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index_handler))
        .route("/assets/wordmark.svg", get(wordmark_handler))
        .route("/assets/icon.svg", get(icon_handler))
        .route("/assets/tokens.css", get(tokens_css_handler))
        .route("/assets/app.css", get(app_css_handler))
        .route("/assets/app.js", get(app_js_handler))
        .route("/assets/avatars/gigi.webp", get(avatar_gigi_handler))
        .route("/assets/avatars/daedalus.webp", get(avatar_daedalus_handler))
        .route("/assets/avatars/davinci.webp", get(avatar_davinci_handler))
        .route("/assets/avatars/hephaestus.webp", get(avatar_hephaestus_handler))
        .route("/assets/avatars/mimir.webp", get(avatar_mimir_handler))
        .route("/assets/avatars/mick.webp", get(avatar_mick_handler))
        .route("/v1/theme.css", get(theme_css_handler))
        .route("/theme/omarchy-live.css", get(theme_live_css_handler))
        .route("/v1/health", get(health_handler))
        .route("/v1/status", get(health_handler))
        .route("/v1/daemon/restart", post(daemon_restart_handler))
        .route("/api/update/status", get(crate::updater::status_handler))
        .route("/api/update/check", post(crate::updater::check_handler))
        .route("/api/update/apply", post(crate::updater::apply_handler))
        .route("/v1/drops", get(drops_handler))
        .route("/v1/catalog", get(drops_handler))
        .route("/v1/inspect/{*id}", get(inspect_handler))
        .route("/v1/swarm", get(swarm_handler))
        .route("/v1/library", get(library_handler))
        .route("/v1/quarantine/{id}", get(get_quarantine_handler))
        .route("/v1/quarantine/{id}", delete(delete_quarantine_handler))
        .route("/v1/seed-rules", post(update_seed_rules_handler))
        .route("/v1/setup", get(get_setup_handler).post(post_setup_handler))
        .route("/v1/settings/vetting", post(post_vetting_handler))
        .route("/v1/sync", post(sync_handler))
        .route("/v1/queue", get(queue_handler).post(enqueue_queue_handler))
        .route("/v1/agent-queue", get(queue_handler).post(enqueue_queue_handler))
        .route(
            "/v1/agent-queue/auto-approve",
            get(get_agent_queue_auto_approve_handler).post(post_agent_queue_auto_approve_handler),
        )
        .route("/v1/queue/{id}/approve", post(approve_queue_handler))
        .route("/v1/queue/{id}/reject", post(reject_queue_handler))
        .route("/v1/themes", get(themes_handler))
        .route("/v1/settings", get(get_settings_handler).post(post_settings_handler))
        .route("/v1/news", get(news_handler))
        .route("/v1/news/ticker", get(news_ticker_handler))
        .route("/v1/news/refresh", post(news_refresh_handler))
        .route("/v1/news/feeds", get(news_feeds_handler))
        .route("/v1/news/{id}/read", post(news_read_handler))
        .route("/v1/news/read-all", post(news_read_all_handler))
        .route("/v1/news/{id}/pull", get(news_pull_preview_handler).post(news_pull_handler))
        .route("/v1/tools/refresh", post(tools_refresh_handler))
        .route("/v1/tools/discover", post(tools_refresh_handler))
        .route("/v1/library/seed", post(library_seed_body_handler))
        .route("/v1/library/stop-seeding", post(library_stop_seeding_body_handler))
        .route("/v1/library/scan", post(library_rescan_handler))
        .route("/v1/library/rescan", post(library_rescan_handler))
        .route("/v1/library/{id}/seed", post(library_seed_handler))
        .route("/v1/library/{id}/stop-seeding", post(library_stop_seeding_handler))
        .route("/v1/library/{id}/stop", post(library_stop_seeding_handler))
        .route("/v1/transfers/{id}/pause", post(transfer_pause_handler))
        .route("/v1/transfers/{id}/resume", post(transfer_resume_handler))
        .route("/v1/transfers/{id}/cancel", post(transfer_cancel_handler))
        .route("/v1/transfers/{id}", delete(transfer_delete_handler))
        .route("/v1/events", get(events_handler))
        .route("/v1/fs/dirs", get(fs_dirs_handler))
        .route("/mcp", post(mcp_http_handler))
        .with_state(state)
}

async fn index_handler() -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    (headers, INDEX_HTML).into_response()
}

async fn wordmark_handler() -> Response {
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static("image/svg+xml")),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))],
        WORDMARK_SVG,
    )
        .into_response()
}

async fn icon_handler() -> Response {
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static("image/svg+xml")),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))],
        ICON_SVG,
    )
        .into_response()
}

async fn tokens_css_handler() -> Response {
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static("text/css; charset=utf-8")),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))],
        TOKENS_CSS,
    )
        .into_response()
}

async fn app_css_handler() -> Response {
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static("text/css; charset=utf-8")),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))],
        APP_CSS,
    )
        .into_response()
}

async fn app_js_handler() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript; charset=utf-8"),
        ),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))],
        APP_JS,
    )
        .into_response()
}

fn avatar_webp_response(bytes: &'static [u8]) -> Response {
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("image/webp")),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            ),
        ],
        bytes,
    )
        .into_response()
}

async fn avatar_gigi_handler() -> Response {
    avatar_webp_response(AVATAR_GIGI_WEBP)
}

async fn avatar_daedalus_handler() -> Response {
    avatar_webp_response(AVATAR_DAEDALUS_WEBP)
}

async fn avatar_davinci_handler() -> Response {
    avatar_webp_response(AVATAR_DAVINCI_WEBP)
}

async fn avatar_hephaestus_handler() -> Response {
    avatar_webp_response(AVATAR_HEPHAESTUS_WEBP)
}

async fn avatar_mimir_handler() -> Response {
    avatar_webp_response(AVATAR_MIMIR_WEBP)
}

async fn avatar_mick_handler() -> Response {
    avatar_webp_response(AVATAR_MICK_WEBP)
}

fn css_no_store(css: String) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/css; charset=utf-8"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    (headers, css).into_response()
}

async fn theme_css_handler(State(st): State<AppState>, Query(q): Query<ThemeQuery>) -> Response {
    let cfg = st.cfg.read().expect("cfg lock");
    let selection = q.mode.clone().unwrap_or_else(|| cfg.web_theme.clone());
    drop(cfg);
    let dirs = st.theme_dirs.read().expect("theme dirs lock").clone();
    let resolved = crate::theme::resolve_theme(&selection, &dirs);
    css_no_store(resolved.palette.to_css())
}

async fn theme_live_css_handler(State(st): State<AppState>) -> Response {
    let cfg = st.cfg.read().expect("cfg lock");
    let palette = ThemePalette::load_for_mode("omarchy", &cfg.omarchy_theme_dir);
    css_no_store(palette.to_css())
}

/// Free bytes available to unprivileged users on the filesystem holding path.
/// If the folder does not exist yet, the nearest existing parent is measured.
fn free_bytes_for(path: &std::path::Path) -> Option<u64> {
    let mut p = path.to_path_buf();
    while !p.exists() {
        if !p.pop() {
            return None;
        }
    }
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
}

async fn health_handler(State(st): State<AppState>) -> Response {
    let cfg = st.cfg.read().expect("cfg lock").clone();
    let staging_free = free_bytes_for(&cfg.staging_dir);
    let archive_free = if cfg.archive_enabled { free_bytes_for(&cfg.weights_library_dir) } else { None };
    let transfers = st.db.list_transfers().unwrap_or_default();
    let mut download_speed_bps: u64 = 0;
    let mut upload_speed_bps: u64 = 0;
    let mut active_downloads: usize = 0;
    let mut active_seeding: usize = 0;
    let mut session_downloaded_bytes: u64 = 0;
    let mut session_uploaded_bytes: u64 = 0;
    let mut peers_connected: u64 = 0;
    let mut quarantined_transfers: usize = 0;
    for t in &transfers {
        download_speed_bps = download_speed_bps.saturating_add(t.download_speed_bps);
        upload_speed_bps = upload_speed_bps.saturating_add(t.upload_speed_bps);
        session_downloaded_bytes = session_downloaded_bytes.saturating_add(t.progress_bytes);
        session_uploaded_bytes = session_uploaded_bytes.saturating_add(t.uploaded_bytes_total);
        match t.stage.as_str() {
            "downloading" | "vetting" | "verifying" | "metadata" | "queued" => {
                active_downloads += 1;
                peers_connected = peers_connected.saturating_add(t.peers as u64);
            }
            "seeding" => {
                active_seeding += 1;
                peers_connected = peers_connected.saturating_add(t.peers as u64);
            }
            "quarantined" => {
                quarantined_transfers += 1;
            }
            _ => {}
        }
    }
    let library = st.db.list_library(None).unwrap_or_default();
    let library_count = library.len();
    let mut models_count: usize = 0;
    let mut datasets_count: usize = 0;
    let mut tools_count: usize = 0;
    let mut vetted_count: usize = 0;
    let mut unvetted_count: usize = 0;
    let mut library_total_bytes: u64 = 0;
    for entry in &library {
        match entry.item_type.as_str() {
            "model" => models_count += 1,
            "dataset" => datasets_count += 1,
            "tool" => tools_count += 1,
            _ => {}
        }
        if entry.vetting_status == "vetted" {
            vetted_count += 1;
        } else {
            unvetted_count += 1;
        }
        library_total_bytes = library_total_bytes.saturating_add(entry.size_bytes);
    }
    let queue_items = st.db.list_queue().unwrap_or_default();
    let agent_queue_pending = queue_items.iter().filter(|q| q.status == "pending").count();
    let quarantine_reports = st.db.list_quarantine_reports().map(|v| v.len()).unwrap_or(0);
    let quarantine_count = quarantine_reports.max(quarantined_transfers);
    let upd = st.updater.status(cfg.check_updates);
    let update_available = upd.get("state").and_then(|v| v.as_str()) == Some("available");
    let latest_version = upd
        .get("available_version")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "update_available": update_available,
        "latest_version": latest_version,
        "storage_layout": cfg.storage_layout,
        "storage_mode": cfg.storage_mode(),
        "archive_enabled": cfg.archive_enabled,
        "vetting_enabled": cfg.vetting_enabled,
        "give_back_enabled": cfg.give_back_enabled,
        "give_back_max_ratio": cfg.give_back_max_ratio,
        "give_back_disk_cap_gb": cfg.give_back_disk_cap_gb,
        "rig_vram_gb": cfg.rig_vram_gb,
        "setup_completed": cfg.setup_completed,
        "staging_free_bytes": staging_free,
        "archive_free_bytes": archive_free,
        "download_speed_bps": download_speed_bps,
        "upload_speed_bps": upload_speed_bps,
        "active_downloads": active_downloads,
        "active_seeding": active_seeding,
        "active_swarms": active_downloads + active_seeding,
        "session_downloaded_bytes": session_downloaded_bytes,
        "session_uploaded_bytes": session_uploaded_bytes,
        "peers_connected": peers_connected,
        "dht_enabled": true,
        "library_count": library_count,
        "models_count": models_count,
        "datasets_count": datasets_count,
        "tools_count": tools_count,
        "vetted_count": vetted_count,
        "unvetted_count": unvetted_count,
        "library_total_bytes": library_total_bytes,
        "agent_queue_pending": agent_queue_pending,
        "agent_queue_auto_approve": cfg.agent_queue_auto_approve,
        "quarantine_count": quarantine_count,
        "news_refresh_seq": st.news_refresh_seq.load(std::sync::atomic::Ordering::SeqCst),
        "news_last_refreshed_at": st.news_last_refreshed_at.lock().ok().and_then(|g| g.clone()),
        "news_auto_refresh_minutes": NEWS_AUTO_REFRESH_INTERVAL.as_secs() / 60
    }))
    .into_response()
}

async fn daemon_restart_handler(State(st): State<AppState>) -> Response {
    let active_transfers = st
        .db
        .list_transfers()
        .unwrap_or_default()
        .into_iter()
        .filter(|t| {
            matches!(
                t.stage.as_str(),
                "queued" | "downloading" | "verifying" | "promoting" | "seeding" | "metadata"
            )
        })
        .count();
    if let Some(trigger) = st.shutdown_trigger.clone() {
        tracing::info!(
            active_transfers,
            "Daemon restart requested via POST /v1/daemon/restart"
        );
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            let _ = trigger.send("UI restart request");
        });
        return (
            StatusCode::ACCEPTED,
            Json(json!({
                "ok": true,
                "restarting": true,
                "active_transfers": active_transfers,
            })),
        )
            .into_response();
    }
    Json(json!({
        "ok": true,
        "restarting": false,
        "active_transfers": active_transfers,
        "note": "daemon shutdown channel not attached",
    }))
    .into_response()
}

async fn drops_handler(State(st): State<AppState>, Query(q): Query<DropsQuery>) -> Response {
    let kind = q.item_type.as_deref().or(q.asset_type.as_deref());
    if matches!(q.live.as_deref().map(|v| v.to_ascii_lowercase()).as_deref(), Some("1" | "true" | "yes"))
        && let Some(query) = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        let _ = crate::adapters::live_search_adapters(&st.db, query, kind).await;
    }
    let vetting = crate::db::default_vetting_for_kind(kind, q.vetting.as_deref());
    match st
        .db
        .search_catalog_filtered(kind, q.q.as_deref(), Some(vetting))
    {
        Ok(items) => Json(json!({ "items": items })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn inspect_handler(State(st): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
    match st.db.inspect_item(&id) {
        Ok(view) => Json(view).into_response(),
        Err(OmogError::NotFound(m)) => (StatusCode::NOT_FOUND, m).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn swarm_handler(
    State(st): State<AppState>,
    Query(q): Query<VettingFilterQuery>,
) -> Response {
    let vetting_enabled = st.cfg.read().expect("cfg lock").vetting_enabled;
    let give_back_enabled = st.cfg.read().expect("cfg lock").give_back_enabled;
    match (
        st.db.list_transfers_filtered(Some(crate::db::normalize_vetting_filter(q.vetting.as_deref()))),
        st.db.list_seed_rules(),
    ) {
        (Ok(transfers), Ok(seed_rules)) => Json(json!({
            "transfers": transfers,
            "seed_rules": seed_rules,
            "vetting_enabled": vetting_enabled,
            "give_back_enabled": give_back_enabled
        }))
        .into_response(),
        (Err(e), _) | (_, Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn library_handler(
    State(st): State<AppState>,
    Query(q): Query<VettingFilterQuery>,
) -> Response {
    let vetting = q
        .vetting
        .as_deref()
        .map(|v| crate::db::normalize_vetting_filter(Some(v)))
        .unwrap_or("all");
    match st
        .db
        .list_library_filtered(q.item_type.as_deref(), Some(vetting))
    {
        Ok(library) => Json(json!({ "library": library })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn get_quarantine_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match st.db.get_quarantine_report(&id) {
        Ok(rep) => Json(rep).into_response(),
        Err(OmogError::NotFound(m)) => (StatusCode::NOT_FOUND, m).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn delete_quarantine_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if id.contains('/') || id.contains("..") || id.contains('\\') {
        return (StatusCode::BAD_REQUEST, "invalid quarantine id").into_response();
    }
    let q_dir = st.cfg.read().expect("cfg lock").quarantine_dir.clone();
    let candidate = q_dir.join(&id);
    if candidate.exists() && candidate.starts_with(&q_dir) {
        if candidate.is_dir() {
            let _ = std::fs::remove_dir_all(&candidate);
        } else if candidate.is_file() {
            let _ = std::fs::remove_file(&candidate);
        }
    }
    match st.db.delete_quarantine_report(&id) {
        Ok(deleted) => {
            let _ = st.events_tx.send(format!("quarantine:deleted:{id}"));
            Json(json!({ "deleted": deleted, "id": id })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn update_seed_rules_handler(
    State(st): State<AppState>,
    Json(body): Json<SeedRuleBody>,
) -> Response {
    let rule = SeedRule {
        id: "give-back-endangered".into(),
        name: "Give-Back Endangered Swarms (<5 seeds)".into(),
        rare_seed_threshold: body.rare_seed_threshold.unwrap_or(5),
        max_ratio: body.max_ratio.unwrap_or(3.0),
        nvme_quota_gb: body.nvme_quota_gb.unwrap_or(500),
        enabled: body.enabled,
    };
    if let Err(e) = st.db.upsert_seed_rule(&rule) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    {
        let mut cfg = st.cfg.write().expect("cfg lock");
        cfg.give_back_enabled = rule.enabled;
        cfg.give_back_max_ratio = rule.max_ratio;
        cfg.give_back_disk_cap_gb = rule.nvme_quota_gb;
        cfg.give_back_rare_threshold = rule.rare_seed_threshold;
    }
    let _ = persist_config(&st);
    let _ = st.events_tx.send("seed_rules:updated".into());
    Json(rule).into_response()
}

/// Upper bound for the whole hardware/drive probe behind GET /v1/setup.
const SETUP_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

async fn get_setup_handler(State(st): State<AppState>) -> Response {
    // Clone the config under the lock, then probe hardware/drives off the async
    // executor with a hard deadline so a slow mount or hung tool can never stall
    // the Setup Wizard (or other requests) indefinitely.
    let cfg = st.cfg.read().expect("cfg lock").clone();
    let probe_cfg = cfg.clone();
    let probe = tokio::task::spawn_blocking(move || probe_cfg.detect_environment());
    match tokio::time::timeout(SETUP_PROBE_TIMEOUT, probe).await {
        Ok(Ok(detected)) => Json(json!({
            "config": cfg,
            "detected": detected
        }))
        .into_response(),
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("hardware scan failed: {e}") })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::GATEWAY_TIMEOUT,
            Json(json!({ "error": "hardware scan timed out; check mounted drives and retry" })),
        )
            .into_response(),
    }
}

async fn post_setup_handler(
    State(st): State<AppState>,
    Json(body): Json<SetupBody>,
) -> Response {
    if let Err(e) = validate_vetting_override(body.vetting_enabled, body.confirm_disable_vetting.as_deref()) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": e.to_string() }))).into_response();
    }
    let before = st.cfg.read().expect("cfg lock").clone();
    {
        let mut cfg = st.cfg.write().expect("cfg lock");
        cfg.storage_layout = body.storage_layout;
        if let Some(s) = body.staging_dir {
            cfg.staging_dir = PathBuf::from(s);
        }
        if let Some(ae) = body.archive_enabled {
            cfg.archive_enabled = ae;
        }
        if let Some(w) = body.weights_library_dir {
            cfg.weights_library_dir = PathBuf::from(w);
        }
        if let Some(st_dir) = body.separate_tools_dir {
            cfg.separate_tools_dir = st_dir;
        }
        if let Some(t) = body.tools_library_dir {
            cfg.tools_library_dir = PathBuf::from(t);
        }
        if let Some(sd) = body.separate_datasets_dir {
            cfg.separate_datasets_dir = sd;
        }
        if let Some(d) = body.datasets_library_dir {
            cfg.datasets_library_dir = PathBuf::from(d);
        }
        if let Some(q) = body.nvme_seeding_quota_gb {
            cfg.nvme_seeding_quota_gb = q;
        }
        if let Some(f) = body.archive_free_floor_gb {
            cfg.archive_free_floor_gb = f;
        }
        if let Some(v) = body.rig_vram_gb {
            cfg.rig_vram_gb = v;
        }
        cfg.vetting_enabled = body.vetting_enabled;
        cfg.give_back_enabled = body.give_back_enabled;
        if let Some(r) = body.give_back_max_ratio {
            cfg.give_back_max_ratio = r;
        }
        if let Some(c) = body.give_back_disk_cap_gb {
            cfg.give_back_disk_cap_gb = c;
        }
        cfg.setup_completed = true;
        if let Err(e) = cfg.validate() {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": e.to_string() }))).into_response();
        }
    }
    let rule = SeedRule {
        id: "give-back-endangered".into(),
        name: "Give-Back Endangered Swarms (<5 seeds)".into(),
        rare_seed_threshold: 5,
        max_ratio: body.give_back_max_ratio.unwrap_or(3.0),
        nvme_quota_gb: body.give_back_disk_cap_gb.unwrap_or(500),
        enabled: body.give_back_enabled,
    };
    let _ = st.db.upsert_seed_rule(&rule);
    let _ = st.events_tx.send("setup:completed".into());
    let persist_error = persist_config(&st);
    let cfg = st.cfg.read().expect("cfg lock");
    let mut restart_required: Vec<serde_json::Value> = Vec::new();
    for (field, why) in RESTART_FIELDS {
        let changed = match *field {
            "bind_addrs" => cfg.bind_addrs != before.bind_addrs,
            "bind_interface" => cfg.bind_interface != before.bind_interface,
            "state_dir" => cfg.state_dir != before.state_dir,
            "staging_dir" => cfg.staging_dir != before.staging_dir,
            "omarchy_theme_dir" => cfg.omarchy_theme_dir != before.omarchy_theme_dir,
            "bt_listen_port" => cfg.bt_listen_port != before.bt_listen_port,
            "bt_upnp_enabled" => cfg.bt_upnp_enabled != before.bt_upnp_enabled,
            _ => false,
        };
        if changed {
            restart_required.push(json!({ "field": field, "reason": why }));
        }
    }
    let mut out = json!({
        "saved": persist_error.is_none(),
        "config": &*cfg,
        "restart_required": restart_required
    });
    if let Some(e) = persist_error {
        out["persist_error"] = json!(e);
    }
    Json(out).into_response()
}

async fn post_vetting_handler(
    State(st): State<AppState>,
    Json(body): Json<VettingSettingBody>,
) -> Response {
    if let Err(e) = validate_vetting_override(body.vetting_enabled, body.confirm_disable_vetting.as_deref()) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": e.to_string() }))).into_response();
    }
    {
        let mut cfg = st.cfg.write().expect("cfg lock");
        cfg.vetting_enabled = body.vetting_enabled;
    }
    let persist_error = persist_config(&st);
    let _ = st.events_tx.send(format!("vetting:{}", body.vetting_enabled));
    let mut out = json!({
        "saved": persist_error.is_none() && st.config_path.is_some(),
        "vetting_enabled": body.vetting_enabled,
        "unvetted_tagging_active": !body.vetting_enabled
    });
    if let Some(e) = persist_error {
        out["persist_error"] = json!(e);
    }
    Json(out).into_response()
}
async fn sync_handler(State(st): State<AppState>, Json(body): Json<SyncBody>) -> Response {
    match sync_live_adapters(&st.db, body.adapter.as_deref()).await {
        Ok(summaries) => {
            let _ = st.events_tx.send("catalog:synced".into());
            Json(json!({ "summaries": summaries })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn queue_handler(State(st): State<AppState>) -> Response {
    match st.db.list_queue() {
        Ok(queue) => Json(json!({ "queue": queue })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

fn sanitize_slug_id(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
}

fn dir_size_bytes(path: &std::path::Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(path) else { return 0; };
    if m.file_type().is_symlink() { return 0; }
    if m.is_file() { return m.len(); }
    if !m.is_dir() { return 0; }
    std::fs::read_dir(path)
        .ok()
        .map(|rd| rd.flatten().map(|e| dir_size_bytes(&e.path())).sum())
        .unwrap_or(0)
}

fn first_http_webseed(webseeds_json: &str) -> Option<String> {
    let arr: Vec<String> = serde_json::from_str(webseeds_json).ok()?;
    arr.into_iter()
        .map(|u| u.trim().to_string())
        .find(|u| u.starts_with("http://") || u.starts_with("https://"))
}

fn move_to_quarantine(staging_path: &std::path::Path, quarantine_dir: &std::path::Path, transfer_id: &str) {
    if !staging_path.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(quarantine_dir);
    let dest = quarantine_dir.join(sanitize_slug_id(transfer_id));
    if dest.exists() {
        let _ = if dest.is_dir() { std::fs::remove_dir_all(&dest) } else { std::fs::remove_file(&dest) };
    }
    if std::fs::rename(staging_path, &dest).is_err() {
        // Cross-device fallback: copy files then remove staged copy
        if staging_path.is_file() {
            if std::fs::copy(staging_path, &dest).is_ok() {
                let _ = std::fs::remove_file(staging_path);
            }
        } else if staging_path.is_dir() {
            let _ = std::fs::create_dir_all(&dest);
            if let Ok(rd) = std::fs::read_dir(staging_path) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.is_file() {
                        let _ = std::fs::copy(&p, dest.join(entry.file_name()));
                    }
                }
            }
            let _ = std::fs::remove_dir_all(staging_path);
        }
    }
}

/// Runs the quarantine -> 5-check vetting -> Library promotion pipeline for a completed staged transfer.
pub async fn promote_completed_transfer(st: &AppState, tr: &crate::db::TransferRecord) -> Result<String> {
    let cfg = st.cfg.read().expect("cfg lock").clone();
    let staging_path = tr
        .staging_path
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| cfg.staging_dir.join(sanitize_slug_id(&tr.id)));

    let (item_type, slug, category, repo_id, version, license) = match st.db.get_variant(&tr.variant_id) {
        Ok((item, _)) => (
            item.item_type,
            if item.slug.is_empty() { sanitize_slug_id(&item.name) } else { item.slug },
            if item.category.is_empty() { "general".into() } else { item.category },
            item.repo_id,
            item.version,
            item.license,
        ),
        Err(_) => (
            "model".into(),
            sanitize_slug_id(&tr.variant_id),
            "general".into(),
            String::new(),
            String::new(),
            String::new(),
        ),
    };

    let mut vetting_tr = tr.clone();
    vetting_tr.stage = "vetting".into();
    vetting_tr.download_speed_bps = 0;
    vetting_tr.updated_ts = chrono::Utc::now().to_rfc3339();
    let _ = st.db.upsert_transfer(&vetting_tr);
    let _ = st.events_tx.send(format!("transfer:vetting:{}", tr.id));

    let folder_name = format!("{}-{}", sanitize_slug_id(&slug), sanitize_slug_id(&tr.id));
    let req = crate::promote::PromoteRequest {
        transfer_id: tr.id.clone(),
        staging_path: staging_path.clone(),
        item_type: item_type.clone(),
        slug: slug.clone(),
        category: category.clone(),
        repo_id: repo_id.clone(),
        version: version.clone(),
        license: license.clone(),
        folder_name,
        expected_sha256: None,
    };

    let cfg_clone = cfg.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        crate::promote::promote_staged_item(&cfg_clone, &req)
    })
    .await
    .map_err(|e| OmogError::Engine(format!("promotion worker failed: {e}")))??;

    match outcome {
        crate::promote::PromotionOutcome::Promoted {
            dest_dir,
            vetting_status,
            ..
        } => {
            let size_bytes = dir_size_bytes(&dest_dir);
            let now = chrono::Utc::now().to_rfc3339();
            let entry = crate::db::LibraryEntry {
                id: format!("promoted:{}", sanitize_slug_id(&tr.id)),
                item_type,
                category,
                dest_path: dest_dir.to_string_lossy().to_string(),
                verified_sha256: String::new(),
                header_check: if vetting_status == "vetted" { "passed".into() } else { "skipped_unvetted".into() },
                vetting_status: vetting_status.clone(),
                ready_for_json: "[]".into(),
                seeding_active: false,
                added_ts: now.clone(),
                size_bytes,
                torrent_path: None,
                magnet_uri: None,
                quarantine_report: None,
            };
            st.db.upsert_library_entry(&entry)?;
            let mut done = vetting_tr;
            done.stage = "complete".into();
            done.vetting_status = vetting_status;
            done.progress_bytes = done.total_bytes.max(size_bytes);
            done.total_bytes = done.total_bytes.max(size_bytes);
            done.updated_ts = now;
            done.error_msg = None;
            st.db.upsert_transfer(&done)?;
            let _ = st.events_tx.send(format!("transfer:promoted:{}", tr.id));
            let _ = st.events_tx.send("library:updated".into());
            Ok("complete".into())
        }
        crate::promote::PromotionOutcome::Quarantined { report } => {
            move_to_quarantine(&staging_path, &cfg.quarantine_dir, &tr.id);
            st.db.upsert_quarantine_report(&report)?;
            let mut held = vetting_tr;
            held.stage = "quarantined".into();
            held.vetting_status = "quarantined".into();
            held.updated_ts = chrono::Utc::now().to_rfc3339();
            held.error_msg = Some(report.reason.clone());
            st.db.upsert_transfer(&held)?;
            let _ = st.events_tx.send(format!("transfer:quarantined:{}", tr.id));
            Ok("quarantined".into())
        }
    }
}

/// Starts a real download for a catalog variant (BitTorrent magnet via engine, or direct HTTP webseed).
/// Never fakes a download: variants with neither a magnet URI nor a direct HTTP URL return an error.
pub async fn start_transfer_for_variant(
    st: &AppState,
    variant_id: &str,
    transfer_id: Option<String>,
) -> Result<crate::db::TransferRecord> {
    let (item, variant) = st.db.get_variant(variant_id)?;
    let tid = transfer_id.unwrap_or_else(|| {
        format!("tx-{}", &uuid::Uuid::new_v4().simple().to_string()[..10])
    });
    let cfg = st.cfg.read().expect("cfg lock").clone();
    let staging_path = cfg.staging_dir.join(sanitize_slug_id(&tid));
    let target_tier = if cfg.archive_enabled { "archive" } else { "staging" };
    let now = chrono::Utc::now().to_rfc3339();

    if crate::adapters::modelscope::is_modelscope_variant(&variant) {
        return modelscope_download::start(st, &item, &variant, tid, staging_path, target_tier, now);
    }
    if variant.id.starts_with("pf-") {
        if item.vetting_status == "quarantined" {
            return Err(OmogError::InvalidArg("this item is quarantined".into()));
        }
        if variant.terms_gated && variant.terms_accepted_at.is_none() {
            return Err(OmogError::InvalidArg(
                "Pirate Face requires accepting this repository's terms before downloading".into(),
            ));
        }
    }

    if variant.magnet_uri.trim().starts_with("magnet:?") {
        std::fs::create_dir_all(&staging_path)?;
        let magnet = variant.magnet_uri.trim().to_string();
        let (done_tx, done_rx) =
            tokio::sync::oneshot::channel::<Result<crate::engine::TransferSnapshot>>();
        let st_bg = st.clone();
        let tid_bg = tid.clone();
        let staging_bg = staging_path.clone();
        let size_bg = variant.size_bytes;

        let join = tokio::spawn(async move {
            let res = st_bg.engine.add_magnet(&magnet, staging_bg.clone()).await;
            let _ = st_bg.pending_magnets.lock().await.remove(&tid_bg);
            match done_tx.send(res) {
                Ok(()) => {}
                Err(Ok(snap)) => {
                    // Caller already returned early while metadata was resolving.
                    match st_bg.db.get_transfer(&tid_bg) {
                        Ok(mut cur) => {
                            cur.engine_id = Some(snap.id);
                            cur.progress_bytes = snap.progress_bytes;
                            cur.total_bytes = cur.total_bytes.max(size_bg).max(snap.total_bytes);
                            cur.uploaded_bytes_total = snap.uploaded_bytes;
                            cur.download_speed_bps = snap.download_speed_bps;
                            cur.upload_speed_bps = snap.upload_speed_bps;
                            cur.peers = snap.peers;
                            cur.updated_ts = chrono::Utc::now().to_rfc3339();
                            let _ = st_bg.db.upsert_transfer(&cur);
                            let _ = st_bg.events_tx.send(format!("transfer:progress:{tid_bg}"));
                        }
                        Err(_) => {
                            // Transfer was cancelled while resolving; remove from engine & clean staging.
                            let _ = st_bg.engine.remove(&snap.id, false).await;
                            let staging_root = st_bg.cfg.read().expect("cfg lock").staging_dir.clone();
                            if staging_bg.starts_with(&staging_root)
                                && staging_bg != staging_root
                                && staging_bg.exists()
                            {
                                let _ = std::fs::remove_dir_all(&staging_bg);
                            }
                        }
                    }
                }
                Err(Err(e)) => {
                    if let Ok(mut cur) = st_bg.db.get_transfer(&tid_bg) {
                        cur.stage = "error".into();
                        cur.error_msg = Some(e.to_string());
                        cur.updated_ts = chrono::Utc::now().to_rfc3339();
                        let _ = st_bg.db.upsert_transfer(&cur);
                        let _ = st_bg.events_tx.send(format!("transfer:error:{tid_bg}"));
                    }
                }
            }
        });
        let abort_handle = join.abort_handle();

        // Fast path: if metadata resolves quickly (active seeders or MockEngine), return the
        // attached engine_id immediately. Otherwise return HTTP 200 without blocking on 0-seeder magnets.
        match tokio::time::timeout(std::time::Duration::from_millis(250), done_rx).await {
            Ok(Ok(Ok(snap))) => {
                let tr = crate::db::TransferRecord {
                    id: tid.clone(),
                    variant_id: variant.id.clone(),
                    stage: "downloading".into(),
                    target_tier: target_tier.into(),
                    progress_bytes: snap.progress_bytes,
                    total_bytes: variant.size_bytes.max(snap.total_bytes),
                    uploaded_bytes_total: snap.uploaded_bytes,
                    ratio: 0.0,
                    seed_rule_id: None,
                    vetting_status: item.vetting_status.clone(),
                    updated_ts: now,
                    engine_id: Some(snap.id),
                    staging_path: Some(staging_path.to_string_lossy().to_string()),
                    download_speed_bps: snap.download_speed_bps,
                    upload_speed_bps: snap.upload_speed_bps,
                    peers: snap.peers,
                    error_msg: None,
                    quarantine_report: None,
                };
                st.db.upsert_transfer(&tr)?;
                let _ = st.events_tx.send(format!("transfer:started:{tid}"));
                return Ok(tr);
            }
            Ok(Ok(Err(e))) => {
                let _ = std::fs::remove_dir_all(&staging_path);
                return Err(e);
            }
            Ok(Err(_)) => {
                let _ = std::fs::remove_dir_all(&staging_path);
                return Err(OmogError::Engine("magnet resolver task terminated unexpectedly".into()));
            }
            Err(_elapsed) => {
                st.pending_magnets.lock().await.insert(tid.clone(), abort_handle);
                let tr = crate::db::TransferRecord {
                    id: tid.clone(),
                    variant_id: variant.id.clone(),
                    stage: "downloading".into(),
                    target_tier: target_tier.into(),
                    progress_bytes: 0,
                    total_bytes: variant.size_bytes,
                    uploaded_bytes_total: 0,
                    ratio: 0.0,
                    seed_rule_id: None,
                    vetting_status: item.vetting_status.clone(),
                    updated_ts: now,
                    engine_id: Some(format!("resolving:{tid}")),
                    staging_path: Some(staging_path.to_string_lossy().to_string()),
                    download_speed_bps: 0,
                    upload_speed_bps: 0,
                    peers: 0,
                    error_msg: None,
                    quarantine_report: None,
                };
                st.db.upsert_transfer(&tr)?;
                let _ = st.events_tx.send(format!("transfer:started:{tid}"));
                return Ok(tr);
            }
        }
    }

    let direct_http_url = first_http_webseed(&variant.webseeds_json).or_else(|| {
        let m = variant.magnet_uri.trim();
        if m.starts_with("http://") || m.starts_with("https://") {
            Some(m.to_string())
        } else {
            None
        }
    });

    if let Some(url) = direct_http_url {
        std::fs::create_dir_all(&staging_path)?;
        let tr = crate::db::TransferRecord {
            id: tid.clone(),
            variant_id: variant.id.clone(),
            stage: "downloading".into(),
            target_tier: target_tier.into(),
            progress_bytes: 0,
            total_bytes: variant.size_bytes,
            uploaded_bytes_total: 0,
            ratio: 0.0,
            seed_rule_id: None,
            vetting_status: item.vetting_status.clone(),
            updated_ts: now,
            engine_id: Some(format!("http:{tid}")),
            staging_path: Some(staging_path.to_string_lossy().to_string()),
            download_speed_bps: 0,
            upload_speed_bps: 0,
            peers: 1,
            error_msg: None,
            quarantine_report: None,
        };
        st.db.upsert_transfer(&tr)?;
        let _ = st.events_tx.send(format!("transfer:started:{tid}"));

        let st_bg = st.clone();
        let tr_bg = tr.clone();
        tokio::spawn(async move {
            let fname = url
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty() && !s.contains('?'))
                .unwrap_or("payload.bin");
            let dest_file = staging_path.join(fname);
            let client = reqwest::Client::builder()
                .user_agent(format!("Omog/{}", env!("CARGO_PKG_VERSION")))
                .build();
            let res = async {
                let c = client.map_err(|e| OmogError::Engine(e.to_string()))?;
                let resp = c.get(&url).send().await.map_err(|e| OmogError::Engine(e.to_string()))?;
                if !resp.status().is_success() {
                    return Err(OmogError::Engine(format!("HTTP {} downloading {url}", resp.status())));
                }
                let total = resp.content_length().unwrap_or(tr_bg.total_bytes);
                let mut file = tokio::fs::File::create(&dest_file).await?;
                let mut resp = resp;
                let mut downloaded = 0u64;
                use tokio::io::AsyncWriteExt;
                while let Some(bytes) = resp.chunk().await.map_err(|e| OmogError::Engine(e.to_string()))? {
                    file.write_all(&bytes).await?;
                    downloaded = downloaded.saturating_add(bytes.len() as u64);
                    let mut upd = tr_bg.clone();
                    upd.progress_bytes = downloaded;
                    upd.total_bytes = total.max(downloaded);
                    upd.updated_ts = chrono::Utc::now().to_rfc3339();
                    let _ = st_bg.db.upsert_transfer(&upd);
                }
                file.flush().await?;
                Ok::<u64, OmogError>(downloaded)
            }
            .await;

            match res {
                Ok(downloaded) => {
                    let mut done = tr_bg.clone();
                    done.progress_bytes = downloaded;
                    done.total_bytes = done.total_bytes.max(downloaded);
                    let _ = promote_completed_transfer(&st_bg, &done).await;
                }
                Err(e) => {
                    let mut failed = tr_bg.clone();
                    failed.stage = "error".into();
                    failed.error_msg = Some(e.to_string());
                    failed.updated_ts = chrono::Utc::now().to_rfc3339();
                    let _ = st_bg.db.upsert_transfer(&failed);
                    let _ = st_bg.events_tx.send(format!("transfer:error:{}", failed.id));
                }
            }
        });
        return Ok(tr);
    }

    Err(OmogError::InvalidArg(format!(
        "variant '{}' has no magnet URI or direct HTTP download URL; cannot start download",
        variant.id
    )))
}

/// Polls active engine-backed transfers once, syncing live progress to SQLite & SSE,
/// and running quarantine -> 5-check vetting -> Library promotion upon download completion.
pub async fn sync_transfers_once(st: &AppState) -> usize {
    let transfers = match st.db.list_transfers() {
        Ok(list) => list,
        Err(_) => return 0,
    };
    let mut touched = 0usize;
    for tr in transfers {
        if !matches!(tr.stage.as_str(), "downloading" | "verifying" | "paused" | "seeding") {
            continue;
        }
        let Some(engine_id) = tr.engine_id.clone() else {
            continue;
        };
        if engine_id.starts_with("http:") || engine_id.starts_with("resolving:") {
            continue;
        }
        let Ok(snap) = st.engine.status(&engine_id).await else {
            continue;
        };
        touched += 1;
        let is_library_seed = tr.id.starts_with("seed:");

        if snap.finished && tr.stage != "seeding" && !is_library_seed {
            // Stop/remove from engine without deleting staged files so Give-Back stays OFF
            // and promotion can safely move/copy the payload.
            let _ = st.engine.remove(&engine_id, false).await;
            let mut ready = tr.clone();
            ready.progress_bytes = snap.progress_bytes.max(snap.total_bytes);
            ready.total_bytes = snap.total_bytes.max(tr.total_bytes);
            ready.uploaded_bytes_total = snap.uploaded_bytes;
            ready.download_speed_bps = 0;
            ready.upload_speed_bps = 0;
            ready.peers = snap.peers;
            if ready.total_bytes > 0 {
                ready.ratio = ready.uploaded_bytes_total as f64 / ready.total_bytes as f64;
            }
            if let Err(e) = promote_completed_transfer(st, &ready).await {
                ready.stage = "error".into();
                ready.error_msg = Some(e.to_string());
                ready.updated_ts = chrono::Utc::now().to_rfc3339();
                let _ = st.db.upsert_transfer(&ready);
                let _ = st.events_tx.send(format!("transfer:error:{}", ready.id));
            }
            continue;
        }

        let next_stage = if snap.paused {
            "paused"
        } else if is_library_seed || tr.stage == "seeding" {
            "seeding"
        } else if snap.state == "verifying" {
            "verifying"
        } else {
            "downloading"
        };
        let total = snap.total_bytes.max(tr.total_bytes);
        let ratio = if total > 0 {
            snap.uploaded_bytes as f64 / total as f64
        } else {
            tr.ratio
        };
        let changed = tr.progress_bytes != snap.progress_bytes
            || tr.total_bytes != total
            || tr.uploaded_bytes_total != snap.uploaded_bytes
            || tr.stage != next_stage
            || tr.download_speed_bps != snap.download_speed_bps
            || tr.upload_speed_bps != snap.upload_speed_bps
            || tr.peers != snap.peers;

        if changed {
            let mut upd = tr.clone();
            upd.stage = next_stage.into();
            upd.progress_bytes = snap.progress_bytes;
            upd.total_bytes = total;
            upd.uploaded_bytes_total = snap.uploaded_bytes;
            upd.ratio = ratio;
            upd.download_speed_bps = snap.download_speed_bps;
            upd.upload_speed_bps = snap.upload_speed_bps;
            upd.peers = snap.peers;
            upd.updated_ts = chrono::Utc::now().to_rfc3339();
            let _ = st.db.upsert_transfer(&upd);
            let _ = st.events_tx.send(format!("transfer:progress:{}", upd.id));
        }
    }
    touched
}

// ---------------------------------------------------------------------------
// YOLO Mode: opt-in auto-approval of Agent Queue download requests.
// ---------------------------------------------------------------------------

/// Why a request may not be auto-approved even when YOLO Mode is ON (None = eligible).
fn yolo_block_reason(q: &crate::db::AgentQueueItem) -> Option<String> {
    if q.terms_gated && q.terms_accepted_at.is_none() {
        return Some("YOLO Mode skipped: terms-gated item needs terms accepted on the source site and a manual approval".into());
    }
    if q.has_pickle {
        return Some("YOLO Mode skipped: pickle files need manual review".into());
    }
    if !q.fits_rig {
        return Some("YOLO Mode skipped: variant exceeds this rig's VRAM; needs manual approval".into());
    }
    None
}

/// Auto-approves one pending Agent Queue request through the exact same transfer pipeline as a
/// manual approval (POST /v1/queue/{id}/approve -> start_transfer_for_variant; the Vetting Gate
/// still runs on completion). Returns the updated queue item plus the started transfer, if any.
pub async fn yolo_auto_approve(
    st: &AppState,
    req_id: &str,
) -> Result<(crate::db::AgentQueueItem, Option<crate::db::TransferRecord>)> {
    let item = st.db.get_queue_item(req_id)?;
    if item.status != "pending" {
        return Ok((item, None));
    }
    if let Some(reason) = yolo_block_reason(&item) {
        let kept = st.db.set_queue_yolo_decision(req_id, "pending", "", &reason)?;
        return Ok((kept, None));
    }
    match start_transfer_for_variant(st, &item.variant_id, Some(format!("tx-{}", sanitize_slug_id(req_id)))).await {
        Ok(tr) => {
            let done = st.db.set_queue_yolo_decision(
                req_id,
                "auto_approved",
                "yolo_auto",
                "Auto-approved by YOLO Mode; Vetting Gate still runs on the download",
            )?;
            let _ = st.events_tx.send(format!("queue:approved:{req_id}"));
            let _ = st.events_tx.send(format!("queue:auto_approved:{req_id}"));
            Ok((done, Some(tr)))
        }
        Err(e) => {
            let kept = st.db.set_queue_yolo_decision(
                req_id,
                "pending",
                "",
                &format!("YOLO Mode could not start the download ({e}); left pending for manual review"),
            )?;
            let _ = st.events_tx.send(format!("queue:staged:{req_id}"));
            Ok((kept, None))
        }
    }
}

/// Daemon pickup for requests staged by other local processes (stdio MCP, CLI, TUI) while YOLO
/// Mode was ON. If YOLO Mode is OFF, stale pickup flags are cleared so nothing is auto-approved.
pub async fn process_yolo_requested(st: &AppState) -> usize {
    let on = st.cfg.read().expect("cfg lock").agent_queue_auto_approve;
    if !on {
        let _ = st.db.clear_yolo_requested();
        return 0;
    }
    let items = st.db.list_yolo_requested_pending().unwrap_or_default();
    let mut n = 0;
    for q in items {
        if yolo_auto_approve(st, &q.req_id).await.is_ok() {
            n += 1;
        }
    }
    n
}

fn yolo_response(item: &crate::db::AgentQueueItem, transfer: Option<&crate::db::TransferRecord>, yolo_on: bool) -> serde_json::Value {
    let mut val = serde_json::to_value(item).unwrap_or_else(|_| json!({}));
    if let Some(obj) = val.as_object_mut() {
        obj.insert("yolo_mode".into(), json!(yolo_on));
        obj.insert("download_started".into(), json!(transfer.is_some()));
        if let Some(tr) = transfer {
            obj.insert("transfer".into(), serde_json::to_value(tr).unwrap_or(serde_json::Value::Null));
        }
        let msg = if item.auto_approved {
            "YOLO Mode is ON: request auto-approved and download started. The Vetting Gate still runs on the download."
        } else if item.status == "pending" && yolo_on {
            "YOLO Mode is ON, but this request stays pending for manual approval."
        } else if item.status == "pending" {
            "Queued in the Agent Queue: pending, awaiting user approval."
        } else {
            "Recorded in the Agent Queue."
        };
        obj.insert("message".into(), json!(msg));
    }
    val
}

async fn get_agent_queue_auto_approve_handler(State(st): State<AppState>) -> Response {
    let on = st.cfg.read().expect("cfg lock").agent_queue_auto_approve;
    Json(json!({ "agent_queue_auto_approve": on })).into_response()
}

#[derive(Debug, Deserialize)]
struct YoloToggleBody {
    #[serde(alias = "agent_queue_auto_approve")]
    enabled: bool,
}

/// Local-user toggle (Web UI Agent Queue checkbox / Settings). MCP has no tool that reaches this.
async fn post_agent_queue_auto_approve_handler(
    State(st): State<AppState>,
    Json(body): Json<YoloToggleBody>,
) -> Response {
    let previous;
    {
        let mut cfg = st.cfg.write().expect("cfg lock");
        previous = cfg.clone();
        cfg.agent_queue_auto_approve = body.enabled;
    }
    if !body.enabled {
        let _ = st.db.clear_yolo_requested();
    }
    if let Some(e) = persist_config(&st) {
        *st.cfg.write().expect("cfg lock") = previous;
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, format!("could not save config.toml: {e}"));
    }
    let _ = st.events_tx.send(json!({ "event": "settings.changed", "agent_queue_auto_approve": body.enabled }).to_string());
    Json(json!({ "agent_queue_auto_approve": body.enabled, "saved": st.config_path.is_some() })).into_response()
}

async fn approve_queue_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let queue_item = match st.db.list_queue() {
        Ok(list) => match list.into_iter().find(|q| q.req_id == id) {
            Some(q) => q,
            None => return json_error(StatusCode::NOT_FOUND, format!("queue request '{id}' not found")),
        },
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let transfer = match start_transfer_for_variant(&st, &queue_item.variant_id, Some(format!("tx-{}", sanitize_slug_id(&id)))).await {
        Ok(tr) => tr,
        Err(OmogError::InvalidArg(m)) => return json_error(StatusCode::UNPROCESSABLE_ENTITY, m),
        Err(OmogError::NotFound(m)) => return json_error(StatusCode::NOT_FOUND, m),
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    match st.db.set_queue_status(&id, "approved") {
        Ok(item) => {
            let _ = st.events_tx.send(format!("queue:approved:{id}"));
            let mut val = serde_json::to_value(&item).unwrap_or_else(|_| json!({}));
            if let Some(obj) = val.as_object_mut() {
                obj.insert("transfer".into(), serde_json::to_value(&transfer).unwrap_or(serde_json::Value::Null));
            }
            Json(val).into_response()
        }
        Err(OmogError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn transfer_pause_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let mut tr = match st.db.get_transfer(&id) {
        Ok(t) => t,
        Err(OmogError::NotFound(m)) => return json_error(StatusCode::NOT_FOUND, m),
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    if let Some(eid) = tr.engine_id.as_deref()
        && !eid.starts_with("http:")
        && !eid.starts_with("resolving:")
        && let Err(e) = st.engine.pause(eid).await
    {
        return json_error(StatusCode::BAD_GATEWAY, e);
    }
    tr.stage = "paused".into();
    tr.download_speed_bps = 0;
    tr.upload_speed_bps = 0;
    tr.updated_ts = chrono::Utc::now().to_rfc3339();
    if let Err(e) = st.db.upsert_transfer(&tr) {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, e);
    }
    let _ = st.events_tx.send(format!("transfer:paused:{id}"));
    Json(tr).into_response()
}

async fn transfer_resume_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let mut tr = match st.db.get_transfer(&id) {
        Ok(t) => t,
        Err(OmogError::NotFound(m)) => return json_error(StatusCode::NOT_FOUND, m),
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    if let Some(eid) = tr.engine_id.as_deref()
        && !eid.starts_with("http:")
        && !eid.starts_with("resolving:")
        && let Err(e) = st.engine.resume(eid).await
    {
        return json_error(StatusCode::BAD_GATEWAY, e);
    }
    tr.stage = if tr.id.starts_with("seed:") { "seeding".into() } else { "downloading".into() };
    tr.updated_ts = chrono::Utc::now().to_rfc3339();
    if let Err(e) = st.db.upsert_transfer(&tr) {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, e);
    }
    let _ = st.events_tx.send(format!("transfer:resumed:{id}"));
    Json(tr).into_response()
}

async fn transfer_cancel_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let tr = match st.db.get_transfer(&id) {
        Ok(t) => t,
        Err(OmogError::NotFound(m)) => return json_error(StatusCode::NOT_FOUND, m),
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    if let Some(handle) = st.pending_magnets.lock().await.remove(&id) {
        handle.abort();
    }
    if let Some(lib_id) = id.strip_prefix("seed:") {
        let _ = crate::vetting::stop_seeding_library_item(&st.db, st.engine.as_ref(), lib_id).await;
    } else if let Some(eid) = tr.engine_id.as_deref()
        && !eid.starts_with("http:")
        && !eid.starts_with("resolving:")
    {
        let _ = st.engine.remove(eid, false).await;
    }
    // Only clean up staging_path if the transfer was still in staging (never touch library files).
    if matches!(tr.stage.as_str(), "downloading" | "paused" | "verifying" | "error")
        && let Some(sp) = tr.staging_path.as_deref()
    {
        let staging_root = st.cfg.read().expect("cfg lock").staging_dir.clone();
        let p = PathBuf::from(sp);
        if p.starts_with(&staging_root) && p != staging_root && p.exists() {
            let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        }
    }
    let _ = st.db.delete_transfer(&id);
    let _ = st.events_tx.send(format!("transfer:cancelled:{id}"));
    Json(json!({ "cancelled": true, "id": id })).into_response()
}

async fn transfer_delete_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    transfer_cancel_handler(State(st), AxumPath(id)).await
}

async fn reject_queue_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match st.db.set_queue_status(&id, "rejected") {
        Ok(item) => {
            let _ = st.events_tx.send(format!("queue:rejected:{id}"));
            Json(item).into_response()
        }
        Err(OmogError::NotFound(m)) => (StatusCode::NOT_FOUND, m).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn events_handler(
    State(st): State<AppState>,
) -> Sse<impl Stream<Item = std::result::Result<Event, Infallible>>> {
    let rx = st.events_tx.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|msg| match msg {
        Ok(data) => Some(Ok(Event::default().data(data))),
        Err(_) => None,
    });
    // An SSE response never ends on its own. Without this, an open Web UI tab keeps the
    // connection alive and axum's graceful shutdown waits for it forever, so the daemon
    // stays alive (still holding the librqbit BitTorrent port) until it is SIGKILLed.
    let mut stop = st.shutdown_rx.clone();
    let stream = futures_util::StreamExt::take_until(stream, async move {
        loop {
            if *stop.borrow_and_update() {
                break;
            }
            if stop.changed().await.is_err() {
                // No daemon shutdown signal wired (e.g. tests / MCP HTTP): never end early.
                std::future::pending::<()>().await;
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn mcp_http_handler(State(st): State<AppState>, Json(req): Json<JsonRpcRequest>) -> Response {
    let cfg = st.cfg.read().expect("cfg lock").clone();
    let is_stage = req.method == "tools/call"
        && req.params.get("name").and_then(|v| v.as_str()) == Some("stage_download_request");
    let before: std::collections::HashSet<String> = if is_stage {
        st.db.list_queue().unwrap_or_default().into_iter().map(|q| q.req_id).collect()
    } else {
        Default::default()
    };
    match handle_rpc(req, &cfg, &st.db) {
        Some(mut resp) => {
            // YOLO Mode: auto-approve the request this MCP call just staged, through the same
            // pipeline as a manual approval. The MCP call itself can never turn YOLO Mode on.
            if is_stage && cfg.agent_queue_auto_approve {
                let fresh = st
                    .db
                    .list_queue()
                    .unwrap_or_default()
                    .into_iter()
                    .find(|q| !before.contains(&q.req_id) && q.status == "pending");
                if let Some(q) = fresh
                    && let Ok((done, tr)) = yolo_auto_approve(&st, &q.req_id).await
                {
                    rewrite_mcp_stage_result(&mut resp, &yolo_response(&done, tr.as_ref(), true));
                }
            }
            Json(resp).into_response()
        }
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// Replaces the JSON payload embedded in an MCP tools/call text result.
fn rewrite_mcp_stage_result(resp: &mut crate::mcp::JsonRpcResponse, payload: &serde_json::Value) {
    if let Some(text) = resp
        .result
        .as_mut()
        .and_then(|r| r.get_mut("content"))
        .and_then(|c| c.get_mut(0))
        .and_then(|c| c.get_mut("text"))
        && text.is_string()
        && let Ok(pretty) = serde_json::to_string_pretty(payload)
    {
        *text = serde_json::Value::String(pretty);
    }
}

pub fn compute_bar_status(cfg: &OmogConfig, db: &Database) -> serde_json::Value {
    let transfers = db.list_transfers().unwrap_or_default();
    let queue = db.list_queue().unwrap_or_default();
    let downloading = transfers.iter().filter(|t| t.stage == "downloading").count();
    let seeding = transfers.iter().filter(|t| t.stage == "seeding").count();
    let quarantined = transfers.iter().filter(|t| t.stage == "quarantined").count();
    let pending_reqs = queue.iter().filter(|q| q.status == "pending").count();

    let mut classes: Vec<&str> = Vec::new();
    if quarantined > 0 {
        classes.push("quarantined");
    }
    if pending_reqs > 0 {
        classes.push("agent-pending");
    }
    if downloading > 0 || seeding > 0 {
        classes.push("active");
    }
    if classes.is_empty() {
        classes.push("idle");
    }

    let mut text = String::from("[omog]");
    if downloading > 0 || seeding > 0 {
        text.push_str(&format!(" ↓ {downloading} ↑ {seeding}"));
    } else {
        text.push_str(" idle");
    }
    if pending_reqs > 0 {
        text.push_str(&format!(" · {pending_reqs} agent req"));
    }
    if quarantined > 0 {
        text.push_str(&format!(" · {quarantined} quarantined"));
    }

    let tooltip = format!(
        "Omog · {downloading} downloading · {seeding} seeding · {quarantined} quarantined
Vetting: {} · Give-Back: {}
Staging: {}
Archive: {}
{pending_reqs} agent request(s) waiting",
        if cfg.vetting_enabled { "ON" } else { "OFF (unvetted)" },
        if cfg.give_back_enabled { "ON" } else { "OFF (opt-in)" },
        cfg.staging_dir.display(),
        cfg.weights_library_dir.display(),
    );

    let class_val = if classes.len() == 1 {
        json!(classes[0])
    } else {
        json!(classes)
    };

    json!({
        "text": text,
        "tooltip": tooltip,
        "class": class_val
    })
}

pub fn bind_listener_freebind(addr: SocketAddr) -> Result<TcpListener> {
    let domain = match addr {
        SocketAddr::V4(_) => Domain::IPV4,
        SocketAddr::V6(_) => Domain::IPV6,
    };
    let sock = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    sock.set_reuse_address(true)?;
    #[cfg(target_os = "linux")]
    {
        let _ = sock.set_freebind_v4(true);
    }
    sock.bind(&addr.into())?;
    sock.listen(128)?;
    sock.set_nonblocking(true)?;
    let std_listener: std::net::TcpListener = sock.into();
    Ok(TcpListener::from_std(std_listener)?)
}

pub async fn serve_daemon(
    cfg: OmogConfig,
    db: Database,
    config_path: PathBuf,
    use_mock_engine: bool,
) -> Result<()> {
    cfg.validate()?;
    ensure_daemon_dirs(&cfg)?;
    // Keep DB seed_rules strictly aligned with config.toml (Give-Back stays OFF unless explicitly enabled).
    let gb_rule = SeedRule {
        id: "give-back-endangered".into(),
        name: "Give-Back Endangered Swarms (<5 seeds)".into(),
        rare_seed_threshold: cfg.give_back_rare_threshold,
        max_ratio: cfg.give_back_max_ratio,
        nvme_quota_gb: cfg.give_back_disk_cap_gb,
        enabled: cfg.give_back_enabled,
    };
    let _ = db.upsert_seed_rule(&gb_rule);

    let (events_tx, _) = broadcast::channel(128);
    let _watcher = spawn_theme_watcher(cfg.omarchy_theme_dir.clone(), events_tx.clone());
    let bind_addrs = cfg.bind_addrs.clone();
    let engine_cfg = cfg.clone();
    let mut state = AppState::new(cfg, db, events_tx);
    state.config_path = Some(config_path);

    // Install signal handlers before announcing readiness so an early SIGTERM is handled gracefully.
    let shutdown = ShutdownSignals::install();
    state.shutdown_rx = shutdown.subscribe();
    state.shutdown_trigger = Some(shutdown.request_sender());

    if !use_mock_engine {
        let rqbit = crate::engine::rqbit::RqbitEngine::start(
            engine_cfg.staging_dir.clone(),
            engine_cfg.state_dir.clone(),
            engine_cfg.bind_interface.clone(),
            true,
            engine_cfg.vetting_enabled,
            engine_cfg.bt_listen_port,
            engine_cfg.bt_upnp_enabled,
        )
        .await?;
        tracing::info!(
            "RqbitEngine started (port={}, upnp={}, persistence=off, auto_seed=off)",
            engine_cfg.bt_listen_port,
            engine_cfg.bt_upnp_enabled
        );
        state.engine = Arc::new(rqbit);
    } else {
        tracing::info!("Daemon starting with offline MockEngine (--mock-engine)");
    }

    // Hourly background news refresh. Skipped with --mock-engine so isolated/offline
    // runs never contact external feed servers.
    let news_task = if use_mock_engine {
        tracing::info!("Background news refresh disabled (--mock-engine)");
        None
    } else {
        Some(tokio::spawn(news_auto_refresh_loop(state.clone(), shutdown.subscribe())))
    };

    // Isolated mock daemons stay offline unless a test explicitly supplies an update server.
    let update_task = if !use_mock_engine || state.updater.has_custom_source() {
        Some(tokio::spawn(crate::updater::background_loop(state.clone(), shutdown.subscribe())))
    } else {
        None
    };

    let watcher_state = state.clone();
    let watcher_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(2));
        loop {
            interval.tick().await;
            let _ = sync_transfers_once(&watcher_state).await;
            let _ = process_yolo_requested(&watcher_state).await;
        }
    });

    let engine = state.engine.clone();
    let router = build_router(state);

    let mut handles = Vec::new();
    for raw in bind_addrs {
        let addr: SocketAddr = raw
            .parse()
            .map_err(|e| OmogError::InvalidConfig(format!("invalid bind addr '{raw}': {e}")))?;
        let listener = bind_listener_freebind(addr)?;
        let app = router.clone();
        let mut stop = shutdown.subscribe();
        tracing::info!("Omog daemon listening on http://{addr}");
        handles.push(tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = stop.changed().await;
                })
                .await;
        }));
    }

    let signal = shutdown.wait().await;
    tracing::info!("Omog daemon received {signal}; shutting down");
    shutdown.trigger();

    // Bounded drain of the HTTP servers. SSE streams end on the shutdown signal above;
    // this deadline also covers any other stuck in-flight request.
    let mut servers = handles;
    let drained = tokio::time::timeout(HTTP_DRAIN_TIMEOUT, async {
        for h in servers.iter_mut() {
            let _ = h.await;
        }
    })
    .await
    .is_ok();
    if !drained {
        tracing::warn!(
            "HTTP connections did not drain within {:?}; closing them now",
            HTTP_DRAIN_TIMEOUT
        );
        for h in &servers {
            h.abort();
        }
    }
    watcher_task.abort();
    if let Some(task) = update_task {
        task.abort();
    }
    if let Some(task) = news_task {
        task.abort();
    }

    // Stop the torrent engine so the BitTorrent listen port, UPnP and DHT are released
    // before the process exits.
    engine.shutdown().await;
    tracing::info!("Omog daemon stopped");
    Ok(())
}

/// Max time to wait for HTTP connections to finish after a shutdown signal.
const HTTP_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);


/// Creates the daemon's working directories on cold start so a brand-new user who skips
/// `omog setup` still gets a green `omog doctor`. Existing directories are left as-is.
pub fn ensure_daemon_dirs(cfg: &crate::config::OmogConfig) -> Result<()> {
    let mut dirs = vec![
        cfg.state_dir.clone(),
        cfg.staging_dir.clone(),
        cfg.quarantine_dir.clone(),
    ];
    if cfg.archive_enabled {
        dirs.push(cfg.weights_library_dir.clone());
        // Separate tools folder, or the shared <weights>/AI-Tools folder doctor checks.
        dirs.push(cfg.effective_tools_dir());
        if cfg.separate_datasets_dir {
            dirs.push(cfg.datasets_library_dir.clone());
        }
    }
    for dir in dirs {
        if dir.as_os_str().is_empty() {
            continue;
        }
        std::fs::create_dir_all(&dir).map_err(|e| {
            OmogError::Io(std::io::Error::new(
                e.kind(),
                format!("cannot create directory {}: {e}", dir.display()),
            ))
        })?;
    }
    Ok(())
}


/// Ctrl+C (SIGINT) and SIGTERM handling for `omog daemon`.
/// Handlers are installed up front; a background task records the first signal received.
struct ShutdownSignals {
    tx: tokio::sync::watch::Sender<bool>,
    name_tx: Arc<tokio::sync::watch::Sender<&'static str>>,
    name_rx: tokio::sync::watch::Receiver<&'static str>,
}

impl ShutdownSignals {
    fn install() -> Self {
        let (tx, _) = tokio::sync::watch::channel(false);
        let (name_tx, name_rx) = tokio::sync::watch::channel("");
        let name_tx = Arc::new(name_tx);
        let task_name_tx = Arc::clone(&name_tx);
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let mut sigint = signal(SignalKind::interrupt()).ok();
            let mut sigterm = signal(SignalKind::terminate()).ok();
            tokio::spawn(async move {
                async fn recv(sig: &mut Option<tokio::signal::unix::Signal>) {
                    match sig {
                        Some(s) => {
                            let _ = s.recv().await;
                        }
                        None => std::future::pending::<()>().await,
                    }
                }
                let name = tokio::select! {
                    _ = recv(&mut sigint) => "SIGINT",
                    _ = recv(&mut sigterm) => "SIGTERM",
                };
                let _ = task_name_tx.send(name);
            });
        }
        #[cfg(not(unix))]
        {
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                let _ = task_name_tx.send("Ctrl+C");
            });
        }
        Self { tx, name_tx, name_rx }
    }

    fn subscribe(&self) -> tokio::sync::watch::Receiver<bool> {
        self.tx.subscribe()
    }

    fn request_sender(&self) -> Arc<tokio::sync::watch::Sender<&'static str>> {
        Arc::clone(&self.name_tx)
    }

    fn trigger(&self) {
        let _ = self.tx.send(true);
    }

    async fn wait(&self) -> &'static str {
        let mut rx = self.name_rx.clone();
        while rx.borrow_and_update().is_empty() {
            if rx.changed().await.is_err() {
                return "shutdown request";
            }
        }
        *rx.borrow()
    }
}


// ---------------------------------------------------------------------------
// Omog v2 Phase 1 endpoints: themes, settings, news, library seeding
// ---------------------------------------------------------------------------

fn json_error(status: StatusCode, msg: impl ToString) -> Response {
    (status, Json(json!({ "error": msg.to_string() }))).into_response()
}

fn persist_config(st: &AppState) -> Option<String> {
    let path = st.config_path.as_ref()?;
    let cfg = st.cfg.read().expect("cfg lock").clone();
    match cfg.save(Some(path)) {
        Ok(_) => None,
        Err(e) => Some(e.to_string()),
    }
}

fn theme_changed_payload(st: &AppState, reason: &str) -> String {
    let web_theme = st.cfg.read().expect("cfg lock").web_theme.clone();
    let dirs = st.theme_dirs.read().expect("theme dirs lock").clone();
    let r = crate::theme::resolve_theme(&web_theme, &dirs);
    json!({
        "event": "theme.changed",
        "reason": reason,
        "web_theme": web_theme,
        "id": r.id,
        "name": r.name,
        "source": r.source,
        "mode": r.palette.mode,
        "fallback": r.fallback,
    })
    .to_string()
}

async fn themes_handler(State(st): State<AppState>) -> Response {
    let web_theme = st.cfg.read().expect("cfg lock").web_theme.clone();
    let dirs = st.theme_dirs.read().expect("theme dirs lock").clone();
    let themes = crate::theme::discover_themes(&dirs);
    let resolved = crate::theme::resolve_theme(&web_theme, &dirs);
    Json(json!({
        "web_theme": web_theme,
        "omarchy_available": crate::theme::omarchy_active_present(&dirs),
        "resolved": {
            "id": resolved.id,
            "name": resolved.name,
            "source": resolved.source,
            "mode": resolved.palette.mode,
            "fallback": resolved.fallback,
        },
        "themes": themes,
    }))
    .into_response()
}

fn settings_json(cfg: &OmogConfig) -> serde_json::Value {
    json!({
        "web_theme": cfg.web_theme,
        "news_policy_enabled": cfg.news_policy_enabled,
        "show_news_ticker": cfg.show_news_ticker,
        "check_updates": cfg.check_updates,
        "dashboard_vitals": cfg.dashboard_vitals,
        "footer_widgets": cfg.footer_widgets,
        "available_vitals": crate::config::VITALS_WIDGETS,
        "available_widgets": crate::config::VITALS_WIDGETS,
        "default_dashboard_vitals": crate::config::default_dashboard_vitals(),
        "default_footer_widgets": crate::config::default_footer_widgets(),
        "vetting_enabled": cfg.vetting_enabled,
        "give_back_enabled": cfg.give_back_enabled,
        "agent_queue_auto_approve": cfg.agent_queue_auto_approve,
        "default_vetting_filter": crate::db::DEFAULT_VETTING_FILTER,
        "storage_mode": cfg.storage_mode(),
        "resolved_trackers": cfg.resolved_trackers(),
        "config": cfg,
    })
}

async fn get_settings_handler(State(st): State<AppState>) -> Response {
    let cfg = st.cfg.read().expect("cfg lock").clone();
    Json(settings_json(&cfg)).into_response()
}

#[derive(Debug, Deserialize, Default)]
struct SettingsBody {
    #[serde(default)]
    web_theme: Option<String>,
    #[serde(default)]
    news_policy_enabled: Option<bool>,
    #[serde(default)]
    show_news_ticker: Option<bool>,
    #[serde(default)]
    check_updates: Option<bool>,
    #[serde(default)]
    dashboard_vitals: Option<Vec<String>>,
    #[serde(default)]
    footer_widgets: Option<Vec<String>>,
    #[serde(default)]
    vetting_enabled: Option<bool>,
    #[serde(default)]
    confirm_disable_vetting: Option<String>,
    // Direct Settings edits (01-08): every config.toml field is editable in place.
    #[serde(default)]
    default_theme_mode: Option<String>,
    #[serde(default)]
    theme_follow_omarchy: Option<bool>,
    #[serde(default)]
    omarchy_theme_dir: Option<String>,
    #[serde(default)]
    storage_layout: Option<String>,
    #[serde(default)]
    staging_dir: Option<String>,
    #[serde(default)]
    quarantine_dir: Option<String>,
    #[serde(default)]
    state_dir: Option<String>,
    #[serde(default)]
    archive_enabled: Option<bool>,
    #[serde(default)]
    weights_library_dir: Option<String>,
    #[serde(default)]
    separate_tools_dir: Option<bool>,
    #[serde(default)]
    tools_library_dir: Option<String>,
    #[serde(default)]
    separate_datasets_dir: Option<bool>,
    #[serde(default)]
    datasets_library_dir: Option<String>,
    #[serde(default)]
    nvme_seeding_quota_gb: Option<u64>,
    #[serde(default)]
    archive_free_floor_gb: Option<u64>,
    #[serde(default)]
    rig_vram_gb: Option<f32>,
    #[serde(default)]
    give_back_enabled: Option<bool>,
    #[serde(default)]
    give_back_max_ratio: Option<f64>,
    #[serde(default)]
    give_back_disk_cap_gb: Option<u64>,
    #[serde(default)]
    give_back_rare_threshold: Option<u32>,
    #[serde(default)]
    bind_addrs: Option<Vec<String>>,
    #[serde(default)]
    bind_interface: Option<String>,
    #[serde(default)]
    bt_listen_port: Option<u16>,
    #[serde(default)]
    bt_upnp_enabled: Option<bool>,
    #[serde(default)]
    default_trackers: Option<Vec<String>>,
    #[serde(default)]
    trackers: Option<Vec<crate::config::TrackerEntry>>,
    #[serde(default)]
    news_feed_overrides: Option<std::collections::BTreeMap<String, bool>>,
    #[serde(default)]
    custom_news_feeds: Option<Vec<crate::config::CustomNewsFeed>>,
    /// YOLO Mode (Agent Queue auto-approve). Local user only.
    #[serde(default)]
    agent_queue_auto_approve: Option<bool>,
}

/// Settings fields whose new value only takes effect after the daemon restarts.
const RESTART_FIELDS: &[(&str, &str)] = &[
    ("bind_addrs", "the daemon binds its listeners at startup"),
    ("bind_interface", "the torrent engine binds its network interface at startup"),
    ("state_dir", "the SQLite database is opened from state_dir at startup"),
    ("staging_dir", "the torrent engine stores downloads in staging_dir from startup"),
    ("omarchy_theme_dir", "the Omarchy theme watcher starts on this directory at startup"),
    ("bt_listen_port", "the BitTorrent engine binds its listen port at daemon startup"),
    ("bt_upnp_enabled", "UPnP port forwarding is configured when the BitTorrent engine starts"),
];

#[derive(Debug, Default)]
struct DirectSettings {
    default_theme_mode: Option<String>,
    theme_follow_omarchy: Option<bool>,
    omarchy_theme_dir: Option<PathBuf>,
    storage_layout: Option<String>,
    staging_dir: Option<PathBuf>,
    quarantine_dir: Option<PathBuf>,
    state_dir: Option<PathBuf>,
    archive_enabled: Option<bool>,
    weights_library_dir: Option<PathBuf>,
    separate_tools_dir: Option<bool>,
    tools_library_dir: Option<PathBuf>,
    separate_datasets_dir: Option<bool>,
    datasets_library_dir: Option<PathBuf>,
    nvme_seeding_quota_gb: Option<u64>,
    archive_free_floor_gb: Option<u64>,
    rig_vram_gb: Option<f32>,
    give_back_enabled: Option<bool>,
    give_back_max_ratio: Option<f64>,
    give_back_disk_cap_gb: Option<u64>,
    give_back_rare_threshold: Option<u32>,
    bind_addrs: Option<Vec<String>>,
    bind_interface: Option<Option<String>>,
    bt_listen_port: Option<u16>,
    bt_upnp_enabled: Option<bool>,
    default_trackers: Option<Vec<String>>,
    trackers: Option<Vec<crate::config::TrackerEntry>>,
    news_feed_overrides: Option<std::collections::BTreeMap<String, bool>>,
    custom_news_feeds: Option<Vec<crate::config::CustomNewsFeed>>,
}

fn expand_home(raw: &str) -> PathBuf {
    let t = raw.trim();
    if let Some(rest) = t.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(t)
}

/// Validates a directory setting: non-empty absolute path (or ~/...). Existence is not required
/// (Omog creates its own folders on demand) but an existing non-directory is rejected.
fn validate_dir_setting(field: &str, raw: &str) -> std::result::Result<PathBuf, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err(format!("{field} cannot be empty"));
    }
    if t.contains('\0') {
        return Err(format!("{field} contains an invalid character"));
    }
    let p = expand_home(t);
    if !p.is_absolute() {
        return Err(format!("{field} must be an absolute path (starting with / or ~/)"));
    }
    if p.is_file() {
        return Err(format!("{field} '{}' is a file, not a directory", p.display()));
    }
    Ok(p)
}

fn validate_bind_interface(raw: &str) -> std::result::Result<Option<String>, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if t.len() > 15 || !t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '@')) {
        return Err(format!("invalid bind_interface '{t}'; use a network interface name such as tailscale0 (letters, digits, - _ . : @)"));
    }
    Ok(Some(t.to_string()))
}

const TUI_THEME_MODES: &[&str] = &[
    "omarchy",
    "omarchy-tokyo-night",
    "tokyo-night",
    "omarchy-gruvbox",
    "gruvbox",
    "omarchy-catppuccin",
    "catppuccin",
    "dark",
    "light",
    "high-contrast",
    "hc",
];

fn validate_direct_settings(body: &SettingsBody) -> std::result::Result<DirectSettings, String> {
    let mut d = DirectSettings::default();
    if let Some(m) = &body.default_theme_mode {
        let m = m.trim().to_ascii_lowercase();
        if !TUI_THEME_MODES.contains(&m.as_str()) {
            return Err(format!("unknown default_theme_mode '{m}'; expected one of {}", TUI_THEME_MODES.join(", ")));
        }
        d.default_theme_mode = Some(m);
    }
    d.theme_follow_omarchy = body.theme_follow_omarchy;
    if let Some(v) = &body.omarchy_theme_dir {
        d.omarchy_theme_dir = Some(validate_dir_setting("omarchy_theme_dir", v)?);
    }
    if let Some(l) = &body.storage_layout {
        let l = l.trim().to_ascii_lowercase();
        if !matches!(l.as_str(), "two_tier" | "single_drive" | "custom") {
            return Err(format!("invalid storage_layout '{l}'; expected two_tier, single_drive, or custom"));
        }
        d.storage_layout = Some(l);
    }
    if let Some(v) = &body.staging_dir {
        d.staging_dir = Some(validate_dir_setting("staging_dir", v)?);
    }
    if let Some(v) = &body.quarantine_dir {
        d.quarantine_dir = Some(validate_dir_setting("quarantine_dir", v)?);
    }
    if let Some(v) = &body.state_dir {
        d.state_dir = Some(validate_dir_setting("state_dir", v)?);
    }
    d.archive_enabled = body.archive_enabled;
    if let Some(v) = &body.weights_library_dir {
        d.weights_library_dir = Some(validate_dir_setting("weights_library_dir", v)?);
    }
    d.separate_tools_dir = body.separate_tools_dir;
    if let Some(v) = &body.tools_library_dir {
        d.tools_library_dir = Some(validate_dir_setting("tools_library_dir", v)?);
    }
    d.separate_datasets_dir = body.separate_datasets_dir;
    if let Some(v) = &body.datasets_library_dir {
        d.datasets_library_dir = Some(validate_dir_setting("datasets_library_dir", v)?);
    }
    if let Some(v) = body.nvme_seeding_quota_gb {
        if v == 0 {
            return Err("nvme_seeding_quota_gb must be at least 1 GB".into());
        }
        d.nvme_seeding_quota_gb = Some(v);
    }
    d.archive_free_floor_gb = body.archive_free_floor_gb;
    if let Some(v) = body.rig_vram_gb {
        if !v.is_finite() || v <= 0.0 || v > 100_000.0 {
            return Err("rig_vram_gb must be a positive number of GB".into());
        }
        d.rig_vram_gb = Some(v);
    }
    d.give_back_enabled = body.give_back_enabled;
    if let Some(v) = body.give_back_max_ratio {
        if !v.is_finite() || v < 0.0 {
            return Err("give_back_max_ratio must be zero or a positive ratio".into());
        }
        d.give_back_max_ratio = Some(v);
    }
    if let Some(v) = body.give_back_disk_cap_gb {
        if v == 0 {
            return Err("give_back_disk_cap_gb must be at least 1 GB".into());
        }
        d.give_back_disk_cap_gb = Some(v);
    }
    if let Some(v) = body.give_back_rare_threshold {
        if v == 0 {
            return Err("give_back_rare_threshold must be at least 1 seed".into());
        }
        d.give_back_rare_threshold = Some(v);
    }
    if let Some(list) = &body.bind_addrs {
        let addrs: Vec<String> = list.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
        if addrs.is_empty() {
            return Err("bind_addrs must contain at least one loopback or Tailscale address:port".into());
        }
        for raw in &addrs {
            let addr: SocketAddr = raw.parse().map_err(|_| {
                format!("invalid bind address '{raw}'; expected IP:port such as 127.0.0.1:7879")
            })?;
            if addr.ip().is_unspecified() {
                return Err(format!("refusing to bind control plane to unspecified address '{raw}'; use 127.0.0.1 or a Tailscale IP"));
            }
            if addr.port() == 0 {
                return Err(format!("invalid bind address '{raw}'; port must be between 1 and 65535"));
            }
        }
        d.bind_addrs = Some(addrs);
    }
    if let Some(v) = &body.bind_interface {
        d.bind_interface = Some(validate_bind_interface(v)?);
    }
    if let Some(port) = body.bt_listen_port {
        if port < 1024 {
            return Err(format!("bt_listen_port {port} is out of range; expected 1024..=65535"));
        }
        d.bt_listen_port = Some(port);
    }
    d.bt_upnp_enabled = body.bt_upnp_enabled;
    if let Some(trackers) = &body.trackers {
        let norm = crate::config::normalize_tracker_entries(trackers).map_err(|e| e.to_string())?;
        d.trackers = Some(norm);
    } else if let Some(trackers) = &body.default_trackers {
        let norm = crate::config::normalize_trackers(trackers).map_err(|e| e.to_string())?;
        d.default_trackers = Some(norm);
    }
    if let Some(overrides) = &body.news_feed_overrides {
        d.news_feed_overrides = Some(overrides.clone());
    }
    if let Some(custom) = &body.custom_news_feeds {
        let norm = crate::config::normalize_custom_news_feeds(custom).map_err(|e| e.to_string())?;
        d.custom_news_feeds = Some(norm);
    }
    Ok(d)
}

fn apply_direct_settings(cfg: &mut OmogConfig, d: &DirectSettings) {
    if let Some(v) = &d.default_theme_mode { cfg.default_theme_mode = v.clone(); }
    if let Some(v) = d.theme_follow_omarchy { cfg.theme_follow_omarchy = v; }
    if let Some(v) = &d.omarchy_theme_dir { cfg.omarchy_theme_dir = v.clone(); }
    if let Some(v) = &d.storage_layout { cfg.storage_layout = v.clone(); }
    if let Some(v) = &d.staging_dir { cfg.staging_dir = v.clone(); }
    if let Some(v) = &d.quarantine_dir { cfg.quarantine_dir = v.clone(); }
    if let Some(v) = &d.state_dir { cfg.state_dir = v.clone(); }
    if let Some(v) = d.archive_enabled { cfg.archive_enabled = v; }
    if let Some(v) = &d.weights_library_dir { cfg.weights_library_dir = v.clone(); }
    if let Some(v) = d.separate_tools_dir { cfg.separate_tools_dir = v; }
    if let Some(v) = &d.tools_library_dir { cfg.tools_library_dir = v.clone(); }
    if let Some(v) = d.separate_datasets_dir { cfg.separate_datasets_dir = v; }
    if let Some(v) = &d.datasets_library_dir { cfg.datasets_library_dir = v.clone(); }
    if let Some(v) = d.nvme_seeding_quota_gb { cfg.nvme_seeding_quota_gb = v; }
    if let Some(v) = d.archive_free_floor_gb { cfg.archive_free_floor_gb = v; }
    if let Some(v) = d.rig_vram_gb { cfg.rig_vram_gb = v; }
    if let Some(v) = d.give_back_enabled { cfg.give_back_enabled = v; }
    if let Some(v) = d.give_back_max_ratio { cfg.give_back_max_ratio = v; }
    if let Some(v) = d.give_back_disk_cap_gb { cfg.give_back_disk_cap_gb = v; }
    if let Some(v) = d.give_back_rare_threshold { cfg.give_back_rare_threshold = v; }
    if let Some(v) = &d.bind_addrs { cfg.bind_addrs = v.clone(); }
    if let Some(v) = &d.bind_interface { cfg.bind_interface = v.clone(); }
    if let Some(v) = d.bt_listen_port { cfg.bt_listen_port = v; }
    if let Some(v) = d.bt_upnp_enabled { cfg.bt_upnp_enabled = v; }
    if let Some(v) = &d.trackers {
        cfg.trackers = v.clone();
        cfg.default_trackers = cfg.active_trackers();
    } else if let Some(v) = &d.default_trackers {
        cfg.default_trackers = v.clone();
        cfg.trackers.clear();
    }
    if let Some(v) = &d.news_feed_overrides {
        cfg.news_feed_overrides = v.clone();
    }
    if let Some(v) = &d.custom_news_feeds {
        cfg.custom_news_feeds = v.clone();
    }
}

/// True when a POST /v1/settings body touches any Settings 03 Storage & Paths field.
fn touches_storage_settings(body: &SettingsBody) -> bool {
    body.storage_layout.is_some()
        || body.staging_dir.is_some()
        || body.quarantine_dir.is_some()
        || body.state_dir.is_some()
        || body.archive_enabled.is_some()
        || body.weights_library_dir.is_some()
        || body.separate_tools_dir.is_some()
        || body.tools_library_dir.is_some()
        || body.separate_datasets_dir.is_some()
        || body.datasets_library_dir.is_some()
}

/// Storage folders that must exist for `cfg` as configured:
/// staging, quarantine and state are always active; when the archive tier is enabled the
/// Models / weights library is active, plus the separate Tools folder when that toggle is on
/// and the separate Datasets folder when that toggle is on. Disabled optional folders are
/// never included. Returns (label, path) pairs.
fn active_storage_dirs(cfg: &OmogConfig) -> Vec<(&'static str, PathBuf)> {
    let mut dirs = vec![
        ("Staging folder", cfg.staging_dir.clone()),
        ("Quarantine folder", cfg.quarantine_dir.clone()),
        ("State folder", cfg.state_dir.clone()),
    ];
    if cfg.archive_enabled {
        dirs.push(("Models / weights library", cfg.weights_library_dir.clone()));
        if cfg.separate_tools_dir {
            dirs.push(("AI Tools folder", cfg.tools_library_dir.clone()));
        }
        if cfg.separate_datasets_dir {
            dirs.push(("Datasets folder", cfg.datasets_library_dir.clone()));
        }
    }
    dirs.retain(|(_, p)| !p.as_os_str().is_empty());
    dirs
}

/// Creates any missing active storage folders (mkdir -p). Returns the folders that were newly
/// created, or a clear error naming the folder, its path and the OS reason on the first failure.
fn create_storage_dirs(cfg: &OmogConfig) -> std::result::Result<Vec<String>, String> {
    let mut created = Vec::new();
    for (label, dir) in active_storage_dirs(cfg) {
        if dir.is_dir() {
            continue;
        }
        if dir.exists() {
            return Err(format!(
                "could not create {label} '{}': a file already exists at that path",
                dir.display()
            ));
        }
        match std::fs::create_dir_all(&dir) {
            Ok(()) => created.push(dir.display().to_string()),
            Err(e) => {
                return Err(format!("could not create {label} '{}': {e}", dir.display()));
            }
        }
    }
    Ok(created)
}

async fn post_settings_handler(State(st): State<AppState>, Json(body): Json<SettingsBody>) -> Response {
    if let Some(v) = body.vetting_enabled
        && let Err(e) = validate_vetting_override(v, body.confirm_disable_vetting.as_deref())
    {
        return json_error(StatusCode::BAD_REQUEST, e);
    }
    let vitals = match &body.dashboard_vitals {
        Some(list) => match crate::config::normalize_dashboard_vitals(list) {
            Ok(v) => Some(v),
            Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
        },
        None => None,
    };
    let footer_widgets = match &body.footer_widgets {
        Some(list) => match crate::config::normalize_footer_widgets(list) {
            Ok(v) => Some(v),
            Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
        },
        None => None,
    };
    let theme = match &body.web_theme {
        Some(t) => {
            let t = t.trim().to_ascii_lowercase();
            let dirs = st.theme_dirs.read().expect("theme dirs lock").clone();
            if !crate::theme::is_known_theme(&t, &dirs) {
                return json_error(StatusCode::BAD_REQUEST, format!("unknown web_theme '{t}'; see GET /v1/themes"));
            }
            Some(if t == "omarchy" || t == "follow" { "auto".to_string() } else { t })
        }
        None => None,
    };
    let before = st.cfg.read().expect("cfg lock").clone();
    let direct = match validate_direct_settings(&body) {
        Ok(d) => d,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
    };
    let omarchy_dir_changed = direct
        .omarchy_theme_dir
        .as_ref()
        .is_some_and(|p| *p != before.omarchy_theme_dir);
    let give_back_changed = body.give_back_enabled.is_some()
        || body.give_back_max_ratio.is_some()
        || body.give_back_disk_cap_gb.is_some()
        || body.give_back_rare_threshold.is_some();
    // Settings 03 save: create missing active storage folders before anything is applied, so a
    // folder that cannot be created rejects the whole save and never leaves a broken config.
    let storage_touched = touches_storage_settings(&body);
    let mut created_dirs: Vec<String> = Vec::new();
    if storage_touched {
        let mut candidate = before.clone();
        if let Some(t) = &theme {
            candidate.web_theme = t.clone();
        }
        apply_direct_settings(&mut candidate, &direct);
        match create_storage_dirs(&candidate) {
            Ok(c) => created_dirs = c,
            Err(e) => {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    format!("{e}. Settings were not saved."),
                );
            }
        }
    }
    let mut theme_updated = false;
    let mut policy_changed = false;
    let previous;
    {
        let mut cfg = st.cfg.write().expect("cfg lock");
        previous = cfg.clone();
        if let Some(t) = theme {
            theme_updated = cfg.web_theme != t;
            cfg.web_theme = t;
        }
        if let Some(p) = body.news_policy_enabled {
            policy_changed = cfg.news_policy_enabled != p;
            cfg.news_policy_enabled = p;
        }
        if let Some(s) = body.show_news_ticker {
            cfg.show_news_ticker = s;
        }
        if let Some(v) = body.check_updates {
            cfg.check_updates = v;
        }
        if let Some(v) = body.agent_queue_auto_approve {
            cfg.agent_queue_auto_approve = v;
        }
        if let Some(v) = vitals {
            cfg.dashboard_vitals = v;
        }
        if let Some(v) = footer_widgets {
            cfg.footer_widgets = v;
        }
        if let Some(v) = body.vetting_enabled {
            cfg.vetting_enabled = v;
        }
        apply_direct_settings(&mut cfg, &direct);
        theme_updated = theme_updated || omarchy_dir_changed;
    }
    if omarchy_dir_changed {
        let cfg = st.cfg.read().expect("cfg lock").clone();
        *st.theme_dirs.write().expect("theme dirs lock") = crate::theme::ThemeDirs::for_config(&cfg);
    }
    if give_back_changed {
        let cfg = st.cfg.read().expect("cfg lock").clone();
        let rule = SeedRule {
            id: "give-back-endangered".into(),
            name: "Give-Back Endangered Swarms (<5 seeds)".into(),
            rare_seed_threshold: cfg.give_back_rare_threshold,
            max_ratio: cfg.give_back_max_ratio,
            nvme_quota_gb: cfg.give_back_disk_cap_gb,
            enabled: cfg.give_back_enabled,
        };
        let _ = st.db.upsert_seed_rule(&rule);
    }
    let persist_error = persist_config(&st);
    if theme_updated {
        let _ = st.events_tx.send(theme_changed_payload(&st, "settings"));
        let _ = st.events_tx.send("theme:changed".into());
    }
    let feeds_changed = body.news_feed_overrides.is_some() || body.custom_news_feeds.is_some();
    if (policy_changed || feeds_changed)
        && let Ok(mut guard) = st.news_last_refresh.lock()
    {
        *guard = None;
    }
    let _ = st.events_tx.send(
        json!({ "event": "settings.changed", "policy_changed": policy_changed }).to_string(),
    );
    if persist_error.is_none() && body.agent_queue_auto_approve == Some(false) {
        // YOLO Mode turned OFF: drop pickup flags so turning it back on never approves old requests.
        let _ = st.db.clear_yolo_requested();
    }
    if let Some(e) = &persist_error {
        // Roll back in-memory state so a failed save never leaves memory and disk disagreeing.
        *st.cfg.write().expect("cfg lock") = previous;
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, format!("could not save config.toml: {e}"));
    }
    if body.check_updates.is_some() {
        st.updater.changed.notify_one();
    }
    let cfg = st.cfg.read().expect("cfg lock").clone();
    let mut restart_required: Vec<serde_json::Value> = Vec::new();
    for (field, why) in RESTART_FIELDS {
        let changed = match *field {
            "bind_addrs" => cfg.bind_addrs != before.bind_addrs,
            "bind_interface" => cfg.bind_interface != before.bind_interface,
            "state_dir" => cfg.state_dir != before.state_dir,
            "staging_dir" => cfg.staging_dir != before.staging_dir,
            "omarchy_theme_dir" => cfg.omarchy_theme_dir != before.omarchy_theme_dir,
            "bt_listen_port" => cfg.bt_listen_port != before.bt_listen_port,
            "bt_upnp_enabled" => cfg.bt_upnp_enabled != before.bt_upnp_enabled,
            _ => false,
        };
        if changed {
            restart_required.push(json!({ "field": field, "reason": why }));
        }
    }
    let mut out = settings_json(&cfg);
    out["restart_required"] = json!(restart_required);
    out["saved"] = json!(persist_error.is_none() && st.config_path.is_some());
    if storage_touched {
        out["created_dirs"] = json!(created_dirs);
    }
    if let Some(e) = persist_error {
        out["persist_error"] = json!(e);
    }
    Json(out).into_response()
}

#[derive(Debug, Deserialize)]
struct NewsQueryParams {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    kinds: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    breaking_only: Option<bool>,
    /// Optional single feed source (feed display name). Blank = all sources.
    #[serde(default)]
    source: Option<String>,
}

async fn news_handler(State(st): State<AppState>, Query(q): Query<NewsQueryParams>) -> Response {
    let policy_enabled = st.cfg.read().expect("cfg lock").news_policy_enabled;
    let kinds = match crate::news::resolve_kinds(q.kinds.as_deref(), policy_enabled) {
        Ok(k) => k,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
    };
    let query = crate::db::NewsQuery {
        q: q.q.clone(),
        kinds: kinds.clone(),
        limit: q.limit.unwrap_or(100),
        breaking_only: q.breaking_only.unwrap_or(false),
        source: q
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    };
    match st.db.list_news(&query) {
        Ok(items) => Json(json!({
            "items": items,
            "kinds": kinds,
            "policy_enabled": policy_enabled,
        }))
        .into_response(),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// Dashboard ticker: newest story from each source, newest first, up to this many.
const TICKER_LIMIT: usize = 8;

async fn news_ticker_handler(State(st): State<AppState>) -> Response {
    let (policy_enabled, show) = {
        let cfg = st.cfg.read().expect("cfg lock");
        (cfg.news_policy_enabled, cfg.show_news_ticker)
    };
    if !show {
        return Json(json!({ "enabled": false, "items": [], "policy_enabled": policy_enabled })).into_response();
    }
    let kinds = crate::news::resolve_kinds(Some("all"), policy_enabled).unwrap_or_default();
    match st.db.news_ticker_newest_per_source(&kinds, TICKER_LIMIT) {
        Ok(items) => Json(json!({ "enabled": true, "items": items, "policy_enabled": policy_enabled })).into_response(),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// Hourly background news refresh (DBS-72).
pub const NEWS_AUTO_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60 * 60);
/// Polite delay before the first background refresh when no stories are stored yet.
pub const NEWS_AUTO_REFRESH_EMPTY_DELAY: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Debug)]
enum NewsRefreshOutcome {
    Done { report: crate::news::RefreshReport, items_added: usize },
    Cooldown { remaining_secs: u64, policy_feeds_skipped: usize, policy_enabled: bool },
    Busy { policy_enabled: bool },
}

/// Records a completed refresh: starts the soft cooldown, advances
/// news_refresh_seq, stamps news_last_refreshed_at, and tells open Web UI tabs
/// over SSE (news:refreshed).
fn note_news_refresh_completed(st: &AppState) {
    if let Ok(mut guard) = st.news_last_refresh.lock() {
        *guard = Some(std::time::Instant::now());
    }
    st.news_refresh_seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    if let Ok(mut guard) = st.news_last_refreshed_at.lock() {
        *guard = Some(chrono::Utc::now().to_rfc3339());
    }
    let _ = st.events_tx.send("news:refreshed".into());
}

/// Polls the configured feeds once, reading live config (Policy opt-in, custom and
/// disabled feeds) at call time. respect_cooldown applies the manual soft cooldown.
async fn run_news_refresh(st: &AppState, respect_cooldown: bool) -> Result<NewsRefreshOutcome> {
    let cfg = st.cfg.read().expect("cfg lock").clone();
    let policy_enabled = cfg.news_policy_enabled;
    if respect_cooldown
        && st.news_cooldown_secs > 0
        && let Ok(guard) = st.news_last_refresh.lock()
        && let Some(last) = *guard
    {
        let elapsed = last.elapsed().as_secs();
        if elapsed < st.news_cooldown_secs {
            let skipped = crate::news::resolve_feeds_for_config(&cfg).iter().filter(|r| !r.active).count();
            return Ok(NewsRefreshOutcome::Cooldown {
                remaining_secs: st.news_cooldown_secs - elapsed,
                policy_feeds_skipped: skipped,
                policy_enabled,
            });
        }
    }
    let Ok(_guard) = st.news_refresh_lock.try_lock() else {
        return Ok(NewsRefreshOutcome::Busy { policy_enabled });
    };
    let poller = crate::news::NewsPoller::for_config(&cfg, st.news_fetcher.clone());
    let report = poller.refresh(&st.db, policy_enabled).await?;
    let items_added: usize = report.feeds.iter().map(|f| f.items).sum();
    note_news_refresh_completed(st);
    Ok(NewsRefreshOutcome::Done { report, items_added })
}

async fn news_refresh_handler(State(st): State<AppState>) -> Response {
    match run_news_refresh(&st, true).await {
        Ok(NewsRefreshOutcome::Done { report, items_added }) => {
            let mut v = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
            v["cached"] = json!(false);
            v["cooldown_remaining_secs"] = json!(0);
            v["items_added"] = json!(items_added);
            Json(v).into_response()
        }
        Ok(NewsRefreshOutcome::Cooldown { remaining_secs, policy_feeds_skipped, policy_enabled }) => Json(json!({
            "policy_enabled": policy_enabled,
            "feeds": [],
            "policy_feeds_skipped": policy_feeds_skipped,
            "cached": true,
            "cooldown_remaining_secs": remaining_secs,
            "items_added": 0,
            "status": "cached · cooldown",
        }))
        .into_response(),
        Ok(NewsRefreshOutcome::Busy { policy_enabled }) => Json(json!({
            "policy_enabled": policy_enabled,
            "feeds": [],
            "policy_feeds_skipped": 0,
            "cached": true,
            "in_progress": true,
            "cooldown_remaining_secs": 0,
            "items_added": 0,
            "status": "refresh already in progress",
        }))
        .into_response(),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// One background refresh tick. Never panics; network/feed errors are logged.
/// Returns true when a refresh completed.
pub async fn news_auto_refresh_once(st: &AppState) -> bool {
    match run_news_refresh(st, false).await {
        Ok(NewsRefreshOutcome::Done { report, items_added }) => {
            let errors = report.feeds.iter().filter(|f| f.status == "error").count();
            tracing::info!(
                "Background news refresh complete: {} feeds polled, {} feed errors, {} stories stored",
                report.feeds.len(),
                errors,
                items_added
            );
            true
        }
        Ok(NewsRefreshOutcome::Busy { .. }) => {
            tracing::info!("Background news refresh skipped: a refresh is already in progress");
            false
        }
        Ok(NewsRefreshOutcome::Cooldown { .. }) => false,
        Err(e) => {
            tracing::warn!("Background news refresh failed: {e}");
            false
        }
    }
}

/// Waits for delay, returning false if the daemon starts shutting down first.
async fn news_sleep_or_shutdown(stop: &mut tokio::sync::watch::Receiver<bool>, delay: std::time::Duration) -> bool {
    if *stop.borrow() {
        return false;
    }
    tokio::select! {
        _ = tokio::time::sleep(delay) => true,
        _ = stop.changed() => false,
    }
}

/// Hourly background news refresh loop. The first tick waits a full hour, unless no
/// stories are stored yet (fresh install), in which case it runs after a short delay.
/// Live config is read on every tick, and the loop exits promptly on shutdown.
pub async fn news_auto_refresh_loop(st: AppState, mut stop: tokio::sync::watch::Receiver<bool>) {
    let empty = st.db.news_item_count().map(|n| n == 0).unwrap_or(false);
    let mut delay = if empty { NEWS_AUTO_REFRESH_EMPTY_DELAY } else { NEWS_AUTO_REFRESH_INTERVAL };
    loop {
        if !news_sleep_or_shutdown(&mut stop, delay).await {
            break;
        }
        news_auto_refresh_once(&st).await;
        delay = NEWS_AUTO_REFRESH_INTERVAL;
    }
    tracing::info!("Background news refresh loop stopped");
}

/// POST /v1/news/{id}/read with no body (or {"read": true}) marks read; {"read": false} marks unread.
async fn news_read_handler(State(st): State<AppState>, AxumPath(id): AxumPath<String>, body: axum::body::Bytes) -> Response {
    let policy_enabled = st.cfg.read().expect("cfg lock").news_policy_enabled;
    if let Ok(item) = st.db.get_news_item(&id)
        && item.kind == "policy"
        && !policy_enabled
    {
        return json_error(StatusCode::NOT_FOUND, format!("news item '{id}'"));
    }
    let mut want_read = true;
    if !body.is_empty() {
        match serde_json::from_slice::<serde_json::Value>(&body) {
            Ok(v) => {
                if let Some(b) = v.get("read") {
                    match b.as_bool() {
                        Some(b) => want_read = b,
                        None => return json_error(StatusCode::BAD_REQUEST, "'read' must be a boolean".to_string()),
                    }
                }
            }
            Err(e) => return json_error(StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")),
        }
    }
    let result = if want_read { st.db.mark_news_read(&id) } else { st.db.mark_news_unread(&id) };
    match result {
        Ok(item) => Json(json!({ "item": item })).into_response(),
        Err(OmogError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// POST /v1/news/read-all: persist every unread story as read. Returns the count marked.
async fn news_read_all_handler(State(st): State<AppState>) -> Response {
    let policy_enabled = st.cfg.read().expect("cfg lock").news_policy_enabled;
    match st.db.mark_all_news_read(policy_enabled) {
        Ok(marked) => Json(json!({ "marked": marked, "read_at": chrono::Utc::now().to_rfc3339() })).into_response(),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn news_feeds_handler(State(st): State<AppState>) -> Response {
    let cfg = st.cfg.read().expect("cfg lock").clone();
    let policy_enabled = cfg.news_policy_enabled;
    let resolved = crate::news::resolve_feeds_for_config(&cfg);
    let statuses = st.db.list_news_feed_statuses().unwrap_or_default();
    let mut feeds_json: Vec<serde_json::Value> = Vec::with_capacity(resolved.len());
    let mut polled_ids: Vec<String> = Vec::new();
    for r in &resolved {
        if r.active {
            polled_ids.push(r.config.id.clone());
        }
        let st_row = statuses.get(&r.config.id);
        let status = if !r.active {
            "disabled"
        } else if let Some(row) = st_row {
            if row.last_status == "error" { "error" } else { "ok" }
        } else {
            "pending"
        };
        let format_str = match r.config.format {
            crate::news::FeedFormat::Rss => "rss",
            crate::news::FeedFormat::Atom => "atom",
            crate::news::FeedFormat::Json => "json",
            crate::news::FeedFormat::Auto => "auto",
        };
        feeds_json.push(json!({
            "id": r.config.id,
            "name": r.config.name,
            "url": r.config.url,
            "kind": r.config.kind.as_str(),
            "format": format_str,
            "enabled": r.user_enabled,
            "active": r.active,
            "builtin": r.builtin,
            "poll_interval_minutes": r.config.poll_interval_minutes,
            "status": status,
            "last_updated_ts": st_row.map(|row| row.fetched_ts.clone()),
            "last_error": st_row.and_then(|row| row.last_error.clone()),
            "last_items": st_row.map(|row| row.last_items).unwrap_or(0),
        }));
    }
    Json(json!({
        "feeds": feeds_json,
        "policy_enabled": policy_enabled,
        "polled_feed_ids": polled_ids,
        "news_feed_overrides": cfg.news_feed_overrides,
        "custom_news_feeds": cfg.custom_news_feeds,
    }))
    .into_response()
}

fn record_library_seed_transfer(
    st: &AppState,
    library_id: &str,
    outcome: &crate::vetting::SeedOutcome,
) {
    if outcome.status != "seeding" {
        return;
    }
    let size_bytes = st
        .db
        .get_library_entry(library_id)
        .map(|e| e.size_bytes)
        .unwrap_or(0);
    let tr = crate::db::TransferRecord {
        id: format!("seed:{library_id}"),
        variant_id: library_id.to_string(),
        stage: "seeding".into(),
        target_tier: "archive".into(),
        progress_bytes: size_bytes,
        total_bytes: size_bytes,
        uploaded_bytes_total: 0,
        ratio: 0.0,
        seed_rule_id: None,
        vetting_status: outcome.vetting_status.clone(),
        updated_ts: chrono::Utc::now().to_rfc3339(),
        engine_id: outcome.engine_id.clone(),
        // Never point staging_path at an archive entry so cancelling a seed cannot touch archive files.
        staging_path: None,
        download_speed_bps: 0,
        upload_speed_bps: 0,
        peers: 0,
        error_msg: None,
        quarantine_report: None,
    };
    let _ = st.db.upsert_transfer(&tr);
}

fn clear_library_seed_transfer(st: &AppState, library_id: &str) {
    let _ = st.db.delete_transfer(&format!("seed:{library_id}"));
}

async fn library_seed_handler(State(st): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
    let cfg = st.cfg.read().expect("cfg lock").clone();
    match crate::vetting::seed_library_item(&cfg, &st.db, st.engine.as_ref(), &id).await {
        Ok(outcome) => {
            record_library_seed_transfer(&st, &id, &outcome);
            let blocked = outcome.status == "quarantined";
            let _ = st.events_tx.send(format!("library:seed:{id}:{}", outcome.status));
            if blocked {
                (StatusCode::CONFLICT, Json(outcome)).into_response()
            } else {
                Json(outcome).into_response()
            }
        }
        Err(OmogError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn library_stop_seeding_handler(State(st): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
    match crate::vetting::stop_seeding_library_item(&st.db, st.engine.as_ref(), &id).await {
        Ok(outcome) => {
            clear_library_seed_transfer(&st, &id);
            let _ = st.events_tx.send(format!("library:stop-seeding:{id}"));
            Json(outcome).into_response()
        }
        Err(OmogError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Debug, Deserialize)]
struct LibraryIdBody {
    id: String,
}

async fn library_seed_body_handler(
    State(st): State<AppState>,
    Json(body): Json<LibraryIdBody>,
) -> Response {
    let cfg = st.cfg.read().expect("cfg lock").clone();
    match crate::vetting::seed_library_item(&cfg, &st.db, st.engine.as_ref(), &body.id).await {
        Ok(outcome) => {
            record_library_seed_transfer(&st, &body.id, &outcome);
            let blocked = outcome.status == "quarantined";
            let _ = st.events_tx.send(format!("library:seed:{}:{}", body.id, outcome.status));
            if blocked {
                (StatusCode::CONFLICT, Json(outcome)).into_response()
            } else {
                Json(outcome).into_response()
            }
        }
        Err(OmogError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn library_stop_seeding_body_handler(
    State(st): State<AppState>,
    Json(body): Json<LibraryIdBody>,
) -> Response {
    match crate::vetting::stop_seeding_library_item(&st.db, st.engine.as_ref(), &body.id).await {
        Ok(outcome) => {
            clear_library_seed_transfer(&st, &body.id);
            let _ = st.events_tx.send(format!("library:stop-seeding:{}", body.id));
            Json(outcome).into_response()
        }
        Err(OmogError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn library_rescan_handler(State(st): State<AppState>) -> Response {
    let Ok(_guard) = st.library_rescan_lock.clone().try_lock_owned() else {
        return Json(json!({
            "deduped": true,
            "in_flight": true,
            "discovered": 0,
            "existing": 0,
            "total": 0,
            "scanned": 0,
            "present": 0,
            "missing": 0,
            "total_bytes": 0,
            "status": "rescan already in flight",
        }))
        .into_response();
    };
    let cfg = st.cfg.read().expect("cfg lock").clone();
    let db = st.db.clone();
    let scan = tokio::task::spawn_blocking(move || crate::library_scan::scan_library_dirs(&cfg, &db)).await;
    match scan {
        Ok(Ok(rep)) => {
            let _ = st.events_tx.send("library:rescanned".into());
            Json(json!({
                "deduped": false,
                "in_flight": false,
                "discovered": rep.discovered,
                "existing": rep.existing,
                "total": rep.total,
                "scanned": rep.scanned,
                "present": rep.present,
                "missing": rep.missing,
                "total_bytes": rep.total_bytes,
                "status": "ok",
            }))
            .into_response()
        }
        Ok(Err(e)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Debug, Deserialize)]
struct EnqueueQueueBody {
    #[serde(default)]
    variant_id: Option<String>,
    #[serde(default)]
    item_id: Option<String>,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

async fn enqueue_queue_handler(
    State(st): State<AppState>,
    Json(body): Json<EnqueueQueueBody>,
) -> Response {
    let variant_id = if let Some(v) = body.variant_id.filter(|s| !s.trim().is_empty()) {
        v
    } else if let Some(item_id) = body.item_id.filter(|s| !s.trim().is_empty()) {
        match st.db.inspect_item(&item_id) {
            Ok(view) => match view.variants.first() {
                Some(v) => v.id.clone(),
                None => return json_error(StatusCode::BAD_REQUEST, format!("no variants available for '{item_id}'")),
            },
            Err(OmogError::NotFound(m)) => return json_error(StatusCode::NOT_FOUND, m),
            Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
        }
    } else {
        return json_error(StatusCode::BAD_REQUEST, "variant_id or item_id is required");
    };
    let rig_vram = st.cfg.read().expect("cfg lock").rig_vram_gb;
    let agent = body.agent_id.unwrap_or_else(|| "web-ui".into());
    let reason = body.reason.unwrap_or_else(|| "Requested from Web UI".into());
    let yolo_on = st.cfg.read().expect("cfg lock").agent_queue_auto_approve;
    match st.db.stage_queue_request(&agent, &variant_id, &reason, rig_vram, false) {
        Ok(item) => {
            let _ = st.events_tx.send(format!("queue:staged:{}", item.req_id));
            if yolo_on {
                return match yolo_auto_approve(&st, &item.req_id).await {
                    Ok((done, tr)) => Json(yolo_response(&done, tr.as_ref(), true)).into_response(),
                    Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
                };
            }
            Json(yolo_response(&item, None, false)).into_response()
        }
        Err(OmogError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}


#[derive(Debug, Default, Deserialize)]
struct ToolsRefreshQuery {
    #[serde(default)]
    force: Option<bool>,
}

/// Programmatic GitHub AI tools discovery. Honors the soft cooldown unless force=true.
/// Network / rate-limit failures fall back to cached + starter tools (never an error).
async fn tools_refresh_handler(State(st): State<AppState>, Query(q): Query<ToolsRefreshQuery>) -> Response {
    let Ok(_guard) = st.tools_refresh_lock.try_lock() else {
        let tools = st.db.list_catalog_filtered(Some("tool"), None, Some("all")).map(|v| v.len()).unwrap_or(0);
        return Json(json!({ "in_flight": true, "tools_in_catalog": tools, "message": "Tools discovery already running · showing cached tools" })).into_response();
    };
    let report = crate::adapters::github_tools::discover_github_tools(&st.db, st.tools_client.as_ref(), q.force.unwrap_or(false)).await;
    if report.inserted_or_updated > 0 {
        let _ = st.events_tx.send("catalog:synced".into());
    }
    let message = if report.cooldown {
        report.notes.first().cloned().unwrap_or_default()
    } else if report.discovered == 0 && (report.rate_limited || report.failed > 0) {
        format!("GitHub unavailable or rate-limited · showing {} cached/starter tools", report.tools_in_catalog)
    } else {
        format!(
            "GitHub tools discovery · {} repos found · {} updated · {} tools in catalog{}{}",
            report.discovered,
            report.inserted_or_updated,
            report.tools_in_catalog,
            if report.not_modified > 0 { format!(" · {} unchanged (ETag)", report.not_modified) } else { String::new() },
            if report.rate_limited { " · GitHub rate limit reached, rest from cache".to_string() } else { String::new() }
        )
    };
    let mut v = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
    v["message"] = json!(message);
    v["in_flight"] = json!(false);
    Json(v).into_response()
}

/// News Article modal Pull: queue a matched catalog item, or hand off to Search.
/// GET /v1/news/{id}/pull: read-only preview of what Pull would do (never queues).
async fn news_pull_preview_handler(State(st): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
    let rig = st.cfg.read().expect("cfg lock").rig_vram_gb;
    match crate::news_pull::preview_pull_from_news(&st.db, &id, rig) {
        Ok(res) => Json(res).into_response(),
        Err(OmogError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn news_pull_handler(State(st): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
    let rig = st.cfg.read().expect("cfg lock").rig_vram_gb;
    match crate::news_pull::pull_from_news(&st.db, &id, rig) {
        Ok(mut res) => {
            if res.action == "queued" {
                let _ = st.events_tx.send("queue:staged:news".into());
                let yolo_on = st.cfg.read().expect("cfg lock").agent_queue_auto_approve;
                if yolo_on
                    && let Some(q) = res.queue.clone()
                    && let Ok((done, _)) = yolo_auto_approve(&st, &q.req_id).await
                {
                    if done.auto_approved {
                        res.message = format!("{} - auto-approved by YOLO Mode, download started", q.req_id);
                    }
                    res.queue = Some(done);
                }
            }
            Json(res).into_response()
        }
        Err(OmogError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}


// ---------------------------------------------------------------------------
// Folder picker: GET /v1/fs/dirs (read-only directory listing for Settings 03 Browse)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct FsDirsQuery {
    #[serde(default)]
    path: Option<String>,
    /// "1" / "true" / "yes" includes dot-directories.
    #[serde(default)]
    hidden: Option<String>,
}

fn fs_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
}

fn fs_truthy(v: Option<&str>) -> bool {
    matches!(v.map(|s| s.trim().to_ascii_lowercase()).as_deref(), Some("1" | "true" | "yes" | "on"))
}

/// Expand a leading "~" / "~/" to $HOME. Non-absolute paths are resolved under $HOME (or "/").
fn fs_resolve_requested(raw: Option<&str>, home: Option<&std::path::Path>) -> PathBuf {
    let base = home.map(|h| h.to_path_buf()).unwrap_or_else(|| PathBuf::from("/"));
    let raw = raw.map(str::trim).unwrap_or("");
    if raw.is_empty() {
        return base;
    }
    if raw == "~" {
        return base;
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return base.join(rest);
    }
    let p = PathBuf::from(raw);
    if p.is_absolute() { p } else { base.join(p) }
}

/// Walk up until an existing directory is found (always terminates at "/").
fn fs_nearest_existing_dir(p: &std::path::Path) -> (PathBuf, bool) {
    let mut cur = p.to_path_buf();
    let mut fell_back = false;
    loop {
        if cur.is_dir() {
            return (cur, fell_back);
        }
        fell_back = true;
        match cur.parent() {
            Some(parent) if parent != cur => cur = parent.to_path_buf(),
            _ => return (PathBuf::from("/"), true),
        }
    }
}

fn fs_list_dirs(requested: PathBuf, show_hidden: bool, home: Option<PathBuf>) -> serde_json::Value {
    let requested_display = requested.display().to_string();
    let (dir, fell_back) = fs_nearest_existing_dir(&requested);
    let current = std::fs::canonicalize(&dir).unwrap_or(dir);
    let parent_path = current.parent().map(|p| p.display().to_string());

    let mut quick_roots = vec![json!({ "label": "/", "path": "/" })];
    if let Some(h) = home.as_ref() {
        let hp = std::fs::canonicalize(h).unwrap_or_else(|_| h.clone());
        quick_roots.push(json!({ "label": "~", "path": hp.display().to_string() }));
    }
    if std::path::Path::new("/mnt").is_dir() {
        quick_roots.push(json!({ "label": "/mnt", "path": "/mnt" }));
    }

    let mut entries: Vec<serde_json::Value> = Vec::new();
    let mut warning: Option<String> = None;
    match std::fs::read_dir(&current) {
        Ok(rd) => {
            let mut found: Vec<(String, PathBuf, bool, bool)> = Vec::new();
            for item in rd {
                let Ok(item) = item else { continue };
                let name = item.file_name().to_string_lossy().to_string();
                let is_hidden = name.starts_with('.');
                if is_hidden && !show_hidden {
                    continue;
                }
                let path = item.path();
                // Follow symlinks so linked folders (e.g. ~/Torrents -> /mnt/Vault/Torrents) are browsable.
                let is_dir = std::fs::metadata(&path).map(|m| m.is_dir()).unwrap_or_else(|_| {
                    item.file_type().map(|t| t.is_dir()).unwrap_or(false)
                });
                if !is_dir {
                    continue;
                }
                let readable = match std::fs::read_dir(&path) {
                    Ok(_) => true,
                    Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => false,
                    Err(_) => false,
                };
                found.push((name, path, readable, is_hidden));
            }
            found.sort_by(|a, b| {
                a.0.to_lowercase()
                    .cmp(&b.0.to_lowercase())
                    .then_with(|| a.0.cmp(&b.0))
            });
            for (name, path, readable, is_hidden) in found {
                entries.push(json!({
                    "name": name,
                    "path": path.display().to_string(),
                    "readable": readable,
                    "hidden": is_hidden,
                }));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            warning = Some(format!("Permission denied: cannot list {}", current.display()));
        }
        Err(e) => {
            warning = Some(format!("Cannot list {}: {}", current.display(), e));
        }
    }

    json!({
        "current_path": current.display().to_string(),
        "parent_path": parent_path,
        "requested_path": requested_display,
        "fell_back": fell_back,
        "show_hidden": show_hidden,
        "quick_roots": quick_roots,
        "entries": entries,
        "warning": warning,
    })
}

async fn fs_dirs_handler(Query(q): Query<FsDirsQuery>) -> Response {
    let home = fs_home();
    let requested = fs_resolve_requested(q.path.as_deref(), home.as_deref());
    let show_hidden = fs_truthy(q.hidden.as_deref());
    match tokio::task::spawn_blocking(move || fs_list_dirs(requested, show_hidden, home)).await {
        Ok(v) => {
            let mut headers = HeaderMap::new();
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            (headers, Json(v)).into_response()
        }
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, format!("folder listing failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::seed_offline_catalog;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn test_app() -> Router {
        let db = Database::open_in_memory().unwrap();
        seed_offline_catalog(&db).unwrap();
        let (tx, _) = broadcast::channel(16);
        build_router(AppState::new(OmogConfig::default(), db, tx))
    }

    #[tokio::test]
    async fn rejects_disable_vetting_without_exact_confirmation_phrase() {
        let app = test_app();
        let bad_req = Request::builder()
            .method("POST")
            .uri("/v1/settings/vetting")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"vetting_enabled":false}"#))
            .unwrap();
        let resp = app.clone().oneshot(bad_req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        let ok_req = Request::builder()
            .method("POST")
            .uri("/v1/settings/vetting")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"vetting_enabled":false,"confirm_disable_vetting":"DISABLE VETTING"}"#,
            ))
            .unwrap();
        let resp2 = app.oneshot(ok_req).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn setup_endpoint_rejects_disable_vetting_without_phrase() {
        let app = test_app();
        let bad = Request::builder()
            .method("POST")
            .uri("/v1/setup")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"storage_layout":"single_drive","vetting_enabled":false,"give_back_enabled":false}"#,
            ))
            .unwrap();
        let resp = app.oneshot(bad).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn serves_v3a_wordmark_and_live_theme_css() {
        let app = test_app();
        let r1 = app
            .clone()
            .oneshot(Request::builder().uri("/assets/wordmark.svg").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);

        let r2 = app
            .oneshot(Request::builder().uri("/theme/omarchy-live.css").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        assert_eq!(
            r2.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
    }

    #[test]
    fn bar_status_json_is_valid_waybar_shape() {
        let db = Database::open_in_memory().unwrap();
        let cfg = OmogConfig::default();
        let v = compute_bar_status(&cfg, &db);
        assert!(v.get("text").unwrap().as_str().unwrap().contains("[omog]"));
        assert!(v.get("tooltip").unwrap().is_string());
        assert_eq!(v.get("class").unwrap().as_str().unwrap(), "idle");
    }

    #[tokio::test]
    async fn drops_search_ranks_direct_matches_first_and_explains_secondary_hits() {
        let db = Database::open_in_memory().unwrap();
        let mk = |id: &str, org: &str, name: &str, ts: &str, tags: &str| crate::db::CatalogItem {
            id: id.into(),
            item_type: "model".into(),
            slug: format!("{org}-{name}").to_lowercase(),
            org: org.into(),
            name: name.into(),
            category: "llm".into(),
            repo_id: format!("{org}/{name}"),
            version: "main".into(),
            revision: "main".into(),
            family: "gguf".into(),
            summary: "Trending GGUF release".into(),
            license: "apache-2.0".into(),
            platforms_json: "[]".into(),
            formats_json: "[]".into(),
            packages_json: "[]".into(),
            upstream_status: "active".into(),
            trust_source: "unverified".into(),
            badges_json: "[]".into(),
            tags_json: tags.into(),
            source_adapter: "huggingface".into(),
            release_ts: ts.into(),
            min_vram_gb: 1.0,
            vetting_status: "vetted".into(),
            likes: 0,
            hf_likes: 0,
            trending_score: 0.0,
            seeders: 0,
        };
        db.upsert_catalog_item(&mk("model:huihui-ai/Huihui-Qwen4", "huihui-ai", "Huihui-Qwen4", "2026-12-20T22:15:48Z", r#"["unsloth"]"#)).unwrap();
        db.upsert_catalog_item(&mk("model:unsloth/Qwen4", "unsloth", "Qwen4", "2026-12-20T22:15:47Z", "[]")).unwrap();
        let (tx, _) = broadcast::channel(16);
        let app = build_router(AppState::new(OmogConfig::default(), db, tx));
        let resp = app
            .clone()
            .oneshot(Request::builder().uri("/v1/drops?item_type=all&q=unsloth&vetting=all").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let items = v["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["org"], "unsloth");
        assert!(items[0].get("match_reason").is_none());
        assert_eq!(items[0]["match_tier"], 0);
        assert_eq!(items[1]["org"], "huihui-ai");
        assert_eq!(items[1]["match_reason"], "Matched in tags: unsloth");

        // The served assets render the hint with custom CSS (no Tailwind).
        let js_resp = app
            .clone()
            .oneshot(Request::builder().uri("/assets/app.js").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let js = String::from_utf8(axum::body::to_bytes(js_resp.into_body(), 1 << 22).await.unwrap().to_vec()).unwrap();
        assert!(js.contains("it.match_reason"));
        let css_resp = app
            .oneshot(Request::builder().uri("/assets/app.css").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let css = String::from_utf8(axum::body::to_bytes(css_resp.into_body(), 1 << 22).await.unwrap().to_vec()).unwrap();
        assert!(css.contains(".match-hint"));
    }
}

#[cfg(test)]
mod v2_phase1_tests {
    use super::*;
    use crate::db::{LibraryEntry, NewsItem};
    use crate::engine::mock::MockEngine;
    use crate::news::{FeedFetcher, MockFeedFetcher};
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn state() -> AppState {
        let db = Database::open_in_memory().unwrap();
        let (tx, _) = broadcast::channel(64);
        AppState::new(OmogConfig::default(), db, tx)
    }

    async fn call(app: &Router, method: &str, uri: &str, body: Option<&str>) -> (StatusCode, String) {
        let mut b = Request::builder().method(method).uri(uri);
        if body.is_some() {
            b = b.header("content-type", "application/json");
        }
        let req = b.body(body.map(|s| Body::from(s.to_string())).unwrap_or(Body::empty())).unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 22).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    fn j(s: &str) -> serde_json::Value {
        serde_json::from_str(s).unwrap_or(serde_json::Value::Null)
    }

    fn write_theme(root: &std::path::Path, name: &str, bg: &str, accent: &str) {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("colors.toml"),
            format!("mode = \"dark\"\nbackground = \"{bg}\"\naccent = \"{accent}\"\ngreen = \"#00ff00\"\nyellow = \"#ffff00\"\n"),
        )
        .unwrap();
    }

    // ---------------- Themes ----------------

    #[tokio::test]
    async fn themes_endpoint_lists_discovered_themes_and_theme_css_follows_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let active = root.join("state/current");
        std::fs::create_dir_all(active.join("theme")).unwrap();
        std::fs::write(active.join("theme/colors.toml"), "mode = \"light\"\nbackground = \"#ffffff\"\naccent = \"#3b6ea5\"\ngreen = \"#2e7d32\"\nyellow = \"#a16207\"\n").unwrap();
        std::fs::write(active.join("theme.name"), "slate-light\n").unwrap();
        write_theme(&root.join("usr/themes"), "gruvbox", "#282828", "#83a598");
        write_theme(&root.join("config/omarchy/themes"), "gruvbox", "#111111", "#abcdef");
        write_theme(&root.join("config/omog/themes"), "mine", "#fafafa", "#654321");

        let st = state();
        *st.theme_dirs.write().unwrap() = crate::theme::ThemeDirs {
            active_omarchy: active.clone(),
            omarchy_builtin: root.join("usr/themes"),
            omarchy_user: root.join("config/omarchy/themes"),
            omog_user: root.join("config/omog/themes"),
        };
        let app = build_router(st.clone());

        let (code, body) = call(&app, "GET", "/v1/themes", None).await;
        assert_eq!(code, StatusCode::OK);
        let v = j(&body);
        assert_eq!(v["web_theme"], "auto");
        assert_eq!(v["omarchy_available"], true);
        let themes = v["themes"].as_array().unwrap();
        assert_eq!(themes[0]["id"], "auto");
        assert_eq!(themes[0]["source"], "active_omarchy");
        assert_eq!(themes[0]["swatch"], json!(["#ffffff", "#3b6ea5", "#2e7d32", "#a16207"]));
        let gruv = themes.iter().find(|t| t["id"] == "omarchy-gruvbox").unwrap();
        assert_eq!(gruv["source"], "omarchy_user");
        assert_eq!(gruv["swatch"][0], "#111111");
        assert!(themes.iter().any(|t| t["id"] == "omog-mine" && t["source"] == "omog_user"));
        for id in ["dark", "light", "high-contrast"] {
            let t = themes.iter().find(|t| t["id"] == id).unwrap();
            assert_eq!(t["source"], "builtin");
            assert_eq!(t["swatch"].as_array().unwrap().len(), 4);
        }

        // auto -> live active Omarchy theme
        let (_, css) = call(&app, "GET", "/v1/theme.css", None).await;
        assert!(css.contains("#ffffff"), "{css}");

        // select a discovered theme via settings -> theme.css serves it + SSE theme.changed
        let mut rx = st.events_tx.subscribe();
        let (code, body) = call(&app, "POST", "/v1/settings", Some(r#"{"web_theme":"omarchy-gruvbox"}"#)).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert_eq!(j(&body)["web_theme"], "omarchy-gruvbox");
        let ev = rx.try_recv().unwrap();
        assert!(ev.contains("theme.changed"), "{ev}");
        let (_, css) = call(&app, "GET", "/v1/theme.css", None).await;
        assert!(css.contains("#111111"), "{css}");

        // explicit legacy ?mode= still works
        let (_, css) = call(&app, "GET", "/v1/theme.css?mode=high-contrast", None).await;
        assert!(css.contains("#000000"), "{css}");

        let (code, _) = call(&app, "POST", "/v1/settings", Some(r#"{"web_theme":"does-not-exist"}"#)).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn theme_css_auto_falls_back_on_non_omarchy_host() {
        let tmp = tempfile::tempdir().unwrap();
        let st = state();
        *st.theme_dirs.write().unwrap() = crate::theme::ThemeDirs {
            active_omarchy: tmp.path().join("none"),
            omarchy_builtin: tmp.path().join("none2"),
            omarchy_user: tmp.path().join("none3"),
            omog_user: tmp.path().join("none4"),
        };
        let app = build_router(st);
        let (_, body) = call(&app, "GET", "/v1/themes", None).await;
        let v = j(&body);
        assert_eq!(v["omarchy_available"], false);
        assert_eq!(v["resolved"]["fallback"], true);
        let ids: Vec<String> = v["themes"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(ids, vec!["auto", "dark", "light", "high-contrast"]);
        let (code, css) = call(&app, "GET", "/v1/theme.css", None).await;
        assert_eq!(code, StatusCode::OK);
        assert!(css.contains(&crate::theme::ThemePalette::dark().background));
    }

    // ---------------- Settings / vitals ----------------

    #[tokio::test]
    async fn settings_expose_and_update_vitals_ticker_and_policy() {
        let st = state();
        let app = build_router(st.clone());
        let (code, body) = call(&app, "GET", "/v1/settings", None).await;
        assert_eq!(code, StatusCode::OK);
        let v = j(&body);
        assert_eq!(v["web_theme"], "auto");
        assert_eq!(v["news_policy_enabled"], false);
        assert_eq!(v["show_news_ticker"], true);
        assert_eq!(v["dashboard_vitals"].as_array().unwrap().len(), 5);
        assert_eq!(v["default_vetting_filter"], "vetted");

        let (code, body) = call(
            &app,
            "POST",
            "/v1/settings",
            Some(r#"{"dashboard_vitals":["gpu_vram","live_throughput","give_back_ratio"],"show_news_ticker":false,"news_policy_enabled":true}"#),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{body}");
        let v = j(&body);
        assert_eq!(v["dashboard_vitals"], json!(["gpu_vram", "live_throughput", "give_back_ratio"]));
        assert_eq!(v["show_news_ticker"], false);
        assert_eq!(v["news_policy_enabled"], true);
        // persisted only when config_path is set; tests never write config files
        assert_eq!(v["saved"], false);

        let (code, _) = call(&app, "POST", "/v1/settings", Some(r#"{"dashboard_vitals":["weather"]}"#)).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);

        // disabling vetting still requires the confirmation phrase
        let (code, _) = call(&app, "POST", "/v1/settings", Some(r#"{"vetting_enabled":false}"#)).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);
        assert!(st.cfg.read().unwrap().vetting_enabled);
    }

    // ---------------- News ----------------

    fn news(id: &str, kind: &str, title: &str, ts: &str, breaking: bool) -> NewsItem {
        NewsItem {
            id: id.into(),
            kind: kind.into(),
            source: "Test Source".into(),
            title: title.into(),
            url: format!("https://example.invalid/{id}"),
            summary: format!("summary of {title}"),
            published_ts: ts.into(),
            is_breaking: breaking,
            read_at: None,
            fetched_ts: ts.into(),
        }
    }

    fn seed_news(db: &Database) {
        db.upsert_news_item(&news("m1", "models", "New open model", "2026-12-21T10:00:00Z", false)).unwrap();
        db.upsert_news_item(&news("t1", "tools", "llama.cpp release", "2026-12-21T11:00:00Z", true)).unwrap();
        db.upsert_news_item(&news("d1", "datasets", "FineWeb update", "2026-12-20T10:00:00Z", false)).unwrap();
        db.upsert_news_item(&news("p1", "policy", "Export controls on AI chips", "2026-12-21T12:00:00Z", true)).unwrap();
    }

    fn ids(v: &serde_json::Value) -> Vec<String> {
        v["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect()
    }

    #[tokio::test]
    async fn news_endpoints_exclude_policy_unless_opted_in_and_requested() {
        let st = state();
        seed_news(&st.db);
        let app = build_router(st.clone());

        let (code, body) = call(&app, "GET", "/v1/news", None).await;
        assert_eq!(code, StatusCode::OK);
        let got = ids(&j(&body));
        assert_eq!(got.len(), 3);
        assert!(!got.contains(&"p1".to_string()));

        // even explicit policy request is excluded while opted out
        let (_, body) = call(&app, "GET", "/v1/news?kinds=policy", None).await;
        assert!(ids(&j(&body)).is_empty());
        let (_, body) = call(&app, "GET", "/v1/news?kinds=all", None).await;
        assert!(!ids(&j(&body)).contains(&"p1".to_string()));
        let (_, body) = call(&app, "GET", "/v1/news?q=chips", None).await;
        assert!(ids(&j(&body)).is_empty());

        // ticker: newest story per source, newest first, no policy while opted out
        // (all seeded stories share "Test Source", so only the newest one appears)
        let (_, body) = call(&app, "GET", "/v1/news/ticker", None).await;
        let v = j(&body);
        assert_eq!(v["enabled"], true);
        let t = ids(&v);
        assert_eq!(t, vec!["t1"]);
        assert!(!t.contains(&"p1".to_string()));

        // marking a hidden policy item read returns 404 while opted out
        let (code, _) = call(&app, "POST", "/v1/news/p1/read", None).await;
        assert_eq!(code, StatusCode::NOT_FOUND);
        let (code, body) = call(&app, "POST", "/v1/news/m1/read", None).await;
        assert_eq!(code, StatusCode::OK);
        assert!(j(&body)["item"]["read_at"].is_string());

        // filters
        let (_, body) = call(&app, "GET", "/v1/news?kinds=tools,datasets", None).await;
        assert_eq!(ids(&j(&body)).len(), 2);
        let (_, body) = call(&app, "GET", "/v1/news?breaking_only=true", None).await;
        assert_eq!(ids(&j(&body)), vec!["t1"]);
        let (_, body) = call(&app, "GET", "/v1/news?limit=1", None).await;
        assert_eq!(ids(&j(&body)).len(), 1);
        let (_, body) = call(&app, "GET", "/v1/news?q=fineweb", None).await;
        assert_eq!(ids(&j(&body)), vec!["d1"]);
        let (code, _) = call(&app, "GET", "/v1/news?kinds=bogus", None).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);

        // opt in: policy appears only when requested/included
        let (code, _) = call(&app, "POST", "/v1/settings", Some(r#"{"news_policy_enabled":true}"#)).await;
        assert_eq!(code, StatusCode::OK);
        let (_, body) = call(&app, "GET", "/v1/news", None).await;
        assert!(!ids(&j(&body)).contains(&"p1".to_string()), "default kinds still exclude policy");
        let (_, body) = call(&app, "GET", "/v1/news?kinds=policy", None).await;
        assert_eq!(ids(&j(&body)), vec!["p1"]);
        let (_, body) = call(&app, "GET", "/v1/news?kinds=all", None).await;
        assert!(ids(&j(&body)).contains(&"p1".to_string()));
        let (_, body) = call(&app, "GET", "/v1/news/ticker", None).await;
        assert!(ids(&j(&body)).contains(&"p1".to_string()));
        let (code, _) = call(&app, "POST", "/v1/news/p1/read", None).await;
        assert_eq!(code, StatusCode::OK);

        // ticker hidden via settings
        call(&app, "POST", "/v1/settings", Some(r#"{"show_news_ticker":false}"#)).await;
        let (_, body) = call(&app, "GET", "/v1/news/ticker", None).await;
        let v = j(&body);
        assert_eq!(v["enabled"], false);
        assert!(ids(&v).is_empty());
    }

    fn sourced_news(id: &str, kind: &str, source: &str, ts: &str) -> NewsItem {
        let mut n = news(id, kind, &format!("story {id}"), ts, false);
        n.source = source.into();
        n
    }

    #[tokio::test]
    async fn ticker_and_news_tab_share_live_news_items_newest_first_with_policy_opt_in() {
        let st = state();
        let db = &st.db;
        // Noisy source with several fresh stories must not fill the ticker.
        db.upsert_news_item(&sourced_news("a1", "datasets", "Academic Torrents (recent)", "2026-12-24T22:30:00Z")).unwrap();
        db.upsert_news_item(&sourced_news("a2", "datasets", "Academic Torrents (recent)", "2026-12-24T22:30:00Z")).unwrap();
        db.upsert_news_item(&sourced_news("a3", "datasets", "Academic Torrents (recent)", "2026-12-24T22:30:00Z")).unwrap();
        db.upsert_news_item(&sourced_news("l1", "tools", "llama.cpp releases", "2026-12-24T22:41:00Z")).unwrap();
        db.upsert_news_item(&sourced_news("v1", "tools", "vLLM releases", "2026-12-24T22:26:00Z")).unwrap();
        db.upsert_news_item(&sourced_news("n1", "models", "NostrFace (Models)", "2026-12-24T21:18:00Z")).unwrap();
        db.upsert_news_item(&sourced_news("p1", "policy", "EFF Deeplinks", "2026-12-24T23:00:00Z")).unwrap();
        let app = build_router(st.clone());

        // Policy opted out: newest first, one per source, no policy even though p1 is newest.
        let (_, body) = call(&app, "GET", "/v1/news/ticker", None).await;
        assert_eq!(ids(&j(&body)), vec!["l1", "a1", "v1", "n1"]);
        let (_, body) = call(&app, "GET", "/v1/news?kinds=models,tools,datasets", None).await;
        let tab = ids(&j(&body));
        assert_eq!(tab.first().map(String::as_str), Some("l1"), "ticker starts with the News tab's newest story");

        // Policy opted in: the same live rows, policy included in newest-first order.
        call(&app, "POST", "/v1/settings", Some(r#"{"news_policy_enabled":true}"#)).await;
        let (_, body) = call(&app, "GET", "/v1/news/ticker", None).await;
        assert_eq!(ids(&j(&body)), vec!["p1", "l1", "a1", "v1", "n1"]);
        let (_, body) = call(&app, "GET", "/v1/news?kinds=models,tools,datasets,policy", None).await;
        assert_eq!(ids(&j(&body)).first().map(String::as_str), Some("p1"));

        // A story stored later (as a refresh would) shows up in both views immediately.
        db.upsert_news_item(&sourced_news("o1", "tools", "Ollama releases", "2026-12-24T23:30:00Z")).unwrap();
        let (_, body) = call(&app, "GET", "/v1/news/ticker", None).await;
        assert_eq!(ids(&j(&body)).first().map(String::as_str), Some("o1"));
        let (_, body) = call(&app, "GET", "/v1/news?kinds=models,tools,datasets,policy", None).await;
        assert_eq!(ids(&j(&body)).first().map(String::as_str), Some("o1"));
    }

    #[tokio::test]
    async fn news_refresh_overlap_guard_and_refresh_seq_advance() {
        let mut st = state();
        st.news_cooldown_secs = 0;
        let mock = Arc::new(crate::news::MockFeedFetcher::new());
        let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>T</title><item><title>Model Drop</title><link>https://example.com/1</link><description>Hello</description></item></channel></rss>"#;
        for f in crate::news::starter_feeds() {
            mock.set(&f.url, rss);
        }
        st.news_fetcher = mock.clone();
        let app = build_router(st.clone());

        let (_, body) = call(&app, "GET", "/v1/health", None).await;
        let h = j(&body);
        assert_eq!(h["news_refresh_seq"], 0);
        assert!(h["news_last_refreshed_at"].is_null());
        assert_eq!(h["news_auto_refresh_minutes"], 60);

        // While another refresh holds the single-flight lock, manual refresh skips.
        let held = st.news_refresh_lock.clone().lock_owned().await;
        let (code, body) = call(&app, "POST", "/v1/news/refresh", None).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        let v = j(&body);
        assert_eq!(v["in_progress"], true);
        assert_eq!(v["cached"], true);
        assert!(mock.requested_urls().is_empty(), "overlapping manual refresh contacted feeds");
        // ...and the background tick skips too.
        assert!(!news_auto_refresh_once(&st).await);
        assert!(mock.requested_urls().is_empty(), "overlapping background refresh contacted feeds");
        drop(held);
        let (_, body) = call(&app, "GET", "/v1/health", None).await;
        assert_eq!(j(&body)["news_refresh_seq"], 0);

        // Manual refresh completes and advances the sequence.
        let (code, body) = call(&app, "POST", "/v1/news/refresh", None).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert_eq!(j(&body)["cached"], false);
        let (_, body) = call(&app, "GET", "/v1/health", None).await;
        let h = j(&body);
        assert_eq!(h["news_refresh_seq"], 1);
        assert!(h["news_last_refreshed_at"].is_string());

        // Background refresh completes and advances it again.
        assert!(news_auto_refresh_once(&st).await);
        let (_, body) = call(&app, "GET", "/v1/health", None).await;
        assert_eq!(j(&body)["news_refresh_seq"], 2);
    }

    #[tokio::test]
    async fn news_auto_refresh_loop_exits_on_shutdown_without_polling() {
        let mut st = state();
        let mock = Arc::new(crate::news::MockFeedFetcher::new());
        st.news_fetcher = mock.clone();
        let (tx, rx) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(news_auto_refresh_loop(st.clone(), rx));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        tx.send(true).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .expect("loop should stop on shutdown")
            .unwrap();
        assert!(mock.requested_urls().is_empty(), "loop polled before its first delay elapsed");
    }

    #[tokio::test]
    async fn news_read_endpoint_can_mark_unread_and_persists() {
        let st = state();
        seed_news(&st.db);
        let app = build_router(st.clone());
        let (code, body) = call(&app, "POST", "/v1/news/m1/read", None).await;
        assert_eq!(code, StatusCode::OK);
        assert!(j(&body)["item"]["read_at"].is_string());
        // Mark unread via {"read": false}; persisted in SQLite.
        let (code, body) = call(&app, "POST", "/v1/news/m1/read", Some(r#"{"read":false}"#)).await;
        assert_eq!(code, StatusCode::OK);
        assert!(j(&body)["item"]["read_at"].is_null());
        assert!(st.db.get_news_item("m1").unwrap().read_at.is_none());
        // Explicit {"read": true} marks read again.
        let (code, body) = call(&app, "POST", "/v1/news/m1/read", Some(r#"{"read":true}"#)).await;
        assert_eq!(code, StatusCode::OK);
        assert!(j(&body)["item"]["read_at"].is_string());
        let (code, _) = call(&app, "POST", "/v1/news/m1/read", Some(r#"{"read":"no"}"#)).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);
        let (code, _) = call(&app, "POST", "/v1/news/missing/read", Some(r#"{"read":false}"#)).await;
        assert_eq!(code, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn news_read_state_survives_feed_refresh_upsert_and_sqlite_reopen() {
        let dir = std::env::temp_dir().join(format!("omog-news-read-persist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("omog.db");
        let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>T</title><item><title>Model Drop</title><link>https://example.invalid/persist-1</link><description>Hello</description></item><item><title>Second Drop</title><link>https://example.invalid/persist-2</link><description>World</description></item></channel></rss>"#;
        let read_id;
        {
            let mut st = state();
            st.db = crate::db::Database::open(&path).unwrap();
            let mock = Arc::new(MockFeedFetcher::new());
            for f in crate::news::starter_feeds() {
                mock.set(&f.url, rss);
            }
            st.news_fetcher = mock.clone();
            st.news_cooldown_secs = 0;
            let app = build_router(st.clone());
            let db = st.db.clone();

            let (c, b) = call(&app, "POST", "/v1/news/refresh", None).await;
            assert_eq!(c, StatusCode::OK, "{b}");
            let (_, body) = call(&app, "GET", "/v1/news", None).await;
            let items = j(&body)["items"].as_array().unwrap().clone();
            assert!(items.len() >= 2, "{body}");
            read_id = items[0]["id"].as_str().unwrap().to_string();
            let (c, _) = call(&app, "POST", &format!("/v1/news/{read_id}/read"), None).await;
            assert_eq!(c, StatusCode::OK);
            assert!(db.get_news_item(&read_id).unwrap().read_at.is_some());

            // Full feed refresh that re-upserts every story (poller sends read_at: None).
            let (c, b) = call(&app, "POST", "/v1/news/refresh", None).await;
            assert_eq!(c, StatusCode::OK, "{b}");
            assert_eq!(j(&b)["cached"], false);
            assert!(mock.requested_urls().len() >= 2);
            assert!(db.get_news_item(&read_id).unwrap().read_at.is_some(), "refresh reset read state");
            let (_, body) = call(&app, "GET", "/v1/news", None).await;
            let it = j(&body)["items"].as_array().unwrap().iter().find(|i| i["id"] == read_id.as_str()).cloned().unwrap();
            assert!(it["read_at"].is_string());

            // Direct upsert of the same id with read_at None must not clear it either.
            let mut again = db.get_news_item(&read_id).unwrap();
            again.read_at = None;
            again.title = "Model Drop (updated)".into();
            db.upsert_news_item(&again).unwrap();
            assert!(db.get_news_item(&read_id).unwrap().read_at.is_some());

            // Same story URL re-categorised under a new id inherits the read state.
            let mut moved = db.get_news_item(&read_id).unwrap();
            moved.id = format!("{read_id}-recategorised");
            moved.kind = "tools".into();
            db.upsert_news_item(&moved).unwrap();
            assert!(db.get_news_item(&moved.id).unwrap().read_at.is_some(), "re-categorised story lost read state");
        }
        // Re-open SQLite from disk (simulates daemon restart / page reload against persisted state).
        let db2 = crate::db::Database::open(&path).unwrap();
        assert!(db2.get_news_item(&read_id).unwrap().read_at.is_some(), "read state lost after SQLite reopen");
        drop(db2);
        let _ = std::fs::remove_dir_all(&dir);
    }



    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Feed</title>
<item><title>Model &amp; release</title><link>https://example.invalid/a</link><description>&lt;p&gt;Hello model&lt;/p&gt;</description><pubDate>Mon, 21 Dec 2026 10:00:00 +0000</pubDate></item>
<item><title><![CDATA[Second story]]></title><link>https://example.invalid/b</link><description>Body</description><pubDate>Sun, 20 Dec 2026 10:00:00 GMT</pubDate></item>
</channel></rss>"#;

    const ATOM: &str = r#"<?xml version="1.0"?><feed xmlns="http://www.w3.org/2005/Atom">
<entry><title>llama.cpp b7000</title><link rel="alternate" href="https://example.invalid/r1"/><updated>2026-12-21T09:00:00Z</updated><content type="html">notes</content></entry>
</feed>"#;

    #[test]
    fn parses_rss_atom_and_json_feeds() {
        let r = crate::news::parse_feed(RSS);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].title, "Model & release");
        assert_eq!(r[0].summary, "Hello model");
        assert_eq!(r[1].title, "Second story");
        assert!(r[0].published.is_some());
        let a = crate::news::parse_feed(ATOM);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].url, "https://example.invalid/r1");
        let jf = r#"{"version":"https://jsonfeed.org/version/1.1","items":[{"id":"1","title":"J","url":"https://example.invalid/j","summary":"s","date_published":"2026-12-21T00:00:00Z"}]}"#;
        let jj = crate::news::parse_feed(jf);
        assert_eq!(jj.len(), 1);
        assert_eq!(jj[0].title, "J");
    }

    #[test]
    fn starter_feeds_load_mimirs_verified_pack() {
        let feeds = crate::news::starter_feeds();
        assert_eq!(feeds.len(), 33);
        let count = |k: crate::news::NewsKind| feeds.iter().filter(|f| f.kind == k).count();
        assert_eq!(count(crate::news::NewsKind::Models), 12);
        assert_eq!(count(crate::news::NewsKind::Tools), 8);
        assert_eq!(count(crate::news::NewsKind::Datasets), 5);
        assert_eq!(count(crate::news::NewsKind::Policy), 8);
        assert!(feeds.iter().filter(|f| f.kind == crate::news::NewsKind::Policy).all(|f| !f.enabled || !f.enabled));
        let polled = crate::news::feeds_to_poll(&feeds, false);
        assert!(polled.iter().all(|f| f.kind != crate::news::NewsKind::Policy));
        assert_eq!(polled.len(), 25);
        // oMLX ETag is unstable -> never send If-None-Match
        assert!(!feeds.iter().find(|f| f.id == "omlx-releases").unwrap().supports_etag);
        // Simon Willison supports Last-Modified
        assert!(feeds.iter().find(|f| f.id == "simonw-llms").unwrap().supports_last_modified);
    }

    #[tokio::test]
    async fn poller_makes_zero_requests_to_policy_feeds_when_opted_out_and_uses_etag_cache() {
        let db = Database::open_in_memory().unwrap();
        let mock = Arc::new(MockFeedFetcher::new());
        let feeds = crate::news::starter_feeds();
        for f in &feeds {
            mock.set(&f.url, if f.format == crate::news::FeedFormat::Atom { ATOM } else { RSS });
        }
        let policy_urls: Vec<String> = feeds
            .iter()
            .filter(|f| f.kind == crate::news::NewsKind::Policy)
            .map(|f| f.url.clone())
            .collect();
        let poller = crate::news::NewsPoller::new(feeds.clone(), mock.clone() as Arc<dyn FeedFetcher>);

        let report = poller.refresh(&db, false).await.unwrap();
        assert_eq!(report.policy_feeds_skipped, 8);
        let reqs = mock.requested_urls();
        assert!(!reqs.is_empty());
        assert!(reqs.iter().all(|u| !policy_urls.contains(u)), "policy feed contacted while opted out");
        let policy_items = db
            .list_news(&crate::db::NewsQuery { q: None, kinds: vec!["policy".into()], limit: 50, breaking_only: false, source: None })
            .unwrap();
        assert!(policy_items.is_empty());

        // Second poll sends the stored ETag for feeds that support it.
        mock.requests.lock().unwrap().clear();
        poller.refresh(&db, false).await.unwrap();
        let reqs = mock.requests.lock().unwrap().clone();
        let hf = feeds.iter().find(|f| f.id == "hf-blog").unwrap();
        let hf_req = reqs.iter().find(|r| r.url == hf.url).unwrap();
        assert!(hf_req.etag.is_some(), "expected If-None-Match validator on second poll");
        let omlx = feeds.iter().find(|f| f.id == "omlx-releases").unwrap();
        let omlx_req = reqs.iter().find(|r| r.url == omlx.url).unwrap();
        assert!(omlx_req.etag.is_none(), "unstable ETag must not be replayed");

        // Opted in: policy feeds are contacted.
        mock.requests.lock().unwrap().clear();
        poller.refresh(&db, true).await.unwrap();
        let reqs = mock.requested_urls();
        // The OIF flagship source is listed by its site URL but reads its four data files.
        assert!(policy_urls.iter().all(|u| {
            reqs.contains(u)
                || (*u == crate::news::OIF_SITE.to_string() + "/"
                    && crate::news::OifDataset::ALL.iter().all(|d| reqs.contains(&d.data_url())))
        }));
    }

    #[tokio::test]
    async fn news_refresh_endpoint_respects_policy_opt_in() {
        let st = state();
        let mock = Arc::new(MockFeedFetcher::new());
        let feeds = crate::news::starter_feeds();
        for f in &feeds {
            mock.set(&f.url, RSS);
        }
        let mut st = st;
        st.news_fetcher = mock.clone();
        let app = build_router(st.clone());
        let (code, body) = call(&app, "POST", "/v1/news/refresh", None).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert_eq!(j(&body)["policy_feeds_skipped"], 8);
        let policy_urls: Vec<String> = feeds.iter().filter(|f| f.kind == crate::news::NewsKind::Policy).map(|f| f.url.clone()).collect();
        assert!(mock.requested_urls().iter().all(|u| !policy_urls.contains(u)));
        let (_, body) = call(&app, "GET", "/v1/news/feeds", None).await;
        assert_eq!(j(&body)["feeds"].as_array().unwrap().len(), 33);
    }

    #[test]
    fn starter_datasets_are_seeded_into_catalog() {
        let db = Database::open_in_memory().unwrap();
        crate::adapters::seed_offline_catalog(&db).unwrap();
        let ds = db.list_catalog_filtered(Some("dataset"), None, Some("all")).unwrap();
        assert_eq!(ds.len(), 15, "{:?}", ds.iter().map(|d| d.repo_id.clone()).collect::<Vec<_>>());
        assert!(ds.iter().all(|d| d.item_type == "dataset"));
    }

    // ---------------- Vetting filter default ----------------

    #[tokio::test]
    async fn drops_library_and_swarm_default_to_vetted_filter_with_explicit_a_and_nv() {
        assert_eq!(crate::db::normalize_vetting_filter(None), "vetted");
        assert_eq!(crate::db::normalize_vetting_filter(Some("A")), "all");
        assert_eq!(crate::db::normalize_vetting_filter(Some("NV")), "unvetted");
        assert_eq!(crate::db::normalize_vetting_filter(Some("v")), "vetted");

        let st = state();
        let mk = |id: &str, status: &str| crate::db::CatalogItem {
            id: id.into(),
            item_type: "model".into(),
            slug: id.into(),
            org: "org".into(),
            name: id.into(),
            category: "llm".into(),
            repo_id: format!("org/{id}"),
            version: "v1".into(),
            revision: "main".into(),
            family: String::new(),
            summary: String::new(),
            license: "mit".into(),
            platforms_json: "[]".into(),
            formats_json: "[]".into(),
            packages_json: "[]".into(),
            upstream_status: "active".into(),
            trust_source: "unverified".into(),
            badges_json: "[]".into(),
            tags_json: "[]".into(),
            source_adapter: "test".into(),
            release_ts: "2026-12-20T00:00:00Z".into(),
            min_vram_gb: 1.0,
            vetting_status: status.into(),
            likes: 0,
            hf_likes: 0,
            trending_score: 0.0,
            seeders: 0,
        };
        st.db.upsert_catalog_item(&mk("vetted-one", "vetted")).unwrap();
        st.db.upsert_catalog_item(&mk("unvetted-one", "unvetted")).unwrap();
        let app = build_router(st);
        let names = |body: &str| -> Vec<String> {
            j(body)["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect()
        };
        let (_, body) = call(&app, "GET", "/v1/drops", None).await;
        assert_eq!(names(&body), vec!["vetted-one"]);
        let (_, body) = call(&app, "GET", "/v1/drops?vetting=A", None).await;
        assert_eq!(names(&body).len(), 2);
        let (_, body) = call(&app, "GET", "/v1/drops?vetting=all", None).await;
        assert_eq!(names(&body).len(), 2);
        let (_, body) = call(&app, "GET", "/v1/drops?vetting=NV", None).await;
        assert_eq!(names(&body), vec!["unvetted-one"]);
        let (_, body) = call(&app, "GET", "/v1/drops?vetting=V", None).await;
        assert_eq!(names(&body), vec!["vetted-one"]);
        let (code, _) = call(&app, "GET", "/v1/library", None).await;
        assert_eq!(code, StatusCode::OK);
        let (code, _) = call(&app, "GET", "/v1/swarm", None).await;
        assert_eq!(code, StatusCode::OK);
    }

    // ---------------- Library seed / pre-seed vetting ----------------

    fn lib_entry(id: &str, path: &std::path::Path, status: &str, sha: &str) -> LibraryEntry {
        LibraryEntry {
            id: id.into(),
            item_type: "model".into(),
            category: "llm".into(),
            dest_path: path.to_string_lossy().to_string(),
            verified_sha256: sha.into(),
            header_check: String::new(),
            vetting_status: status.into(),
            ready_for_json: "[]".into(),
            seeding_active: false,
            added_ts: "2026-12-21T00:00:00Z".into(),
            size_bytes: 0,
            torrent_path: None,
            magnet_uri: None,
            quarantine_report: None,
        }
    }

    fn torrent_has(bytes: &[u8], needle: &str) -> bool {
        bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
    }

    #[tokio::test]
    async fn preseed_vetting_on_blocks_unsafe_path_and_seeds_safe_path() {
        let tmp = tempfile::tempdir().unwrap();
        let evil_dir = tmp.path().join("evil");
        std::fs::create_dir_all(&evil_dir).unwrap();
        std::fs::write(evil_dir.join("evil.pkl"), b"\x80\x04cposix\nsystem\n(X\x02\x00\x00\x00id\ntR.").unwrap();

        let mut st = state();
        st.cfg.write().unwrap().state_dir = tmp.path().join("state");
        let engine = Arc::new(MockEngine::new());
        st.engine = engine.clone();
        st.db.upsert_library_entry(&lib_entry("lib-evil", &evil_dir, "unvetted", "")).unwrap();
        let app = build_router(st.clone());

        let (code, body) = call(&app, "POST", "/v1/library/lib-evil/seed", None).await;
        assert_eq!(code, StatusCode::CONFLICT, "{body}");
        let v = j(&body);
        assert_eq!(v["vetting_action"], "blocked_quarantined");
        assert_eq!(v["vetting_status"], "quarantined");
        assert!(engine.seed_requests().is_empty(), "unsafe item must not reach the engine");
        assert!(st.db.get_quarantine_report("lib-evil").is_ok());

        // Safe unvetted path: vetted by the pipeline, then seeded.
        let safe_dir = tmp.path().join("safe");
        std::fs::create_dir_all(&safe_dir).unwrap();
        std::fs::write(safe_dir.join("README.md"), b"safe content").unwrap();
        st.db.upsert_library_entry(&lib_entry("lib-safe", &safe_dir, "unvetted", "")).unwrap();
        let (code, body) = call(&app, "POST", "/v1/library/lib-safe/seed", None).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        let v = j(&body);
        assert_eq!(v["vetting_action"], "vetted_now");
        assert_eq!(v["vetting_status"], "vetted");
        assert_eq!(v["seeding_active"], true);
        assert_eq!(engine.seed_requests().len(), 1);
        assert!(!engine.seed_requests()[0].unvetted);

        let (code, body) = call(&app, "POST", "/v1/library/lib-safe/stop-seeding", None).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert_eq!(j(&body)["seeding_active"], false);
        assert!(!st.db.get_library_entry("lib-safe").unwrap().seeding_active);

        let (code, _) = call(&app, "POST", "/v1/library/missing/seed", None).await;
        assert_eq!(code, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn preseed_vetting_off_allows_seeding_and_stamps_unvetted() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("local-model");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.safetensors"), b"local bytes").unwrap();

        let mut st = state();
        {
            let mut cfg = st.cfg.write().unwrap();
            cfg.state_dir = tmp.path().join("state");
            cfg.vetting_enabled = false;
        }
        let engine = Arc::new(MockEngine::new());
        st.engine = engine.clone();
        st.db.upsert_library_entry(&lib_entry("lib-local", &dir, "unvetted", "")).unwrap();
        let app = build_router(st.clone());

        let (code, body) = call(&app, "POST", "/v1/library/lib-local/seed", None).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        let v = j(&body);
        assert_eq!(v["vetting_action"], "unvetted_stamped");
        assert_eq!(v["vetting_status"], "unvetted");
        let expected = format!("Omog {} (unvetted)", env!("CARGO_PKG_VERSION"));
        assert_eq!(v["client_identity"], expected);

        // omog-meta.json stamp
        let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("omog-meta.json")).unwrap()).unwrap();
        assert_eq!(meta["vetting_status"], "unvetted");
        assert_eq!(meta["verification"]["vetting_status"], "unvetted");

        // .torrent metadata stamp + engine request identity
        let reqs = engine.seed_requests();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].unvetted);
        assert_eq!(reqs[0].client_name, expected);
        assert!(torrent_has(&reqs[0].torrent_bytes, "vetting_status=unvetted"));
        assert!(torrent_has(&reqs[0].torrent_bytes, &expected));
        assert_eq!(crate::vetting::session_client_identity(false), expected);
        assert_eq!(crate::vetting::session_client_identity(true), format!("Omog {}", env!("CARGO_PKG_VERSION")));
    }

    #[tokio::test]
    async fn already_vetted_library_item_seeds_without_revet_and_changed_content_is_revetted() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("model.bin");
        std::fs::write(&f, b"good weights").unwrap();
        let (sha, _) = crate::verify::sha256_file(&f).unwrap();

        let st = state();
        st.cfg.write().unwrap().state_dir = tmp.path().join("state");
        st.db.upsert_library_entry(&lib_entry("lib-v", &f, "vetted", &sha)).unwrap();
        let app = build_router(st.clone());
        let (code, body) = call(&app, "POST", "/v1/library/lib-v/seed", None).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert_eq!(j(&body)["vetting_action"], "already_vetted");

        // Seed again: fingerprint stored, still already_vetted.
        let (_, body) = call(&app, "POST", "/v1/library/lib-v/seed", None).await;
        assert_eq!(j(&body)["vetting_action"], "already_vetted");

        // Content changes after vetting -> no longer "already vetted"; re-vetted (vetting ON).
        std::fs::write(&f, b"tampered weights!!").unwrap();
        let (_, body) = call(&app, "POST", "/v1/library/lib-v/seed", None).await;
        assert_ne!(j(&body)["vetting_action"], "already_vetted", "{body}");
    }

    #[test]
    fn torrent_metadata_stamping_keeps_info_dict_and_sorts_keys() {
        let raw = b"d4:infod4:name4:testee";
        let out = crate::vetting::stamp_torrent_metadata(raw, &[("comment", "vetting_status=unvetted"), ("created by", "Omog x (unvetted)")]).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert_eq!(s, "d7:comment23:vetting_status=unvetted10:created by17:Omog x (unvetted)4:infod4:name4:testee");
    }

    fn src_story(id: &str, kind: &str, source: &str, title: &str, minute: usize) -> NewsItem {
        let ts = format!("2026-12-{:02}T{:02}:{:02}:00Z", 1 + minute / 1440, (minute / 60) % 24, minute % 60);
        NewsItem {
            id: id.into(),
            kind: kind.into(),
            source: source.into(),
            title: title.into(),
            url: format!("https://example.invalid/{id}"),
            summary: format!("summary of {title}"),
            published_ts: ts.clone(),
            is_breaking: false,
            read_at: None,
            fetched_ts: ts,
        }
    }

    fn sources_of(v: &serde_json::Value) -> Vec<String> {
        v["items"].as_array().unwrap().iter().map(|i| i["source"].as_str().unwrap().to_string()).collect()
    }

    /// 40 older "Hugging Face Blog" model stories, 30 newer llama.cpp tool stories,
    /// 25 newer OIF policy stories.
    fn seed_sources(db: &Database) {
        for n in 0..40 {
            db.upsert_news_item(&src_story(&format!("hf{n}"), "models", "Hugging Face Blog", &format!("HF story {n}"), 1000 + n)).unwrap();
        }
        for n in 0..30 {
            db.upsert_news_item(&src_story(&format!("ll{n}"), "tools", "llama.cpp releases", &format!("llama story {n}"), 5000 + n)).unwrap();
        }
        for n in 0..25 {
            db.upsert_news_item(&src_story(&format!("oif{n}"), "policy", "OIF AI Legislation Tracker", &format!("OIF bill {n}"), 8000 + n)).unwrap();
        }
    }

    #[tokio::test]
    async fn news_source_param_filters_single_feed_without_cap_or_starvation() {
        let st = state();
        seed_sources(&st.db);
        let app = build_router(st.clone());

        // Browsing all sources keeps the 15-per-source cap.
        let (_, body) = call(&app, "GET", "/v1/news?kinds=models,tools&limit=200", None).await;
        let all = sources_of(&j(&body));
        assert_eq!(all.iter().filter(|s| *s == "Hugging Face Blog").count(), 15);

        // Drilling into one (older) source returns its full stream, not starved by newer feeds.
        let (code, body) = call(&app, "GET", "/v1/news?kinds=models,tools&source=Hugging%20Face%20Blog", None).await;
        assert_eq!(code, StatusCode::OK);
        let got = sources_of(&j(&body));
        assert_eq!(got.len(), 40);
        assert!(got.iter().all(|s| s == "Hugging Face Blog"));

        // Blank / whitespace source behaves like no source (cap still applies).
        let (_, body) = call(&app, "GET", "/v1/news?kinds=models,tools&limit=200&source=%20%20", None).await;
        let blank = sources_of(&j(&body));
        assert_eq!(blank.iter().filter(|s| *s == "Hugging Face Blog").count(), 15);

        // kinds: source outside the requested kinds returns nothing.
        let (_, body) = call(&app, "GET", "/v1/news?kinds=tools&source=Hugging%20Face%20Blog", None).await;
        assert!(sources_of(&j(&body)).is_empty());

        // q combines with source.
        let (_, body) = call(&app, "GET", "/v1/news?kinds=models,tools&source=Hugging%20Face%20Blog&q=story%203", None).await;
        let q = j(&body);
        let titles: Vec<String> = q["items"].as_array().unwrap().iter().map(|i| i["title"].as_str().unwrap().to_string()).collect();
        assert_eq!(titles.len(), 11, "{titles:?}");
        assert!(sources_of(&q).iter().all(|s| s == "Hugging Face Blog"));

        // Read state: mark two HF stories read; rows keep read_at so All/Unread/Read can split them.
        for id in ["hf1", "hf2"] {
            let (c, _) = call(&app, "POST", &format!("/v1/news/{id}/read"), None).await;
            assert_eq!(c, StatusCode::OK);
        }
        let (_, body) = call(&app, "GET", "/v1/news?kinds=models&source=Hugging%20Face%20Blog", None).await;
        let items = j(&body)["items"].as_array().unwrap().clone();
        assert_eq!(items.len(), 40);
        assert_eq!(items.iter().filter(|i| i["read_at"].is_string()).count(), 2);
        assert_eq!(items.iter().filter(|i| i["read_at"].is_null()).count(), 38);
    }

    #[tokio::test]
    async fn news_source_param_never_leaks_policy_when_opted_out() {
        let st = state();
        seed_sources(&st.db);
        assert!(!st.cfg.read().unwrap().news_policy_enabled);
        let app = build_router(st.clone());
        for uri in [
            "/v1/news?kinds=policy&source=OIF%20AI%20Legislation%20Tracker",
            "/v1/news?kinds=all&source=OIF%20AI%20Legislation%20Tracker",
            "/v1/news?source=OIF%20AI%20Legislation%20Tracker",
            "/v1/news?kinds=models,tools,datasets,policy&source=OIF%20AI%20Legislation%20Tracker&q=bill",
        ] {
            let (code, body) = call(&app, "GET", uri, None).await;
            assert_eq!(code, StatusCode::OK, "{uri}");
            assert!(sources_of(&j(&body)).is_empty(), "policy leaked via {uri}");
        }

        let (code, _) = call(&app, "POST", "/v1/settings", Some(r#"{"news_policy_enabled":true}"#)).await;
        assert_eq!(code, StatusCode::OK);
        let (_, body) = call(&app, "GET", "/v1/news?kinds=policy&source=OIF%20AI%20Legislation%20Tracker", None).await;
        let got = sources_of(&j(&body));
        assert_eq!(got.len(), 25, "opted-in policy drill-down bypasses the 15 cap");
        assert!(got.iter().all(|s| s == "OIF AI Legislation Tracker"));
    }

    // ---------------- YOLO Mode (Agent Queue auto-approve) ----------------

    fn yolo_valid_gguf_bytes() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"GGUF");
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(&[0u8; 64]);
        b
    }

    fn yolo_fixture(yolo: bool) -> (tempfile::TempDir, AppState, Arc<crate::engine::mock::MockEngine>, Database) {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = OmogConfig {
            staging_dir: tmp.path().join("staging"),
            quarantine_dir: tmp.path().join("quarantine"),
            state_dir: tmp.path().join("state"),
            weights_library_dir: tmp.path().join("library/models"),
            tools_library_dir: tmp.path().join("library/tools"),
            vetting_enabled: true,
            agent_queue_auto_approve: yolo,
            ..Default::default()
        };
        let db = Database::open_in_memory().unwrap();
        let item = crate::db::CatalogItem {
            id: "test:yolo-llm".into(),
            item_type: "model".into(),
            slug: "yolo-llm".into(),
            org: "test".into(),
            name: "YOLO LLM".into(),
            category: "llm".into(),
            repo_id: "test/yolo-llm".into(),
            version: "1.0".into(),
            revision: "main".into(),
            family: "llm".into(),
            summary: "test".into(),
            license: "MIT".into(),
            platforms_json: "[]".into(),
            formats_json: "[\"gguf\"]".into(),
            packages_json: "[]".into(),
            upstream_status: "active".into(),
            trust_source: "verified_org".into(),
            badges_json: "[]".into(),
            tags_json: "[]".into(),
            source_adapter: "test".into(),
            release_ts: "2026-01-01T00:00:00Z".into(),
            min_vram_gb: 1.0,
            vetting_status: "vetted".into(),
            likes: 0,
            hf_likes: 0,
            trending_score: 0.0,
            seeders: 0,
        };
        db.upsert_catalog_item(&item).unwrap();
        for (vid, gated, pickle, vram, hash) in [
            ("test:yolo-llm:q4", false, false, 1.0f32, "0123456789abcdef0123456789abcdef01234567"),
            ("test:yolo-llm:gated", true, false, 1.0, "1123456789abcdef0123456789abcdef01234567"),
            ("test:yolo-llm:huge", false, false, 9999.0, "2123456789abcdef0123456789abcdef01234567"),
        ] {
            let variant = crate::db::VariantRecord {
                id: vid.into(),
                item_id: item.id.clone(),
                infohash_v1: Some(hash.into()),
                infohash_v2: None,
                quant_label: Some("Q4_K_M".into()),
                files_json: "[]".into(),
                size_bytes: 88,
                est_vram_gb: vram,
                est_kv_gb_per_8k: 0.1,
                magnet_uri: format!("magnet:?xt=urn:btih:{hash}&dn=yolo"),
                magnet_v2_only: false,
                seeds: 5,
                leechers: 1,
                has_pickle: pickle,
                terms_gated: gated,
                terms_accepted_at: None,
                trust_source: "verified_org".into(),
                packing_version: None,
                webseeds_json: "[]".into(),
                badges_json: "[]".into(),
                trust_json: "{}".into(),
            };
            db.upsert_variant(&variant).unwrap();
        }
        let mock = Arc::new(crate::engine::mock::MockEngine::new());
        let (tx, _) = broadcast::channel(32);
        let mut st = AppState::new(cfg, db.clone(), tx);
        st.engine = mock.clone();
        (tmp, st, mock, db)
    }

    fn mcp_stage(agent: &str, variant: &str, extra_auto: bool) -> String {
        serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "stage_download_request", "arguments": { "agent_id": agent, "variant_id": variant, "reason": "yolo test", "auto_approve": extra_auto } }
        }).to_string()
    }

    fn mcp_payload(body: &str) -> serde_json::Value {
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        let t = v["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(t).unwrap_or_else(|e| panic!("mcp text not json ({e}): {t}"))
    }

    #[tokio::test]
    async fn yolo_off_agent_requests_stay_pending_and_start_nothing() {
        let (_tmp, st, _mock, db) = yolo_fixture(false);
        let app = build_router(st.clone());
        let (code, body) = call(&app, "POST", "/v1/agent-queue", Some(r#"{"variant_id":"test:yolo-llm:q4","agent_id":"agent-a","reason":"r"}"#)).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["status"], "pending");
        assert_eq!(v["auto_approved"], false);
        assert_eq!(v["download_started"], false);

        // An MCP agent asking for auto_approve itself must NOT get it while YOLO is off.
        let (code, body) = call(&app, "POST", "/mcp", Some(&mcp_stage("agent-b", "test:yolo-llm:q4", true))).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        let p = mcp_payload(&body);
        assert_eq!(p["status"], "pending", "{p}");
        assert_eq!(p["auto_approved"], false);
        assert!(p["message"].as_str().unwrap().contains("awaiting user approval"), "{p}");
        assert!(db.list_transfers().unwrap().is_empty(), "no transfer may start while YOLO is off");
        let (_, s) = call(&app, "GET", "/v1/settings", None).await;
        assert_eq!(serde_json::from_str::<serde_json::Value>(&s).unwrap()["agent_queue_auto_approve"], false);
    }

    #[tokio::test]
    async fn yolo_on_mcp_request_auto_approves_starts_transfer_and_vetting_still_quarantines() {
        let (_tmp, st, mock, db) = yolo_fixture(true);
        let app = build_router(st.clone());
        let (code, body) = call(&app, "POST", "/mcp", Some(&mcp_stage("agent-y", "test:yolo-llm:q4", false))).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        let p = mcp_payload(&body);
        assert_eq!(p["status"], "auto_approved", "{p}");
        assert_eq!(p["auto_approved"], true);
        assert_eq!(p["approved_by"], "yolo_auto");
        assert_eq!(p["download_started"], true, "{p}");
        let tid = p["transfer"]["id"].as_str().unwrap().to_string();
        let eid = p["transfer"]["engine_id"].as_str().unwrap().to_string();
        let staging = PathBuf::from(p["transfer"]["staging_path"].as_str().unwrap());
        assert_eq!(db.list_transfers().unwrap().len(), 1);

        // Audit trail visible in the queue listing.
        let (_, q) = call(&app, "GET", "/v1/agent-queue", None).await;
        let qv: serde_json::Value = serde_json::from_str(&q).unwrap();
        assert_eq!(qv["queue"][0]["approved_by"], "yolo_auto");

        // Vetting Gate still runs: a malicious payload is quarantined, never promoted.
        std::fs::write(staging.join("evil.pkl"), b"\x80\x04cos\nsystem\n(S'id'\ntR.").unwrap();
        mock.complete_transfer(&eid, 64).unwrap();
        sync_transfers_once(&st).await;
        let tr = db.get_transfer(&tid).unwrap();
        assert_eq!(tr.stage, "quarantined");
        assert!(db.list_library(None).unwrap().is_empty());
    }

    #[tokio::test]
    async fn yolo_on_clean_download_promotes_as_vetted() {
        let (_tmp, st, mock, db) = yolo_fixture(true);
        let app = build_router(st.clone());
        let (_, body) = call(&app, "POST", "/v1/queue", Some(r#"{"variant_id":"test:yolo-llm:q4","agent_id":"agent-z"}"#)).await;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["status"], "auto_approved", "{body}");
        let tid = v["transfer"]["id"].as_str().unwrap().to_string();
        let eid = v["transfer"]["engine_id"].as_str().unwrap().to_string();
        let staging = PathBuf::from(v["transfer"]["staging_path"].as_str().unwrap());
        std::fs::write(staging.join("tiny.gguf"), yolo_valid_gguf_bytes()).unwrap();
        mock.complete_transfer(&eid, 88).unwrap();
        sync_transfers_once(&st).await;
        assert_eq!(db.get_transfer(&tid).unwrap().vetting_status, "vetted");
        assert_eq!(db.list_library(None).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn yolo_never_auto_approves_terms_gated_or_over_vram_requests() {
        let (_tmp, st, _mock, db) = yolo_fixture(true);
        let app = build_router(st.clone());
        for vid in ["test:yolo-llm:gated", "test:yolo-llm:huge"] {
            let (_, body) = call(&app, "POST", "/v1/agent-queue", Some(&format!(r#"{{"variant_id":"{vid}","agent_id":"a"}}"#))).await;
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(v["status"], "pending", "{vid}: {body}");
            assert!(v["decision_note"].as_str().unwrap().contains("YOLO Mode skipped"), "{body}");
        }
        assert!(db.list_transfers().unwrap().is_empty());
    }

    #[tokio::test]
    async fn yolo_toggle_persists_live_and_picks_up_stdio_mcp_requests() {
        let (tmp, mut st, _mock, db) = yolo_fixture(false);
        let cfg_path = tmp.path().join("config.toml");
        st.cfg.read().unwrap().clone().save(Some(&cfg_path)).unwrap();
        st.config_path = Some(cfg_path.clone());
        let app = build_router(st.clone());

        // Backlog request staged before YOLO is enabled stays pending.
        let backlog = db.stage_queue_request("old-agent", "test:yolo-llm:q4", "before", 64.0, false).unwrap();

        let (code, body) = call(&app, "POST", "/v1/agent-queue/auto-approve", Some(r#"{"enabled":true}"#)).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert!(OmogConfig::load(Some(&cfg_path)).unwrap().agent_queue_auto_approve, "toggle persists to config.toml");
        assert!(st.cfg.read().unwrap().agent_queue_auto_approve, "toggle applies live");

        // Simulate stdio MCP / CLI staging while YOLO is on (flag set by that process).
        let ext = db.stage_queue_request("stdio-mcp", "test:yolo-llm:q4", "external", 64.0, false).unwrap();
        db.mark_queue_yolo_requested(&ext.req_id).unwrap();
        assert_eq!(process_yolo_requested(&st).await, 1);
        let done = db.get_queue_item(&ext.req_id).unwrap();
        assert_eq!(done.status, "auto_approved");
        assert!(done.auto_approved);
        assert_eq!(db.get_queue_item(&backlog.req_id).unwrap().status, "pending", "backlog is never auto-approved");
        assert_eq!(db.list_transfers().unwrap().len(), 1);

        // Settings API can turn it off; persisted and live.
        let (code, _) = call(&app, "POST", "/v1/settings", Some(r#"{"agent_queue_auto_approve":false}"#)).await;
        assert_eq!(code, StatusCode::OK);
        assert!(!OmogConfig::load(Some(&cfg_path)).unwrap().agent_queue_auto_approve);
        let (_, g) = call(&app, "GET", "/v1/agent-queue/auto-approve", None).await;
        assert_eq!(serde_json::from_str::<serde_json::Value>(&g).unwrap()["agent_queue_auto_approve"], false);
        let (_, body) = call(&app, "POST", "/v1/agent-queue", Some(r#"{"variant_id":"test:yolo-llm:q4","agent_id":"after"}"#)).await;
        assert_eq!(serde_json::from_str::<serde_json::Value>(&body).unwrap()["status"], "pending");
    }

    #[test]
    fn yolo_stdio_mcp_ignores_agent_auto_approve_and_flags_when_enabled() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("config.toml");
        let mut cfg = OmogConfig::default();
        cfg.save(Some(&cfg_path)).unwrap();
        let db = Database::open_in_memory().unwrap();
        crate::adapters::seed_offline_catalog(&db).unwrap();
        let vid = db.list_catalog(None, None).unwrap().iter()
            .find_map(|c| db.inspect_item(&c.id).ok().and_then(|v| v.variants.first().map(|x| x.id.clone())))
            .expect("variant");
        let ctx = crate::mcp::McpContext { config_path: Some(cfg_path.clone()) };
        let req = |auto: bool| crate::mcp::JsonRpcRequest {
            jsonrpc: Some("2.0".into()), id: Some(json!(1)), method: "tools/call".into(),
            params: serde_json::json!({ "name": "stage_download_request", "arguments": { "agent_id": "m", "variant_id": vid, "reason": "r", "auto_approve": auto } }),
        };
        let resp = crate::mcp::handle_rpc_with_context(req(true), &cfg, &db, &ctx).unwrap();
        let p: serde_json::Value = serde_json::from_str(resp.result.unwrap()["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(p["status"], "pending", "{p}");
        assert!(!db.get_queue_item(p["req_id"].as_str().unwrap()).unwrap().yolo_requested);

        cfg.agent_queue_auto_approve = true;
        cfg.save(Some(&cfg_path)).unwrap();
        // Pass the stale (YOLO off) cfg: stdio must re-read config.toml and see ON.
        let resp = crate::mcp::handle_rpc_with_context(req(false), &OmogConfig::default(), &db, &ctx).unwrap();
        let p: serde_json::Value = serde_json::from_str(resp.result.unwrap()["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(p["yolo_mode"], true, "{p}");
        let item = db.get_queue_item(p["req_id"].as_str().unwrap()).unwrap();
        assert!(item.yolo_requested || item.auto_approved, "stdio request flagged for daemon pickup");
    }
}


#[cfg(test)]
mod v2_phase2_tests {
    use super::*;
    use crate::db::LibraryEntry;
    use crate::news::MockFeedFetcher;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn make_state() -> AppState {
        let db = Database::open_in_memory().unwrap();
        let (tx, _) = broadcast::channel(32);
        AppState::new(OmogConfig::default(), db, tx)
    }

    async fn call(app: &Router, method: &str, uri: &str, body: Option<&str>) -> (StatusCode, String) {
        let mut b = Request::builder().method(method).uri(uri);
        if body.is_some() {
            b = b.header("content-type", "application/json");
        }
        let req = b
            .body(body.map(|s| Body::from(s.to_string())).unwrap_or(Body::empty()))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 22).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    #[tokio::test]
    async fn serves_locked_v2_web_ui_zero_tailwind_and_keybinds() {
        let app = build_router(make_state());
        let (code, html) = call(&app, "GET", "/", None).await;
        assert_eq!(code, StatusCode::OK);
        assert!(html.contains("Omog wordmark V3-A"));
        assert!(html.contains("data-go=\"dashboard\""));
        assert!(html.contains("data-go=\"search\""));
        assert!(html.contains("data-go=\"traffic\""));
        assert!(html.contains("data-go=\"library\""));
        assert!(html.contains("data-go=\"news\""));
        assert!(html.contains("data-go=\"settings\""));
        assert!(html.contains("NEED ATTN."));
        assert!(html.contains("AGENT QUEUE"));
        assert!(html.contains("MODELS"));
        assert!(html.contains("TOOLS"));
        assert!(html.contains("DATASETS"));
        assert!(html.contains("QUARANTINE"));
        assert!(html.contains("GIVE-BACK"));
        assert!(html.contains("id=\"library-search\""));
        assert!(html.contains("data-cat=\"policy\""));
        assert!(html.contains("01 Appearance &amp; Themes"));
        assert!(html.contains("02 Dashboard Vitals &amp; Footer Bar"));
        assert!(html.contains(r#"id="pool-active-dashboard_vitals""#));
        assert!(html.contains(r#"id="pool-active-footer_widgets""#));
        assert!(html.contains(r#"id="footer-widgets""#));
        assert!(html.contains("07 Daemon &amp; Setup Wizard"));
        assert!(!html.contains("08 Keybinds"));
        assert!(!html.contains("settings-keybinds-body"));
        assert!(html.contains("id=\"about-backdrop\""));
        assert!(html.contains("id=\"inspect-backdrop\""));
        assert!(html.contains("id=\"news-backdrop\""));
        assert!(html.contains("id=\"keybinds-backdrop\""));
        assert!(html.contains("<kbd>?</kbd> keybinds"));
        assert!(!html.contains("<kbd>?</kbd> keys"));
        assert!(!html.contains("tailwindcss"));
        assert!(!html.contains("cdn.tailwind"));

        let (code_css, css) = call(&app, "GET", "/assets/app.css", None).await;
        assert_eq!(code_css, StatusCode::OK);
        assert!(css.contains("@media (max-width: 1024px)"));
        assert!(css.contains("@media (max-width: 720px)"));
        assert!(!css.contains("tailwindcss"));

        let (code_js, js) = call(&app, "GET", "/assets/app.js", None).await;
        assert_eq!(code_js, StatusCode::OK);
        assert!(js.contains("KEYBINDS"));
        assert!(js.contains("refreshGlobal"));
        assert!(js.contains("/v1/library/rescan"));
        assert!(js.contains("/v1/library/seed"));
    }

    #[tokio::test]
    async fn library_seed_and_stop_seeding_support_ids_with_slashes() {
        let st = make_state();
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("qwen4.gguf");
        let mut gguf = b"GGUF".to_vec();
        gguf.extend_from_slice(&[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        std::fs::write(&file, &gguf).unwrap();
        let entry = LibraryEntry {
            id: "model:unsloth/Qwen4".into(),
            item_type: "model".into(),
            category: "llm".into(),
            dest_path: file.to_string_lossy().into(),
            verified_sha256: "abc123".into(),
            header_check: "gguf_ok".into(),
            vetting_status: "vetted".into(),
            ready_for_json: r#"["llama.cpp"]"#.into(),
            seeding_active: false,
            added_ts: "2026-12-21T00:00:00Z".into(),
            size_bytes: 0,
            torrent_path: None,
            magnet_uri: None,
            quarantine_report: None,
        };
        st.db.upsert_library_entry(&entry).unwrap();
        let app = build_router(st);

        let (code, body) = call(
            &app,
            "POST",
            "/v1/library/seed",
            Some(r#"{"id":"model:unsloth/Qwen4"}"#),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["seeding_active"], true);

        let (code2, body2) = call(
            &app,
            "POST",
            "/v1/library/stop-seeding",
            Some(r#"{"id":"model:unsloth/Qwen4"}"#),
        )
        .await;
        assert_eq!(code2, StatusCode::OK, "{body2}");
        let v2: serde_json::Value = serde_json::from_str(&body2).unwrap();
        assert_eq!(v2["seeding_active"], false);
    }

    #[tokio::test]
    async fn news_refresh_enforces_soft_cooldown_and_zero_policy_calls_when_off() {
        let mut st = make_state();
        let mock = Arc::new(MockFeedFetcher::new());
        let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>T</title><item><title>Model Drop</title><link>https://example.com/1</link><description>Hello</description></item></channel></rss>"#;
        for f in crate::news::starter_feeds() {
            mock.set(&f.url, rss);
        }
        st.news_fetcher = mock.clone();
        let app = build_router(st);

        let (c1, b1) = call(&app, "POST", "/v1/news/refresh", None).await;
        assert_eq!(c1, StatusCode::OK, "{b1}");
        let j1: serde_json::Value = serde_json::from_str(&b1).unwrap();
        assert_eq!(j1["cached"], false);
        let calls_after_first = mock.requested_urls().len();
        assert!(calls_after_first > 0);

        let (c2, b2) = call(&app, "POST", "/v1/news/refresh", None).await;
        assert_eq!(c2, StatusCode::OK, "{b2}");
        let j2: serde_json::Value = serde_json::from_str(&b2).unwrap();
        assert_eq!(j2["cached"], true);
        assert!(j2["cooldown_remaining_secs"].as_u64().unwrap() > 0);
        assert_eq!(mock.requested_urls().len(), calls_after_first);
    }

    #[tokio::test]
    async fn library_rescan_enforces_single_flight_lock() {
        let st = make_state();
        let lock = st.library_rescan_lock.clone();
        let app = build_router(st);

        let held = lock.lock().await;
        let (c1, b1) = call(&app, "POST", "/v1/library/rescan", None).await;
        assert_eq!(c1, StatusCode::OK, "{b1}");
        let j1: serde_json::Value = serde_json::from_str(&b1).unwrap();
        assert_eq!(j1["deduped"], true);
        assert_eq!(j1["in_flight"], true);
        drop(held);

        let (c2, b2) = call(&app, "POST", "/v1/library/rescan", None).await;
        assert_eq!(c2, StatusCode::OK, "{b2}");
        let j2: serde_json::Value = serde_json::from_str(&b2).unwrap();
        assert_eq!(j2["deduped"], false);
        assert_eq!(j2["in_flight"], false);
    }

    #[tokio::test]
    async fn theme_settings_news_and_web_routes_work_end_to_end() {
        let app = build_router(make_state());
        let (c1, b1) = call(&app, "GET", "/v1/themes", None).await;
        assert_eq!(c1, StatusCode::OK, "{b1}");
        let (c2, b2) = call(&app, "GET", "/v1/theme.css", None).await;
        assert_eq!(c2, StatusCode::OK, "{b2}");
        assert!(b2.contains("--omog-bg"));
        let (c3, b3) = call(&app, "GET", "/v1/settings", None).await;
        assert_eq!(c3, StatusCode::OK, "{b3}");
        let (c4, b4) = call(&app, "GET", "/v1/news", None).await;
        assert_eq!(c4, StatusCode::OK, "{b4}");
    }

    #[tokio::test]
    async fn tools_refresh_endpoint_discovers_offline_mock_and_falls_back() {
        use crate::adapters::github_tools::{MockRepoSearchClient, SearchOutcome};
        let mut st = make_state();
        crate::adapters::seed_offline_catalog(&st.db).unwrap();
        let mock = Arc::new(MockRepoSearchClient::new());
        mock.set_default(SearchOutcome::Body {
            body: serde_json::json!({"items":[
                {"full_name":"someone/fresh-agent","name":"fresh-agent","html_url":"https://github.com/someone/fresh-agent","description":"agent harness","stargazers_count":900,"topics":["mcp"],"archived":false}
            ]}).to_string(),
            etag: Some("\"t1\"".into()),
            rate_remaining: Some(8),
        });
        st.tools_client = mock.clone();
        let app = build_router(st);
        let (code, body) = call(&app, "POST", "/v1/tools/refresh?force=true", None).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(v["inserted_or_updated"].as_u64().unwrap() >= 1, "{body}");
        let (_, drops) = call(&app, "GET", "/v1/drops?item_type=tool&vetting=all", None).await;
        assert!(drops.contains("someone/fresh-agent"), "{drops}");

        // Cooldown: second non-forced call makes no new requests.
        let n = mock.requests().len();
        let (_, body2) = call(&app, "POST", "/v1/tools/refresh", None).await;
        assert!(body2.contains("\"cooldown\":true"), "{body2}");
        assert_eq!(mock.requests().len(), n);
    }

    #[tokio::test]
    async fn tools_refresh_offline_keeps_starter_tools() {
        use crate::adapters::github_tools::{MockRepoSearchClient, SearchOutcome};
        let mut st = make_state();
        crate::adapters::seed_offline_catalog(&st.db).unwrap();
        let before = st.db.list_catalog_filtered(Some("tool"), None, Some("all")).unwrap().len();
        let mock = Arc::new(MockRepoSearchClient::new());
        mock.set_default(SearchOutcome::Failed { error: "offline".into() });
        st.tools_client = mock;
        let app = build_router(st);
        let (code, body) = call(&app, "POST", "/v1/tools/refresh?force=true", None).await;
        assert_eq!(code, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["tools_in_catalog"].as_u64().unwrap() as usize, before);
    }

    #[tokio::test]
    async fn news_pull_endpoint_queues_match_or_hands_off_to_search() {
        let st = make_state();
        crate::adapters::seed_offline_catalog(&st.db).unwrap();
        let mk = |id: &str, title: &str, url: &str| crate::db::NewsItem {
            id: id.into(), kind: "tools".into(), source: "test".into(), title: title.into(), url: url.into(),
            summary: String::new(), published_ts: "2026-12-21T00:00:00Z".into(), is_breaking: false, read_at: None,
            fetched_ts: "2026-12-21T00:00:00Z".into(),
        };
        st.db.upsert_news_item(&mk("np1", "llama.cpp release", "https://github.com/ggml-org/llama.cpp")).unwrap();
        st.db.upsert_news_item(&mk("np2", "Zephyr Quantum Notebook debuts", "https://example.com/z")).unwrap();
        let db = st.db.clone();
        let app = build_router(st);
        let (c1, b1) = call(&app, "POST", "/v1/news/np1/pull", None).await;
        assert_eq!(c1, StatusCode::OK, "{b1}");
        assert!(b1.contains("\"action\":\"queued\""), "{b1}");
        assert_eq!(db.list_queue().unwrap().len(), 1);
        let (c2, b2) = call(&app, "POST", "/v1/news/np2/pull", None).await;
        assert_eq!(c2, StatusCode::OK, "{b2}");
        assert!(b2.contains("\"action\":\"search\""), "{b2}");
        assert!(b2.contains("Searching catalog for"), "{b2}");
        let (c3, _) = call(&app, "POST", "/v1/news/missing/pull", None).await;
        assert_eq!(c3, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn inspect_resolves_variant_ids_for_transfer_rows() {
        let st = make_state();
        crate::adapters::seed_offline_catalog(&st.db).unwrap();
        let tool = st.db.list_catalog_filtered(Some("tool"), None, Some("all")).unwrap().remove(0);
        let vid = st.db.inspect_item(&tool.id).unwrap().variants[0].id.clone();
        let app = build_router(st);
        let (code, body) = call(&app, "GET", &format!("/v1/inspect/{vid}"), None).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert!(body.contains(&tool.id), "{body}");
    }

    #[tokio::test]
    async fn web_ui_has_no_stubbed_or_post_mvp_controls() {
        let app = build_router(make_state());
        let (_, html) = call(&app, "GET", "/", None).await;
        let (_, js) = call(&app, "GET", "/assets/app.js", None).await;
        for needle in ["post-MVP", "post-mvp", "coming soon", "Coming soon", "not implemented", "Not implemented", "TODO", "Pull (post-MVP)"] {
            assert!(!html.contains(needle), "index.html still contains stub marker {needle}");
            assert!(!js.contains(needle), "app.js still contains stub marker {needle}");
        }
        // Beta: Pull (and the pull-only Inspect) removed from the News Article modal.
        assert!(!html.contains("id=\"news-pull\""));
        assert!(!html.contains("id=\"news-inspect\""));
        assert!(html.contains("id=\"news-read-more\""));
        assert!(!html.contains("id=\"news-ext\""));
        assert!(html.contains("id=\"tick-open-news\""));
        assert!(html.contains("id=\"traffic-filter-status\""));
        assert!(html.contains("id=\"library-seeding-only\""));
        assert!(!js.contains("/pull\", { method: \"POST\" }"));
        assert!(js.contains("/v1/tools/refresh"));
        assert!(js.contains("data-copy-path"));
        assert!(js.contains("data-review-quarantine"));
        assert!(!html.contains("tailwindcss") && !js.contains("tailwindcss"));
    }

    #[tokio::test]
    async fn catalog_tools_default_to_all_while_models_datasets_all_default_to_vetted() {
        let st = make_state();
        crate::adapters::seed_offline_catalog(&st.db).unwrap();
        // Add an unvetted discovered GitHub tool.
        let mut tool = st.db.list_catalog_filtered(Some("tool"), None, Some("all")).unwrap().remove(0);
        tool.id = "tool:gh:someone/discovered".into();
        tool.slug = "someone-discovered".into();
        tool.repo_id = "someone/discovered".into();
        tool.name = "discovered".into();
        tool.source_adapter = "github_tools".into();
        tool.vetting_status = "unvetted".into();
        st.db.upsert_catalog_item(&tool).unwrap();
        // Add an unvetted model so the V default is observable.
        let mut model = st.db.list_catalog_filtered(Some("model"), None, Some("all")).unwrap().remove(0);
        model.id = "model:someone/unvetted-model".into();
        model.slug = "unvetted-model".into();
        model.vetting_status = "unvetted".into();
        st.db.upsert_catalog_item(&model).unwrap();
        let app = build_router(st);

        let (_, tools_default) = call(&app, "GET", "/v1/catalog?item_type=tool", None).await;
        assert!(tools_default.contains("someone/discovered"), "Tools default should be A: {tools_default}");
        let (_, tools_v) = call(&app, "GET", "/v1/drops?item_type=tool&vetting=vetted", None).await;
        assert!(!tools_v.contains("someone/discovered"), "explicit V must win: {tools_v}");
        let (_, tools_nv) = call(&app, "GET", "/v1/drops?item_type=tool&vetting=NV", None).await;
        assert!(tools_nv.contains("someone/discovered") && !tools_nv.contains("ggml-org/llama.cpp"), "{tools_nv}");

        let (_, models_default) = call(&app, "GET", "/v1/drops?item_type=model", None).await;
        assert!(!models_default.contains("someone/unvetted-model"), "Models default should be V: {models_default}");
        let (_, models_all) = call(&app, "GET", "/v1/drops?item_type=model&vetting=all", None).await;
        assert!(models_all.contains("someone/unvetted-model"));
        let (_, ds_default) = call(&app, "GET", "/v1/drops?item_type=dataset", None).await;
        let (_, ds_v) = call(&app, "GET", "/v1/drops?item_type=dataset&vetting=vetted", None).await;
        assert_eq!(ds_default, ds_v);
        let (_, all_default) = call(&app, "GET", "/v1/drops?item_type=all", None).await;
        assert!(!all_default.contains("someone/discovered"), "All default should be V");
        let (_, none_default) = call(&app, "GET", "/v1/drops", None).await;
        assert!(!none_default.contains("someone/discovered"), "omitted type defaults to V");
    }

    #[tokio::test]
    async fn web_ui_search_tools_defaults_vetting_to_all() {
        let app = build_router(make_state());
        let (_, js) = call(&app, "GET", "/assets/app.js", None).await;
        assert!(js.contains("function applySearchVettingDefault()"));
        assert!(js.contains(r#"state.searchCat === "tool" ? (state.searchToolsVettingOverride || "A") : "V""#));
        assert!(js.contains("state.searchToolsVettingOverride = b.dataset.mode"));
    }

    #[tokio::test]
    async fn settings_direct_edit_persists_every_field_to_temp_config() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("config.toml");
        let initial = OmogConfig { state_dir: tmp.path().join("state"), ..Default::default() };
        initial.save(Some(&cfg_path)).unwrap();
        // unknown key written by hand must survive settings saves
        let mut text = std::fs::read_to_string(&cfg_path).unwrap();
        text.push_str("custom_user_key = 42\n");
        std::fs::write(&cfg_path, text).unwrap();

        let db = Database::open_in_memory().unwrap();
        let (tx, _) = broadcast::channel(16);
        let mut st = AppState::new(OmogConfig::load(Some(&cfg_path)).unwrap(), db, tx);
        st.config_path = Some(cfg_path.clone());
        let app = build_router(st);

        let lib = tmp.path().join("models");
        let body = serde_json::json!({
            "storage_layout": "custom",
            "staging_dir": tmp.path().join("staging").to_string_lossy(),
            "quarantine_dir": tmp.path().join("quarantine").to_string_lossy(),
            "state_dir": tmp.path().join("state2").to_string_lossy(),
            "archive_enabled": false,
            "weights_library_dir": lib.to_string_lossy(),
            "separate_tools_dir": false,
            "tools_library_dir": tmp.path().join("tools").to_string_lossy(),
            "nvme_seeding_quota_gb": 321,
            "archive_free_floor_gb": 77,
            "rig_vram_gb": 48.0,
            "give_back_enabled": true,
            "give_back_max_ratio": 2.5,
            "give_back_disk_cap_gb": 120,
            "give_back_rare_threshold": 4,
            "bind_addrs": ["127.0.0.1:17879"],
            "bind_interface": "tailscale0",
            "default_theme_mode": "gruvbox",
            "theme_follow_omarchy": false,
            "omarchy_theme_dir": tmp.path().join("omarchy").to_string_lossy(),
            "show_news_ticker": false,
            "news_policy_enabled": true
        });
        let (code, resp) = call(&app, "POST", "/v1/settings", Some(&body.to_string())).await;
        assert_eq!(code, StatusCode::OK, "{resp}");
        let v = serde_json::from_str::<serde_json::Value>(&resp).unwrap();
        assert_eq!(v["saved"], serde_json::json!(true));
        let restart: Vec<String> = v["restart_required"].as_array().unwrap().iter().map(|r| r["field"].as_str().unwrap().to_string()).collect();
        for f in ["bind_addrs", "bind_interface", "state_dir", "staging_dir", "omarchy_theme_dir"] {
            assert!(restart.contains(&f.to_string()), "missing restart note for {f}: {restart:?}");
        }

        let saved = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(saved.contains("custom_user_key = 42"), "unknown key preserved: {saved}");
        let disk: OmogConfig = toml::from_str(&saved).unwrap();
        assert_eq!(disk.storage_layout, "custom");
        assert_eq!(disk.staging_dir, tmp.path().join("staging"));
        assert_eq!(disk.quarantine_dir, tmp.path().join("quarantine"));
        assert_eq!(disk.state_dir, tmp.path().join("state2"));
        assert!(!disk.archive_enabled);
        assert_eq!(disk.weights_library_dir, lib);
        assert!(!disk.separate_tools_dir);
        assert_eq!(disk.tools_library_dir, tmp.path().join("tools"));
        assert_eq!(disk.nvme_seeding_quota_gb, 321);
        assert_eq!(disk.archive_free_floor_gb, 77);
        assert_eq!(disk.rig_vram_gb, 48.0);
        assert!(disk.give_back_enabled);
        assert_eq!(disk.give_back_max_ratio, 2.5);
        assert_eq!(disk.give_back_disk_cap_gb, 120);
        assert_eq!(disk.give_back_rare_threshold, 4);
        assert_eq!(disk.bind_addrs, vec!["127.0.0.1:17879".to_string()]);
        assert_eq!(disk.bind_interface.as_deref(), Some("tailscale0"));
        assert_eq!(disk.default_theme_mode, "gruvbox");
        assert!(!disk.theme_follow_omarchy);
        assert_eq!(disk.omarchy_theme_dir, tmp.path().join("omarchy"));
        assert!(!disk.show_news_ticker);
        assert!(disk.news_policy_enabled);

        // partial update leaves other fields untouched, and clearing bind_interface works
        let (code, resp) = call(&app, "POST", "/v1/settings", Some(r#"{"bind_interface":"","rig_vram_gb":64}"#)).await;
        assert_eq!(code, StatusCode::OK, "{resp}");
        let disk: OmogConfig = toml::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(disk.bind_interface, None);
        assert_eq!(disk.rig_vram_gb, 64.0);
        assert_eq!(disk.nvme_seeding_quota_gb, 321);

        // vetting toggle + setup wizard also persist now
        let (code, _) = call(&app, "POST", "/v1/settings/vetting", Some(r#"{"vetting_enabled":false,"confirm_disable_vetting":"DISABLE VETTING"}"#)).await;
        assert_eq!(code, StatusCode::OK);
        let disk: OmogConfig = toml::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert!(!disk.vetting_enabled);
        let (code, resp) = call(&app, "POST", "/v1/setup", Some(r#"{"storage_layout":"single_drive","vetting_enabled":true,"give_back_enabled":false,"archive_free_floor_gb":55}"#)).await;
        assert_eq!(code, StatusCode::OK, "{resp}");
        let disk: OmogConfig = toml::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(disk.storage_layout, "single_drive");
        assert!(disk.vetting_enabled);
        assert_eq!(disk.archive_free_floor_gb, 55);
        let (code, _) = call(&app, "POST", "/v1/seed-rules", Some(r#"{"enabled":true,"max_ratio":1.5}"#)).await;
        assert_eq!(code, StatusCode::OK);
        let disk: OmogConfig = toml::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert!(disk.give_back_enabled);
        assert_eq!(disk.give_back_max_ratio, 1.5);
    }

    #[tokio::test]
    async fn settings_direct_edit_rejects_invalid_values_without_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("config.toml");
        OmogConfig::default().save(Some(&cfg_path)).unwrap();
        let before = std::fs::read_to_string(&cfg_path).unwrap();
        let db = Database::open_in_memory().unwrap();
        let (tx, _) = broadcast::channel(16);
        let mut st = AppState::new(OmogConfig::default(), db, tx);
        st.config_path = Some(cfg_path.clone());
        let app = build_router(st);
        for bad in [
            r#"{"bind_addrs":["127.0.0.1:99999"]}"#,
            r#"{"bind_addrs":["0.0.0.0:7879"]}"#,
            r#"{"bind_addrs":["localhost:7879"]}"#,
            r#"{"bind_addrs":[]}"#,
            r#"{"staging_dir":"relative/path"}"#,
            r#"{"quarantine_dir":""}"#,
            r#"{"rig_vram_gb":-4}"#,
            r#"{"rig_vram_gb":0}"#,
            r#"{"give_back_max_ratio":-1}"#,
            r#"{"give_back_disk_cap_gb":0}"#,
            r#"{"give_back_rare_threshold":0}"#,
            r#"{"nvme_seeding_quota_gb":0}"#,
            r#"{"storage_layout":"raid"}"#,
            r#"{"default_theme_mode":"neon"}"#,
            r#"{"bind_interface":"bad interface!"}"#,
        ] {
            let (code, resp) = call(&app, "POST", "/v1/settings", Some(bad)).await;
            assert_eq!(code, StatusCode::BAD_REQUEST, "{bad} -> {resp}");
            assert!(serde_json::from_str::<serde_json::Value>(&resp).unwrap()["error"].is_string(), "{resp}");
        }
        // negative unsigned values are rejected by JSON parsing
        let (code, _) = call(&app, "POST", "/v1/settings", Some(r#"{"nvme_seeding_quota_gb":-5}"#)).await;
        assert!(code.is_client_error());
        assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), before, "invalid updates never touch config.toml");
        let (_, resp) = call(&app, "GET", "/v1/settings", None).await;
        assert_eq!(serde_json::from_str::<serde_json::Value>(&resp).unwrap()["config"]["storage_layout"], serde_json::json!(OmogConfig::default().storage_layout));
    }

    fn valid_gguf_bytes() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"GGUF");
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(&[0u8; 64]);
        b
    }

    #[tokio::test]
    async fn approved_queue_clean_download_promotes_to_library_without_autoseeding() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = OmogConfig {
            staging_dir: tmp.path().join("staging"),
            quarantine_dir: tmp.path().join("quarantine"),
            state_dir: tmp.path().join("state"),
            weights_library_dir: tmp.path().join("library/models"),
            tools_library_dir: tmp.path().join("library/tools"),
            vetting_enabled: true,
            give_back_enabled: false,
            ..Default::default()
        };

        let db = Database::open_in_memory().unwrap();
        let item = crate::db::CatalogItem {
            id: "test:tiny-llm".into(),
            item_type: "model".into(),
            slug: "tiny-llm".into(),
            org: "test".into(),
            name: "Tiny LLM".into(),
            category: "llm".into(),
            repo_id: "test/tiny-llm".into(),
            version: "1.0".into(),
            revision: "main".into(),
            family: "llm".into(),
            summary: "test".into(),
            license: "MIT".into(),
            platforms_json: "[]".into(),
            formats_json: "[\"gguf\"]".into(),
            packages_json: "[]".into(),
            upstream_status: "active".into(),
            trust_source: "verified_org".into(),
            badges_json: "[]".into(),
            tags_json: "[]".into(),
            source_adapter: "test".into(),
            release_ts: "2026-01-01T00:00:00Z".into(),
            min_vram_gb: 1.0,
            vetting_status: "vetted".into(),
            likes: 0,
            hf_likes: 0,
            trending_score: 0.0,
            seeders: 0,
        };
        db.upsert_catalog_item(&item).unwrap();
        let variant = crate::db::VariantRecord {
            id: "test:tiny-llm:q4".into(),
            item_id: item.id.clone(),
            infohash_v1: Some("0123456789abcdef0123456789abcdef01234567".into()),
            infohash_v2: None,
            quant_label: Some("Q4_K_M".into()),
            files_json: "[]".into(),
            size_bytes: 88,
            est_vram_gb: 1.0,
            est_kv_gb_per_8k: 0.1,
            magnet_uri: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=tiny-llm".into(),
            magnet_v2_only: false,
            seeds: 5,
            leechers: 1,
            has_pickle: false,
            terms_gated: false,
            terms_accepted_at: None,
            trust_source: "verified_org".into(),
            packing_version: None,
            webseeds_json: "[]".into(),
            badges_json: "[]".into(),
            trust_json: "{}".into(),
        };
        db.upsert_variant(&variant).unwrap();

        let mock = Arc::new(crate::engine::mock::MockEngine::new());
        let (tx, _) = broadcast::channel(32);
        let mut st = AppState::new(cfg.clone(), db.clone(), tx);
        st.engine = mock.clone();
        let app = build_router(st.clone());

        let (code, q_body) = call(
            &app,
            "POST",
            "/v1/queue",
            Some(r#"{"variant_id":"test:tiny-llm:q4","agent_id":"test","reason":"unit"}"#),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "queue stage failed: {q_body}");
        let req_id = serde_json::from_str::<serde_json::Value>(&q_body).unwrap()["req_id"]
            .as_str()
            .unwrap()
            .to_string();

        let (code, a_body) = call(&app, "POST", &format!("/v1/queue/{req_id}/approve"), None).await;
        assert_eq!(code, StatusCode::OK, "approve failed: {a_body}");
        let a_json: serde_json::Value = serde_json::from_str(&a_body).unwrap();
        let tid = a_json["transfer"]["id"].as_str().unwrap().to_string();
        let eid = a_json["transfer"]["engine_id"].as_str().unwrap().to_string();
        let staging_path = PathBuf::from(a_json["transfer"]["staging_path"].as_str().unwrap());

        let (code, _) = call(&app, "POST", &format!("/v1/transfers/{tid}/pause"), None).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(db.get_transfer(&tid).unwrap().stage, "paused");
        let (code, _) = call(&app, "POST", &format!("/v1/transfers/{tid}/resume"), None).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(db.get_transfer(&tid).unwrap().stage, "downloading");

        std::fs::write(staging_path.join("tiny.gguf"), valid_gguf_bytes()).unwrap();
        mock.complete_transfer(&eid, 88).unwrap();

        let touched = sync_transfers_once(&st).await;
        assert_eq!(touched, 1);

        let tr = db.get_transfer(&tid).unwrap();
        assert_eq!(tr.stage, "complete");
        assert_eq!(tr.vetting_status, "vetted");

        let lib = db.list_library(None).unwrap();
        assert_eq!(lib.len(), 1);
        assert_eq!(lib[0].vetting_status, "vetted");
        assert!(!lib[0].seeding_active, "promoted item must never auto-seed");
        assert!(PathBuf::from(&lib[0].dest_path).join("omog-meta.json").is_file());
    }

    #[tokio::test]
    async fn approved_queue_malicious_payload_is_quarantined_with_report() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = OmogConfig {
            staging_dir: tmp.path().join("staging"),
            quarantine_dir: tmp.path().join("quarantine"),
            state_dir: tmp.path().join("state"),
            weights_library_dir: tmp.path().join("library/models"),
            tools_library_dir: tmp.path().join("library/tools"),
            vetting_enabled: true,
            ..Default::default()
        };

        let db = Database::open_in_memory().unwrap();
        let item = crate::db::CatalogItem {
            id: "test:bad-model".into(),
            item_type: "model".into(),
            slug: "bad-model".into(),
            org: "test".into(),
            name: "Bad Model".into(),
            category: "llm".into(),
            repo_id: "test/bad-model".into(),
            version: "1.0".into(),
            revision: "main".into(),
            family: "llm".into(),
            summary: "test".into(),
            license: "MIT".into(),
            platforms_json: "[]".into(),
            formats_json: "[]".into(),
            packages_json: "[]".into(),
            upstream_status: "active".into(),
            trust_source: "unverified".into(),
            badges_json: "[]".into(),
            tags_json: "[]".into(),
            source_adapter: "test".into(),
            release_ts: "2026-01-01T00:00:00Z".into(),
            min_vram_gb: 1.0,
            vetting_status: "unvetted".into(),
            likes: 0,
            hf_likes: 0,
            trending_score: 0.0,
            seeders: 0,
        };
        db.upsert_catalog_item(&item).unwrap();
        let variant = crate::db::VariantRecord {
            id: "test:bad-model:pkl".into(),
            item_id: item.id.clone(),
            infohash_v1: Some("fedcba9876543210fedcba9876543210fedcba98".into()),
            infohash_v2: None,
            quant_label: Some("PKL".into()),
            files_json: "[]".into(),
            size_bytes: 64,
            est_vram_gb: 1.0,
            est_kv_gb_per_8k: 0.1,
            magnet_uri: "magnet:?xt=urn:btih:fedcba9876543210fedcba9876543210fedcba98&dn=bad".into(),
            magnet_v2_only: false,
            seeds: 1,
            leechers: 0,
            has_pickle: true,
            terms_gated: false,
            terms_accepted_at: None,
            trust_source: "unverified".into(),
            packing_version: None,
            webseeds_json: "[]".into(),
            badges_json: "[]".into(),
            trust_json: "{}".into(),
        };
        db.upsert_variant(&variant).unwrap();

        let mock = Arc::new(crate::engine::mock::MockEngine::new());
        let (tx, _) = broadcast::channel(32);
        let mut st = AppState::new(cfg.clone(), db.clone(), tx);
        st.engine = mock.clone();
        let app = build_router(st.clone());

        let (_, q_body) = call(
            &app,
            "POST",
            "/v1/queue",
            Some(r#"{"variant_id":"test:bad-model:pkl"}"#),
        )
        .await;
        let req_id = serde_json::from_str::<serde_json::Value>(&q_body).unwrap()["req_id"]
            .as_str()
            .unwrap()
            .to_string();
        let (code, a_body) = call(&app, "POST", &format!("/v1/queue/{req_id}/approve"), None).await;
        assert_eq!(code, StatusCode::OK, "approve failed: {a_body}");
        let a_json: serde_json::Value = serde_json::from_str(&a_body).unwrap();
        let tid = a_json["transfer"]["id"].as_str().unwrap().to_string();
        let eid = a_json["transfer"]["engine_id"].as_str().unwrap().to_string();
        let staging_path = PathBuf::from(a_json["transfer"]["staging_path"].as_str().unwrap());

        std::fs::write(staging_path.join("evil.pkl"), b"\x80\x04cos\nsystem\n(S'id'\ntR.").unwrap();
        mock.complete_transfer(&eid, 64).unwrap();

        sync_transfers_once(&st).await;

        let tr = db.get_transfer(&tid).unwrap();
        assert_eq!(tr.stage, "quarantined");
        assert_eq!(tr.vetting_status, "quarantined");
        assert!(db.list_library(None).unwrap().is_empty());

        let (q_code, qr_body) = call(&app, "GET", &format!("/v1/quarantine/{tid}"), None).await;
        assert_eq!(q_code, StatusCode::OK, "expected quarantine report: {qr_body}");
    }

    #[tokio::test]
    async fn seed_embeds_configured_default_trackers_persists_magnet_and_stops_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = OmogConfig {
            state_dir: tmp.path().join("state"),
            weights_library_dir: tmp.path().join("models"),
            ..Default::default()
        };
        std::fs::create_dir_all(&cfg.weights_library_dir).unwrap();
        let gguf = cfg.weights_library_dir.join("seedable.gguf");
        std::fs::write(&gguf, valid_gguf_bytes()).unwrap();

        let db = Database::open_in_memory().unwrap();
        let (tx, _) = broadcast::channel(32);
        let mut st = AppState::new(cfg.clone(), db.clone(), tx);
        st.config_path = Some(tmp.path().join("config.toml"));
        let app = build_router(st.clone());

        let (code, s_body) = call(
            &app,
            "POST",
            "/v1/settings",
            Some(r#"{"bt_listen_port":51413,"bt_upnp_enabled":false,"default_trackers":["udp://tracker.opentrackr.org:1337/announce","https://tracker.tamersunion.org:443/announce"]}"#),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "settings failed: {s_body}");
        let s_json: serde_json::Value = serde_json::from_str(&s_body).unwrap();
        let restart_fields: Vec<&str> = s_json["restart_required"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|x| x["field"].as_str())
            .collect();
        assert!(restart_fields.contains(&"bt_listen_port"));
        assert!(restart_fields.contains(&"bt_upnp_enabled"));

        let (code, scan_body) = call(&app, "POST", "/v1/library/scan", None).await;
        assert_eq!(code, StatusCode::OK);
        let scan_json: serde_json::Value = serde_json::from_str(&scan_body).unwrap();
        assert_eq!(scan_json["discovered"], 1);
        assert_eq!(scan_json["total"], 1);

        let lib = db.list_library(None).unwrap();
        let id = lib[0].id.clone();

        let (code, seed_body) = call(
            &app,
            "POST",
            "/v1/library/seed",
            Some(&serde_json::json!({ "id": id }).to_string()),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "seed failed: {seed_body}");
        let seed_json: serde_json::Value = serde_json::from_str(&seed_body).unwrap();
        let magnet = seed_json["magnet_uri"].as_str().expect("magnet_uri present");
        assert!(magnet.starts_with("magnet:?xt=urn:btih:"));
        assert!(magnet.contains("tracker.opentrackr.org"));
        assert!(magnet.contains("tracker.tamersunion.org"));

        let tpath = seed_json["torrent_path"].as_str().expect("torrent_path present");
        let tbytes = std::fs::read(tpath).unwrap();
        let tstr = String::from_utf8_lossy(&tbytes);
        assert!(tstr.contains("udp://tracker.opentrackr.org:1337/announce"));
        assert!(tstr.contains("https://tracker.tamersunion.org:443/announce"));

        let (_, l_body) = call(&app, "GET", "/v1/library?vetting=all", None).await;
        assert!(l_body.contains("magnet:?xt=urn:btih:"));

        let (code, stop_body) = call(
            &app,
            "POST",
            "/v1/library/stop-seeding",
            Some(&serde_json::json!({ "id": id }).to_string()),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "stop failed: {stop_body}");
        assert!(!db.get_library_entry(&id).unwrap().seeding_active);
        assert!(gguf.exists(), "stop seeding must never delete local file");
    }
}

#[cfg(test)]
mod fs_dirs_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn app() -> Router {
        let db = Database::open_in_memory().unwrap();
        let (tx, _) = broadcast::channel(16);
        build_router(AppState::new(OmogConfig::default(), db, tx))
    }

    async fn get_json(app: &Router, uri: &str) -> (StatusCode, serde_json::Value) {
        let req = Request::builder().method("GET").uri(uri).body(Body::empty()).unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 22).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    fn names(v: &serde_json::Value) -> Vec<String> {
        v["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap().to_string()).collect()
    }

    fn enc(p: &std::path::Path) -> String {
        p.display().to_string().replace(' ', "%20")
    }

    #[tokio::test]
    async fn fs_dirs_lists_only_subdirectories_sorted_and_hides_dotdirs_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for d in ["models/gguf", "models/safetensors", "tools", ".hidden-cache"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("readme.txt"), "not a directory").unwrap();
        let app = app();

        let (code, body) = get_json(&app, &format!("/v1/fs/dirs?path={}", enc(root))).await;
        assert_eq!(code, StatusCode::OK);
        let canon = std::fs::canonicalize(root).unwrap();
        assert_eq!(body["current_path"].as_str().unwrap(), canon.display().to_string());
        assert_eq!(body["fell_back"], false);
        assert_eq!(names(&body), vec!["models", "tools"]);
        assert!(body["entries"][0]["readable"].as_bool().unwrap());
        assert_eq!(body["parent_path"].as_str().unwrap(), canon.parent().unwrap().display().to_string());
        assert!(body["warning"].is_null());

        let (_, nested) = get_json(&app, &format!("/v1/fs/dirs?path={}", enc(&root.join("models")))).await;
        assert_eq!(names(&nested), vec!["gguf", "safetensors"]);

        let (_, with_hidden) = get_json(&app, &format!("/v1/fs/dirs?hidden=1&path={}", enc(root))).await;
        assert_eq!(names(&with_hidden), vec![".hidden-cache", "models", "tools"]);
    }

    #[tokio::test]
    async fn fs_dirs_falls_back_to_nearest_existing_parent_for_missing_paths_and_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("models/gguf")).unwrap();
        std::fs::write(root.join("models/file.bin"), "x").unwrap();
        let app = app();

        let missing = root.join("models/not-yet/created/deeper");
        let (code, body) = get_json(&app, &format!("/v1/fs/dirs?path={}", enc(&missing))).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(body["fell_back"], true);
        assert_eq!(body["requested_path"].as_str().unwrap(), missing.display().to_string());
        let models = std::fs::canonicalize(root.join("models")).unwrap();
        assert_eq!(body["current_path"].as_str().unwrap(), models.display().to_string());
        assert_eq!(names(&body), vec!["gguf"]);

        let file = root.join("models/file.bin");
        let (code, body) = get_json(&app, &format!("/v1/fs/dirs?path={}", enc(&file))).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(body["fell_back"], true);
        assert_eq!(body["current_path"].as_str().unwrap(), models.display().to_string());
    }

    #[tokio::test]
    async fn fs_dirs_root_has_no_parent_and_quick_roots_include_slash_home_and_mnt() {
        let app = app();
        let (code, body) = get_json(&app, "/v1/fs/dirs?path=/").await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(body["current_path"], "/");
        assert!(body["parent_path"].is_null());
        assert_eq!(body["fell_back"], false);
        assert!(names(&body).iter().any(|n| !n.is_empty()));

        let roots = body["quick_roots"].as_array().unwrap();
        let labels: Vec<&str> = roots.iter().map(|r| r["label"].as_str().unwrap()).collect();
        assert_eq!(labels[0], "/");
        assert!(labels.contains(&"~"), "home quick root missing: {labels:?}");
        if std::path::Path::new("/mnt").is_dir() {
            assert!(labels.contains(&"/mnt"));
        }
        for r in roots {
            assert!(std::path::Path::new(r["path"].as_str().unwrap()).is_dir());
        }

        // Default (no path) opens at $HOME.
        let (code, def) = get_json(&app, "/v1/fs/dirs").await;
        assert_eq!(code, StatusCode::OK);
        if let Some(h) = fs_home() {
            let hc = std::fs::canonicalize(&h).unwrap();
            assert_eq!(def["current_path"].as_str().unwrap(), hc.display().to_string());
            let (_, tilde) = get_json(&app, "/v1/fs/dirs?path=~").await;
            assert_eq!(tilde["current_path"], def["current_path"]);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fs_dirs_reports_permission_denied_without_500() {
        use std::os::unix::fs::PermissionsExt;
        // Root bypasses permission bits, so skip there.
        if unsafe { libc_geteuid() } == 0 {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let locked = tmp.path().join("locked");
        std::fs::create_dir_all(locked.join("inner")).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let app = app();

        let (code, body) = get_json(&app, &format!("/v1/fs/dirs?path={}", enc(&locked))).await;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(code, StatusCode::OK);
        assert!(body["warning"].as_str().unwrap_or("").contains("Permission denied"), "{body}");
        assert!(body["entries"].as_array().unwrap().is_empty());
    }

    #[cfg(unix)]
    unsafe fn libc_geteuid() -> u32 {
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        unsafe { geteuid() }
    }
    #[tokio::test]
    async fn settings_trackers_and_news_feeds_persist_and_poll_respects_overrides() {
        use crate::news::{FeedFetcher, FetchRequest, FetchResponse};
        use std::sync::Mutex;

        struct RecordingFetcher {
            urls: Mutex<Vec<String>>,
        }
        #[async_trait::async_trait]
        impl FeedFetcher for RecordingFetcher {
            async fn fetch(&self, req: &FetchRequest) -> crate::error::Result<FetchResponse> {
                self.urls.lock().unwrap().push(req.url.clone());
                if req.url.contains("fail.example") {
                    return Err(crate::error::OmogError::Io(std::io::Error::other("simulated HTTP 503")));
                }
                let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Custom</title><item><title>Open Model 9B Release</title><link>https://custom.example/post-1</link><description>Weights out now</description></item></channel></rss>"#;
                Ok(FetchResponse::Body {
                    body: rss.into(),
                    etag: Some("v1".into()),
                    last_modified: None,
                })
            }
        }

        async fn req_json(app: &Router, method: &str, uri: &str, body: Option<&str>) -> (StatusCode, serde_json::Value) {
            let mut b = Request::builder().method(method).uri(uri);
            if body.is_some() {
                b = b.header("content-type", "application/json");
            }
            let req = b.body(body.map(|s| Body::from(s.to_string())).unwrap_or(Body::empty())).unwrap();
            let resp = app.clone().oneshot(req).await.unwrap();
            let status = resp.status();
            let bytes = axum::body::to_bytes(resp.into_body(), 1 << 22).await.unwrap();
            (status, serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({})))
        }

        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("config.toml");
        let db = Database::open_in_memory().unwrap();
        let cfg = OmogConfig::default();
        cfg.save(Some(&cfg_path)).unwrap();
        let fetcher = Arc::new(RecordingFetcher { urls: Mutex::new(Vec::new()) });
        let (tx, _) = broadcast::channel(32);
        let mut st = AppState::new(cfg, db, tx);
        st.config_path = Some(cfg_path.clone());
        st.news_fetcher = fetcher.clone();
        st.news_cooldown_secs = 0;
        let app = build_router(st);

        // 1. Update structured trackers via POST /v1/settings
        let (code, resp) = req_json(
            &app,
            "POST",
            "/v1/settings",
            Some(r#"{"trackers":[{"url":"udp://tracker.opentrackr.org:1337/announce","name":"OpenTrackr","enabled":false,"builtin":true},{"url":"https://custom.tracker.test/announce","name":"Lab Tracker","enabled":true,"builtin":false}]}"#),
        ).await;
        assert_eq!(code, StatusCode::OK, "{resp}");
        assert_eq!(resp["config"]["default_trackers"].as_array().unwrap().len(), 1);
        assert_eq!(resp["config"]["default_trackers"][0], "https://custom.tracker.test/announce");

        // 2. Disable all starter feeds, add two custom feeds (one ok, one error)
        let mut overrides = serde_json::Map::new();
        for f in crate::news::starter_feeds() {
            overrides.insert(f.id, json!(false));
        }
        let body = json!({
            "news_feed_overrides": overrides,
            "custom_news_feeds": [
                {
                    "name": "Lab Models Feed",
                    "url": "https://custom.example/rss.xml",
                    "kind": "models",
                    "format": "rss",
                    "enabled": true,
                    "poll_interval_minutes": 30
                },
                {
                    "name": "Flaky Feed",
                    "url": "https://fail.example/rss.xml",
                    "kind": "tools",
                    "format": "auto",
                    "enabled": true,
                    "poll_interval_minutes": 60
                }
            ]
        });
        let (code, resp) = req_json(&app, "POST", "/v1/settings", Some(&body.to_string())).await;
        assert_eq!(code, StatusCode::OK, "{resp}");

        // 3. Refresh news -> should poll ONLY the two enabled custom feeds
        let (code, _) = req_json(&app, "POST", "/v1/news/refresh", None).await;
        assert_eq!(code, StatusCode::OK);
        let polled = fetcher.urls.lock().unwrap().clone();
        assert_eq!(polled.len(), 2, "expected only the 2 custom feeds to be polled, got {polled:?}");
        assert!(polled.contains(&"https://custom.example/rss.xml".to_string()));
        assert!(polled.contains(&"https://fail.example/rss.xml".to_string()));

        // 4. GET /v1/news/feeds should report status (ok / error / disabled) + last_updated_ts
        let (code, feeds_resp) = req_json(&app, "GET", "/v1/news/feeds", None).await;
        assert_eq!(code, StatusCode::OK);
        let feeds = feeds_resp["feeds"].as_array().unwrap();
        let ok_feed = feeds.iter().find(|f| f["url"] == "https://custom.example/rss.xml").unwrap();
        assert_eq!(ok_feed["status"], "ok");
        assert!(ok_feed["last_updated_ts"].as_str().is_some());
        assert_eq!(ok_feed["builtin"], false);

        let err_feed = feeds.iter().find(|f| f["url"] == "https://fail.example/rss.xml").unwrap();
        assert_eq!(err_feed["status"], "error");
        assert!(err_feed["last_updated_ts"].as_str().is_some());
        assert!(err_feed["last_error"].as_str().unwrap_or("").contains("503"));

        let disabled_starter = feeds.iter().find(|f| f["id"] == "hf-blog").unwrap();
        assert_eq!(disabled_starter["status"], "disabled");

        // 5. Verify persistence to disk
        let reloaded = OmogConfig::load(Some(&cfg_path)).unwrap();
        assert_eq!(reloaded.custom_news_feeds.len(), 2);
        assert_eq!(reloaded.news_feed_overrides.get("hf-blog"), Some(&false));
    }
}

#[cfg(test)]
mod storage_dir_autocreate_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    async fn call(app: &Router, method: &str, uri: &str, body: Option<&str>) -> (StatusCode, String) {
        let mut b = Request::builder().method(method).uri(uri);
        if body.is_some() {
            b = b.header("content-type", "application/json");
        }
        let req = b
            .body(body.map(|s| Body::from(s.to_string())).unwrap_or(Body::empty()))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    fn setup(tmp: &std::path::Path) -> (axum::Router, std::path::PathBuf) {
        let cfg_path = tmp.join("config.toml");
        let initial = OmogConfig {
            storage_layout: "two_tier".into(),
            archive_enabled: true,
            staging_dir: tmp.join("staging"),
            quarantine_dir: tmp.join("quarantine"),
            state_dir: tmp.join("state"),
            weights_library_dir: tmp.join("Models"),
            separate_tools_dir: false,
            tools_library_dir: tmp.join("AI-Tools"),
            separate_datasets_dir: false,
            datasets_library_dir: tmp.join("Datasets"),
            ..Default::default()
        };
        initial.save(Some(&cfg_path)).unwrap();
        let db = Database::open_in_memory().unwrap();
        let (tx, _) = broadcast::channel(16);
        let mut st = AppState::new(OmogConfig::load(Some(&cfg_path)).unwrap(), db, tx);
        st.config_path = Some(cfg_path.clone());
        (build_router(st), cfg_path)
    }

    #[tokio::test]
    async fn settings_save_creates_missing_datasets_tools_and_staging_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, cfg_path) = setup(tmp.path());
        let ds = tmp.path().join("new/deep/Datasets");
        let tools = tmp.path().join("new/AI-Tools");
        let staging = tmp.path().join("new/staging");
        assert!(!ds.exists() && !tools.exists() && !staging.exists());
        let body = serde_json::json!({
            "storage_layout": "two_tier",
            "archive_enabled": true,
            "separate_datasets_dir": true,
            "datasets_library_dir": ds.to_string_lossy(),
            "separate_tools_dir": true,
            "tools_library_dir": tools.to_string_lossy(),
            "staging_dir": staging.to_string_lossy(),
        });
        let (code, resp) = call(&app, "POST", "/v1/settings", Some(&body.to_string())).await;
        assert_eq!(code, StatusCode::OK, "{resp}");
        let v: serde_json::Value = serde_json::from_str(&resp).unwrap();
        assert_eq!(v["saved"], json!(true));
        let created: Vec<String> = v["created_dirs"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
        assert!(created.contains(&ds.display().to_string()), "{created:?}");
        assert!(ds.is_dir(), "datasets folder created");
        assert!(tools.is_dir(), "tools folder created");
        assert!(staging.is_dir(), "staging folder created");
        assert!(tmp.path().join("quarantine").is_dir());
        assert!(tmp.path().join("state").is_dir());
        assert!(tmp.path().join("Models").is_dir());
        let disk = OmogConfig::load(Some(&cfg_path)).unwrap();
        assert!(disk.separate_datasets_dir);
        assert_eq!(disk.datasets_library_dir, ds);
    }

    #[tokio::test]
    async fn settings_save_with_uncreatable_dir_fails_clearly_and_keeps_config() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, cfg_path) = setup(tmp.path());
        let blocker = tmp.path().join("blocker");
        std::fs::write(&blocker, b"i am a file").unwrap();
        let before_text = std::fs::read_to_string(&cfg_path).unwrap();
        let bad = blocker.join("Datasets");
        let body = serde_json::json!({
            "storage_layout": "two_tier",
            "archive_enabled": true,
            "separate_datasets_dir": true,
            "datasets_library_dir": bad.to_string_lossy(),
        });
        let (code, resp) = call(&app, "POST", "/v1/settings", Some(&body.to_string())).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{resp}");
        let v: serde_json::Value = serde_json::from_str(&resp).unwrap();
        let err = v["error"].as_str().unwrap();
        assert!(err.contains("Datasets folder"), "{err}");
        assert!(err.contains(&bad.display().to_string()), "{err}");
        assert!(err.contains("not saved"), "{err}");
        assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), before_text, "config.toml unchanged");
        let (_, got) = call(&app, "GET", "/v1/settings", None).await;
        let g: serde_json::Value = serde_json::from_str(&got).unwrap();
        assert_eq!(g["config"]["separate_datasets_dir"], json!(false), "in-memory config unchanged");
        assert!(blocker.is_file());

        // A regular file sitting exactly at the target path is rejected too.
        let file_target = tmp.path().join("afile");
        std::fs::write(&file_target, b"x").unwrap();
        let body = serde_json::json!({
            "separate_datasets_dir": true,
            "datasets_library_dir": file_target.to_string_lossy(),
        });
        let (code, resp) = call(&app, "POST", "/v1/settings", Some(&body.to_string())).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{resp}");
        assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), before_text);

        // Permission failure on a read-only parent (skipped when running as root).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro = tmp.path().join("readonly");
            std::fs::create_dir(&ro).unwrap();
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
            let probe = ro.join("probe");
            if std::fs::create_dir(&probe).is_err() {
                let target = ro.join("Datasets");
                let body = serde_json::json!({
                    "separate_datasets_dir": true,
                    "datasets_library_dir": target.to_string_lossy(),
                });
                let (code, resp) = call(&app, "POST", "/v1/settings", Some(&body.to_string())).await;
                assert_eq!(code, StatusCode::BAD_REQUEST, "{resp}");
                let v: serde_json::Value = serde_json::from_str(&resp).unwrap();
                let err = v["error"].as_str().unwrap().to_ascii_lowercase();
                assert!(err.contains("permission denied"), "{err}");
                assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), before_text);
            }
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[tokio::test]
    async fn settings_save_does_not_create_disabled_optional_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, _cfg_path) = setup(tmp.path());
        let tools = tmp.path().join("off-tools");
        let ds = tmp.path().join("off-datasets");
        let body = serde_json::json!({
            "storage_layout": "two_tier",
            "archive_enabled": true,
            "separate_tools_dir": false,
            "tools_library_dir": tools.to_string_lossy(),
            "separate_datasets_dir": false,
            "datasets_library_dir": ds.to_string_lossy(),
        });
        let (code, resp) = call(&app, "POST", "/v1/settings", Some(&body.to_string())).await;
        assert_eq!(code, StatusCode::OK, "{resp}");
        assert!(!tools.exists(), "disabled tools folder must not be created");
        assert!(!ds.exists(), "disabled datasets folder must not be created");

        // Staging-only mode: archive folders are inactive and must not be created.
        let models2 = tmp.path().join("staging-only-models");
        let ds2 = tmp.path().join("staging-only-datasets");
        let body = serde_json::json!({
            "storage_layout": "single_drive",
            "archive_enabled": false,
            "weights_library_dir": models2.to_string_lossy(),
            "separate_datasets_dir": true,
            "datasets_library_dir": ds2.to_string_lossy(),
        });
        let (code, resp) = call(&app, "POST", "/v1/settings", Some(&body.to_string())).await;
        assert_eq!(code, StatusCode::OK, "{resp}");
        assert!(!models2.exists(), "archive off: models folder not created");
        assert!(!ds2.exists(), "archive off: datasets folder not created");

        // Non-storage saves (e.g. appearance) never create storage folders.
        std::fs::remove_dir_all(tmp.path().join("staging")).ok();
        let (code, resp) = call(&app, "POST", "/v1/settings", Some(r#"{"show_news_ticker":false}"#)).await;
        assert_eq!(code, StatusCode::OK, "{resp}");
        assert!(!tmp.path().join("staging").exists());
    }
}

#[cfg(test)]
mod phase3_bugfix_tests {
    use super::*;
    use async_trait::async_trait;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    async fn call(app: &Router, method: &str, uri: &str, body: Option<&str>) -> (StatusCode, String) {
        let mut b = Request::builder().method(method).uri(uri);
        if body.is_some() {
            b = b.header("content-type", "application/json");
        }
        let req = b
            .body(body.map(|s| Body::from(s.to_string())).unwrap_or(Body::empty()))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    fn make_state(tmp: &std::path::Path) -> AppState {
        let cfg = OmogConfig {
            storage_layout: "two_tier".into(),
            archive_enabled: true,
            staging_dir: tmp.join("staging"),
            quarantine_dir: tmp.join("quarantine"),
            state_dir: tmp.join("state"),
            weights_library_dir: tmp.join("Models"),
            tools_library_dir: tmp.join("AI-Tools"),
            datasets_library_dir: tmp.join("Datasets"),
            vetting_enabled: true,
            give_back_enabled: true,
            ..Default::default()
        };
        let db = Database::open_in_memory().unwrap();
        let (tx, _) = broadcast::channel(32);
        AppState::new(cfg, db, tx)
    }

    #[tokio::test]
    async fn approve_github_tool_variant_with_https_magnet_uri_starts_http_transfer() {
        let tmp = tempfile::tempdir().unwrap();
        let st = make_state(tmp.path());
        let bundle = crate::adapters::CatalogBundle {
            item: crate::db::CatalogItem {
                id: "tool:demo-cli".into(),
                item_type: "tool".into(),
                slug: "demo-cli".into(),
                org: "demo".into(),
                name: "Demo CLI".into(),
                category: "cli".into(),
                repo_id: "demo/demo-cli".into(),
                version: "v1.0.0".into(),
                revision: "v1.0.0".into(),
                family: "tool".into(),
                platforms_json: "[]".into(),
                formats_json: "[]".into(),
                packages_json: "[]".into(),
                upstream_status: "active".into(),
                tags_json: "[]".into(),
                license: "MIT".into(),
                summary: "Test GitHub release tool".into(),
                source_adapter: "github_releases".into(),
                trust_source: "github_release".into(),
                badges_json: "[]".into(),
                release_ts: chrono::Utc::now().to_rfc3339(),
                min_vram_gb: 0.0,
                vetting_status: "vetted".into(),
                likes: 0,
                hf_likes: 0,
                trending_score: 0.0,
                seeders: 0,
            },
            variants: vec![crate::db::VariantRecord {
                id: "tool-demo-cli-v1.0.0".into(),
                item_id: "tool:demo-cli".into(),
                infohash_v1: None,
                infohash_v2: None,
                quant_label: Some("v1.0.0".into()),
                files_json: r#"["demo-cli.tar.gz"]"#.into(),
                size_bytes: 1024,
                est_vram_gb: 0.0,
                est_kv_gb_per_8k: 0.0,
                // Direct HTTPS URL stored in magnet_uri with empty webseeds_json (real GitHub tool shape)
                magnet_uri: "http://127.0.0.1:9/demo-cli.tar.gz".into(),
                magnet_v2_only: false,
                seeds: 0,
                leechers: 0,
                has_pickle: false,
                terms_gated: false,
                terms_accepted_at: None,
                trust_source: "github_release".into(),
                packing_version: None,
                webseeds_json: "[]".into(),
                badges_json: "[]".into(),
                trust_json: "{}".into(),
            }],
        };
        st.db.upsert_catalog_bundles(&[bundle]).unwrap();
        let app = build_router(st);

        let (code, q_body) = call(
            &app,
            "POST",
            "/v1/queue",
            Some(r#"{"variant_id":"tool-demo-cli-v1.0.0","agent_id":"test","reason":"install"}"#),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "enqueue failed: {q_body}");
        let req_id = serde_json::from_str::<serde_json::Value>(&q_body).unwrap()["req_id"]
            .as_str()
            .unwrap()
            .to_string();

        let (code, approve_body) = call(&app, "POST", &format!("/v1/queue/{req_id}/approve"), None).await;
        assert_eq!(code, StatusCode::OK, "expected 200 (not 422), got {code}: {approve_body}");
        let v: serde_json::Value = serde_json::from_str(&approve_body).unwrap();
        assert_eq!(v["transfer"]["stage"], "downloading");
        assert!(
            v["transfer"]["engine_id"]
                .as_str()
                .unwrap_or("")
                .starts_with("http:"),
            "expected http: engine_id, got {v}"
        );
    }

    #[tokio::test]
    async fn library_handler_defaults_to_all_vetting_statuses() {
        let tmp = tempfile::tempdir().unwrap();
        let st = make_state(tmp.path());
        for (id, status) in [("local:v1", "vetted"), ("local:u1", "unvetted")] {
            st.db
                .upsert_library_entry(&crate::db::LibraryEntry {
                    id: id.into(),
                    item_type: "model".into(),
                    category: "llm".into(),
                    dest_path: tmp.path().join(id).to_string_lossy().to_string(),
                    verified_sha256: String::new(),
                    header_check: "skipped".into(),
                    vetting_status: status.into(),
                    ready_for_json: "[]".into(),
                    seeding_active: false,
                    added_ts: chrono::Utc::now().to_rfc3339(),
                    size_bytes: 4096,
                    torrent_path: None,
                    magnet_uri: None,
                    quarantine_report: None,
                })
                .unwrap();
        }
        let app = build_router(st);

        let (code, body) = call(&app, "GET", "/v1/library", None).await;
        assert_eq!(code, StatusCode::OK);
        let arr = serde_json::from_str::<serde_json::Value>(&body).unwrap()["library"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(arr.len(), 2, "default GET /v1/library should return all items");

        let (code, body_v) = call(&app, "GET", "/v1/library?vetting=vetted", None).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body_v).unwrap()["library"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn library_seed_registers_seeding_transfer_in_swarm_and_stop_clears_it() {
        let tmp = tempfile::tempdir().unwrap();
        let st = make_state(tmp.path());
        let item_dir = tmp.path().join("Models/demo-seed");
        std::fs::create_dir_all(&item_dir).unwrap();
        let mut gguf = Vec::from(&b"GGUF"[..]);
        gguf.extend_from_slice(&3u32.to_le_bytes());
        gguf.extend_from_slice(&0u64.to_le_bytes());
        gguf.extend_from_slice(&0u64.to_le_bytes());
        std::fs::write(item_dir.join("model.gguf"), &gguf).unwrap();

        let lib_id = "local:Models/demo-seed";
        st.db
            .upsert_library_entry(&crate::db::LibraryEntry {
                id: lib_id.into(),
                item_type: "model".into(),
                category: "llm".into(),
                dest_path: item_dir.to_string_lossy().to_string(),
                verified_sha256: String::new(),
                header_check: "passed".into(),
                vetting_status: "unvetted".into(),
                ready_for_json: "[]".into(),
                seeding_active: false,
                added_ts: chrono::Utc::now().to_rfc3339(),
                size_bytes: gguf.len() as u64,
                torrent_path: None,
                magnet_uri: None,
                quarantine_report: None,
            })
            .unwrap();
        let app = build_router(st.clone());

        let (code, seed_body) = call(
            &app,
            "POST",
            "/v1/library/seed",
            Some(&format!(r#"{{"id":"{lib_id}"}}"#)),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "seed failed: {seed_body}");

        // Must appear in /v1/swarm as a seeding transfer
        let (code, swarm_body) = call(&app, "GET", "/v1/swarm?vetting=all", None).await;
        assert_eq!(code, StatusCode::OK);
        let transfers = serde_json::from_str::<serde_json::Value>(&swarm_body).unwrap()["transfers"]
            .as_array()
            .unwrap()
            .clone();
        let seed_tx = transfers
            .iter()
            .find(|t| t["id"] == format!("seed:{lib_id}"))
            .expect("seeding transfer must appear in /v1/swarm");
        assert_eq!(seed_tx["stage"], "seeding");
        assert!(seed_tx["engine_id"].as_str().is_some());

        // Polling must keep it seeding and never promote it
        sync_transfers_once(&st).await;
        let after_sync = st.db.get_transfer(&format!("seed:{lib_id}")).unwrap();
        assert_eq!(after_sync.stage, "seeding");

        // Stop seeding clears transfer record and sets seeding_active = false
        let (code, stop_body) = call(
            &app,
            "POST",
            "/v1/library/stop-seeding",
            Some(&format!(r#"{{"id":"{lib_id}"}}"#)),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "stop-seeding failed: {stop_body}");

        let (code, swarm_after) = call(&app, "GET", "/v1/swarm?vetting=all", None).await;
        assert_eq!(code, StatusCode::OK);
        let transfers_after = serde_json::from_str::<serde_json::Value>(&swarm_after).unwrap()["transfers"]
            .as_array()
            .unwrap()
            .clone();
        assert!(
            !transfers_after.iter().any(|t| t["id"] == format!("seed:{lib_id}")),
            "seeding transfer must be cleared after stop-seeding"
        );
        assert!(!st.db.get_library_entry(lib_id).unwrap().seeding_active);
    }

    struct SlowMagnetEngine;

    #[async_trait]
    impl crate::engine::TorrentEngine for SlowMagnetEngine {
        async fn add_magnet(
            &self,
            _magnet_uri: &str,
            _output_dir: PathBuf,
        ) -> Result<crate::engine::TransferSnapshot> {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            Err(OmogError::Engine("timed out".into()))
        }
        async fn pause(&self, _id: &str) -> Result<()> { Ok(()) }
        async fn resume(&self, _id: &str) -> Result<()> { Ok(()) }
        async fn remove(&self, _id: &str, _delete_files: bool) -> Result<()> { Ok(()) }
        async fn status(&self, id: &str) -> Result<crate::engine::TransferSnapshot> {
            Err(OmogError::NotFound(id.into()))
        }
        async fn list_transfers(&self) -> Result<Vec<crate::engine::TransferSnapshot>> {
            Ok(vec![])
        }
        async fn seed_local(
            &self,
            _req: crate::engine::SeedLocalRequest,
        ) -> Result<crate::engine::TransferSnapshot> {
            Err(OmogError::Engine("unused".into()))
        }
    }

    #[tokio::test]
    async fn approve_zero_seeder_magnet_returns_promptly_and_cancel_cleans_up() {
        let tmp = tempfile::tempdir().unwrap();
        let mut st = make_state(tmp.path());
        st.engine = Arc::new(SlowMagnetEngine);

        let bundle = crate::adapters::CatalogBundle {
            item: crate::db::CatalogItem {
                id: "model:dead-magnet".into(),
                item_type: "model".into(),
                slug: "dead-magnet".into(),
                org: "demo".into(),
                name: "Dead Magnet".into(),
                category: "llm".into(),
                repo_id: "demo/dead-magnet".into(),
                version: "v1".into(),
                revision: "main".into(),
                family: "gguf".into(),
                platforms_json: "[]".into(),
                formats_json: "[]".into(),
                packages_json: "[]".into(),
                upstream_status: "active".into(),
                tags_json: "[]".into(),
                license: "MIT".into(),
                summary: "0-seeder magnet".into(),
                source_adapter: "test".into(),
                trust_source: "test".into(),
                badges_json: "[]".into(),
                release_ts: chrono::Utc::now().to_rfc3339(),
                min_vram_gb: 2.0,
                vetting_status: "vetted".into(),
                likes: 0,
                hf_likes: 0,
                trending_score: 0.0,
                seeders: 0,
            },
            variants: vec![crate::db::VariantRecord {
                id: "var-dead-magnet".into(),
                item_id: "model:dead-magnet".into(),
                infohash_v1: Some("0123456789abcdef0123456789abcdef01234567".into()),
                infohash_v2: None,
                quant_label: Some("Q4".into()),
                files_json: "[]".into(),
                size_bytes: 2048,
                est_vram_gb: 1.0,
                est_kv_gb_per_8k: 0.5,
                magnet_uri: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=dead".into(),
                magnet_v2_only: false,
                seeds: 0,
                leechers: 0,
                has_pickle: false,
                terms_gated: false,
                terms_accepted_at: None,
                trust_source: "test".into(),
                packing_version: None,
                webseeds_json: "[]".into(),
                badges_json: "[]".into(),
                trust_json: "{}".into(),
            }],
        };
        st.db.upsert_catalog_bundles(&[bundle]).unwrap();
        let app = build_router(st.clone());

        let (code, q_body) = call(
            &app,
            "POST",
            "/v1/queue",
            Some(r#"{"variant_id":"var-dead-magnet","agent_id":"test","reason":"pull"}"#),
        )
        .await;
        assert_eq!(code, StatusCode::OK);
        let req_id = serde_json::from_str::<serde_json::Value>(&q_body).unwrap()["req_id"]
            .as_str()
            .unwrap()
            .to_string();

        let started = std::time::Instant::now();
        let (code, approve_body) = call(&app, "POST", &format!("/v1/queue/{req_id}/approve"), None).await;
        assert_eq!(code, StatusCode::OK, "approve failed: {approve_body}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "approve hung on 0-seeder magnet: {:?}",
            started.elapsed()
        );
        let v: serde_json::Value = serde_json::from_str(&approve_body).unwrap();
        let tid = v["transfer"]["id"].as_str().unwrap().to_string();
        let staging_dir = PathBuf::from(v["transfer"]["staging_path"].as_str().unwrap());
        assert!(staging_dir.exists());

        // Cancel must abort background resolution and remove the empty staging dir
        let (code, _) = call(&app, "POST", &format!("/v1/transfers/{tid}/cancel"), None).await;
        assert_eq!(code, StatusCode::OK);
        assert!(!staging_dir.exists(), "empty staging dir leaked after cancel");
        assert!(st.pending_magnets.lock().await.is_empty());
    }

    #[tokio::test]
    async fn swarm_default_vetted_view_still_surfaces_quarantined_transfers() {
        let tmp = tempfile::tempdir().unwrap();
        let st = make_state(tmp.path());
        st.db
            .upsert_transfer(&crate::db::TransferRecord {
                id: "tx-quar".into(),
                variant_id: "var-evil".into(),
                stage: "quarantined".into(),
                target_tier: "archive".into(),
                progress_bytes: 100,
                total_bytes: 100,
                uploaded_bytes_total: 0,
                ratio: 0.0,
                seed_rule_id: None,
                vetting_status: "quarantined".into(),
                updated_ts: chrono::Utc::now().to_rfc3339(),
                engine_id: None,
                staging_path: None,
                download_speed_bps: 0,
                upload_speed_bps: 0,
                peers: 0,
                error_msg: Some("pickle opcode".into()),
                quarantine_report: None,
            })
            .unwrap();
        let app = build_router(st);

        let (code, body) = call(&app, "GET", "/v1/swarm", None).await;
        assert_eq!(code, StatusCode::OK);
        let transfers = serde_json::from_str::<serde_json::Value>(&body).unwrap()["transfers"]
            .as_array()
            .unwrap()
            .clone();
        assert!(
            transfers.iter().any(|t| t["id"] == "tx-quar"),
            "default /v1/swarm must surface quarantined transfers: {body}"
        );
    }

    #[tokio::test]
    async fn daemon_restart_endpoint_triggers_graceful_shutdown_signal() {
        let tmp = tempfile::tempdir().unwrap();
        let mut st = make_state(tmp.path());
        let (tx, mut rx) = tokio::sync::watch::channel("");
        st.shutdown_trigger = Some(Arc::new(tx));
        let app = build_router(st);
        let req = Request::builder()
            .method("POST")
            .uri("/v1/daemon/restart")
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["restarting"], true);
        assert_eq!(body["active_transfers"], 0);
        let fired = tokio::time::timeout(std::time::Duration::from_secs(2), rx.changed())
            .await
            .expect("shutdown signal should fire promptly");
        assert!(fired.is_ok());
        assert_eq!(*rx.borrow(), "UI restart request");
    }

}

#[cfg(test)]
mod about_avatar_tests {
    use super::*;
    use crate::adapters::seed_offline_catalog;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn app() -> Router {
        let db = Database::open_in_memory().unwrap();
        seed_offline_catalog(&db).unwrap();
        let (tx, _) = broadcast::channel(16);
        build_router(AppState::new(OmogConfig::default(), db, tx))
    }

    async fn text(app: Router, uri: &str) -> String {
        let resp = app
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        String::from_utf8(
            axum::body::to_bytes(resp.into_body(), 1 << 22)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn about_avatars_are_served_as_embedded_webp() {
        let app = app();
        for name in ["gigi", "daedalus", "davinci", "hephaestus", "mimir", "mick"] {
            let uri = format!("/assets/avatars/{name}.webp");
            let resp = app
                .clone()
                .oneshot(Request::builder().uri(&uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "{uri}");
            assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/webp", "{uri}");
            assert_eq!(
                resp.headers()[header::CACHE_CONTROL],
                "public, max-age=86400",
                "{uri}"
            );
            let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
            assert!(bytes.len() > 12, "{uri} empty");
            assert_eq!(&bytes[0..4], b"RIFF", "{uri} not RIFF");
            assert_eq!(&bytes[8..12], b"WEBP", "{uri} not WEBP");
        }
    }

    #[tokio::test]
    async fn about_modal_shows_final_beta_copy() {
        let html = text(app(), "/").await;
        assert!(html.contains(">Omog v0.1.3-beta · by <a href=\"https://jmdco.design/\" target=\"_blank\" rel=\"noopener\">JMDCO</a></p>"));
        assert!(!html.contains("clean-room Rust</p>"));
        assert!(!html.contains("Omarchy Live Theme"));
        assert!(html.contains("A one-stop-shop for the sovereign AI movement."));
        assert!(html.contains("License: <a href=\"https://github.com/the-shop/mitnc\" target=\"_blank\" rel=\"noopener\">MITNC-1.1 (MIT + No Capture)</a>"));
        assert!(html.contains("<a class=\"btn\" href=\"https://github.com/the-shop/mitnc\" target=\"_blank\" rel=\"noopener\">License</a>"));
        assert!(html.contains("© 2026 JMDCO"));
        for url in [
            "https://github.com/JMDCO/omog\"",
            "https://github.com/JMDCO/omog/blob/main/README.md",
            "https://github.com/JMDCO/omog/blob/main/ROADMAP.md",
            "https://github.com/JMDCO/omog/blob/main/CONTRIBUTING.md",
            "https://github.com/JMDCO/omog/blob/main/CLA.md",
        ] {
            assert!(html.contains(url), "missing {url}");
        }
        assert!(!html.contains("about-monogram"));
        assert!(html.contains("src=\"/assets/avatars/mick.webp\" width=\"48\" height=\"48\" alt=\"Mick Jay\""));
        for name in ["gigi", "daedalus", "davinci", "hephaestus", "mimir", "mick"] {
            assert!(html.contains(&format!("/assets/avatars/{name}.webp")));
        }
        let js = text(app(), "/assets/app.js").await;
        assert!(!js.contains("clean-room Rust"));
    }

    #[tokio::test]
    async fn status_returns_live_widget_counts_and_settings_persists_widget_order() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        let cfg = OmogConfig {
            staging_dir: dir.path().join("staging"),
            quarantine_dir: dir.path().join("quarantine"),
            state_dir: dir.path().join("state"),
            weights_library_dir: dir.path().join("library/models"),
            tools_library_dir: dir.path().join("library/tools"),
            datasets_library_dir: dir.path().join("library/datasets"),
            ..Default::default()
        };
        cfg.save(Some(&cfg_path)).unwrap();
        let db = Database::open(&dir.path().join("omog.db")).unwrap();
        seed_offline_catalog(&db).unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        for (id, kind, status, size) in [
            ("m1", "model", "vetted", 1024u64),
            ("m2", "model", "unvetted", 2048u64),
            ("d1", "dataset", "vetted", 4096u64),
            ("t1", "tool", "vetted", 512u64),
        ] {
            db.upsert_library_entry(&crate::db::LibraryEntry {
                id: id.into(),
                item_type: kind.into(),
                category: "general".into(),
                dest_path: dir.path().join(id).display().to_string(),
                verified_sha256: "abc".into(),
                header_check: "ok".into(),
                vetting_status: status.into(),
                ready_for_json: "[]".into(),
                seeding_active: false,
                added_ts: now.clone(),
                size_bytes: size,
                torrent_path: None,
                magnet_uri: None,
                quarantine_report: None,
            })
            .unwrap();
        }
        let first_item = db.search_catalog_filtered(None, None, Some("all")).unwrap().into_iter().next().unwrap();
        let first_variant = db.inspect_item(&first_item.item.id).unwrap().variants.into_iter().next().unwrap();
        db.stage_queue_request("mimir", &first_variant.id, "test widget count", cfg.rig_vram_gb, false)
            .unwrap();

        let (tx, _) = broadcast::channel(32);
        let mut state = AppState::new(cfg, db, tx); state.config_path = Some(cfg_path.clone());
        let router = build_router(state);

        // Check /v1/status returns real counts for all widget metrics
        let resp = router
            .clone()
            .oneshot(Request::builder().uri("/v1/status").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap(),
        )
        .unwrap();
        assert_eq!(body["library_count"], 4);
        assert_eq!(body["models_count"], 2);
        assert_eq!(body["datasets_count"], 1);
        assert_eq!(body["tools_count"], 1);
        assert_eq!(body["vetted_count"], 3);
        assert_eq!(body["unvetted_count"], 1);
        assert_eq!(body["agent_queue_pending"], 1);
        assert_eq!(body["agent_queue_auto_approve"], false);
        assert_eq!(body["quarantine_count"], 0);
        assert_eq!(body["download_speed_bps"], 0);
        assert_eq!(body["upload_speed_bps"], 0);
        assert!(body["version"].as_str().is_some());

        // POST /v1/settings saves custom order for both dashboard_vitals and footer_widgets
        let payload = serde_json::json!({
            "dashboard_vitals": ["models_count", "agent_queue", "download_speed", "upload_speed"],
            "footer_widgets": ["version_update", "quarantine_count", "tools_count"]
        });
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/settings")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let saved: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap(),
        )
        .unwrap();
        assert_eq!(
            saved["dashboard_vitals"],
            serde_json::json!(["models_count", "agent_queue", "download_speed", "upload_speed"])
        );
        assert_eq!(
            saved["footer_widgets"],
            serde_json::json!(["version_update", "quarantine_count", "tools_count"])
        );
        assert_eq!(saved["available_widgets"].as_array().unwrap().len(), 18);

        // Reload from disk to verify persistence and exact order
        let reloaded = OmogConfig::load(Some(&cfg_path)).unwrap();
        assert_eq!(
            reloaded.dashboard_vitals,
            vec!["models_count", "agent_queue", "download_speed", "upload_speed"]
        );
        assert_eq!(
            reloaded.footer_widgets,
            vec!["version_update", "quarantine_count", "tools_count"]
        );

        // Reject invalid footer widget id
        let bad = serde_json::json!({ "footer_widgets": ["invalid_widget"] });
        let resp = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/settings")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(bad.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

}
