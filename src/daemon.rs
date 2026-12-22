use crate::adapters::sync_live_adapters;
use crate::config::{OmogConfig, validate_vetting_override};
use crate::db::{Database, SeedRule};
use crate::error::{OmogError, Result};
use crate::mcp::{JsonRpcRequest, handle_rpc};
use crate::theme::{ThemePalette, spawn_theme_watcher};
use crate::web::{APP_CSS, APP_JS, ICON_SVG, INDEX_HTML, TOKENS_CSS, WORDMARK_SVG};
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
    /// Single-flight lock for POST /v1/library/rescan so concurrent clicks never stack scans.
    pub library_rescan_lock: Arc<tokio::sync::Mutex<()>>,
    /// GitHub AI tools discovery client (injectable for offline tests).
    pub tools_client: Arc<dyn crate::adapters::github_tools::RepoSearchClient>,
    /// Single-flight lock for tools discovery.
    pub tools_refresh_lock: Arc<tokio::sync::Mutex<()>>,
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
            library_rescan_lock: Arc::new(tokio::sync::Mutex::new(())),
            tools_client: Arc::new(crate::adapters::github_tools::HttpRepoSearchClient::new()),
            tools_refresh_lock: Arc::new(tokio::sync::Mutex::new(())),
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
        .route("/v1/theme.css", get(theme_css_handler))
        .route("/theme/omarchy-live.css", get(theme_live_css_handler))
        .route("/v1/health", get(health_handler))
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
        .route("/v1/queue/{id}/approve", post(approve_queue_handler))
        .route("/v1/queue/{id}/reject", post(reject_queue_handler))
        .route("/v1/themes", get(themes_handler))
        .route("/v1/settings", get(get_settings_handler).post(post_settings_handler))
        .route("/v1/news", get(news_handler))
        .route("/v1/news/ticker", get(news_ticker_handler))
        .route("/v1/news/refresh", post(news_refresh_handler))
        .route("/v1/news/feeds", get(news_feeds_handler))
        .route("/v1/news/{id}/read", post(news_read_handler))
        .route("/v1/news/{id}/pull", post(news_pull_handler))
        .route("/v1/tools/refresh", post(tools_refresh_handler))
        .route("/v1/tools/discover", post(tools_refresh_handler))
        .route("/v1/library/seed", post(library_seed_body_handler))
        .route("/v1/library/stop-seeding", post(library_stop_seeding_body_handler))
        .route("/v1/library/rescan", post(library_rescan_handler))
        .route("/v1/library/{id}/seed", post(library_seed_handler))
        .route("/v1/library/{id}/stop-seeding", post(library_stop_seeding_handler))
        .route("/v1/events", get(events_handler))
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

async fn health_handler(State(st): State<AppState>) -> Response {
    let cfg = st.cfg.read().expect("cfg lock");
    Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "storage_layout": cfg.storage_layout,
        "vetting_enabled": cfg.vetting_enabled,
        "give_back_enabled": cfg.give_back_enabled,
        "setup_completed": cfg.setup_completed
    }))
    .into_response()
}

async fn drops_handler(State(st): State<AppState>, Query(q): Query<DropsQuery>) -> Response {
    let kind = q.item_type.as_deref().or(q.asset_type.as_deref());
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
    match st
        .db
        .list_library_filtered(
            q.item_type.as_deref(),
            Some(crate::db::normalize_vetting_filter(q.vetting.as_deref())),
        )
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
    let _ = st.events_tx.send("seed_rules:updated".into());
    Json(rule).into_response()
}

async fn get_setup_handler(State(st): State<AppState>) -> Response {
    let cfg = st.cfg.read().expect("cfg lock");
    let detected = cfg.detect_environment();
    Json(json!({
        "config": &*cfg,
        "detected": detected
    }))
    .into_response()
}

async fn post_setup_handler(
    State(st): State<AppState>,
    Json(body): Json<SetupBody>,
) -> Response {
    if let Err(e) = validate_vetting_override(body.vetting_enabled, body.confirm_disable_vetting.as_deref()) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": e.to_string() }))).into_response();
    }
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
    let cfg = st.cfg.read().expect("cfg lock");
    Json(json!({ "saved": true, "config": &*cfg })).into_response()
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
    let _ = st.events_tx.send(format!("vetting:{}", body.vetting_enabled));
    Json(json!({
        "vetting_enabled": body.vetting_enabled,
        "unvetted_tagging_active": !body.vetting_enabled
    }))
    .into_response()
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

async fn approve_queue_handler(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match st.db.set_queue_status(&id, "approved") {
        Ok(item) => {
            let _ = st.events_tx.send(format!("queue:approved:{id}"));
            Json(item).into_response()
        }
        Err(OmogError::NotFound(m)) => (StatusCode::NOT_FOUND, m).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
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
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn mcp_http_handler(State(st): State<AppState>, Json(req): Json<JsonRpcRequest>) -> Response {
    let cfg = st.cfg.read().expect("cfg lock").clone();
    match handle_rpc(req, &cfg, &st.db) {
        Some(resp) => Json(resp).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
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

pub async fn serve_daemon(cfg: OmogConfig, db: Database, config_path: PathBuf) -> Result<()> {
    cfg.validate()?;
    let (events_tx, _) = broadcast::channel(128);
    let _watcher = spawn_theme_watcher(cfg.omarchy_theme_dir.clone(), events_tx.clone());
    let bind_addrs = cfg.bind_addrs.clone();
    let mut state = AppState::new(cfg, db, events_tx);
    state.config_path = Some(config_path);
    let router = build_router(state);

    let mut handles = Vec::new();
    for raw in bind_addrs {
        let addr: SocketAddr = raw
            .parse()
            .map_err(|e| OmogError::InvalidConfig(format!("invalid bind addr '{raw}': {e}")))?;
        let listener = bind_listener_freebind(addr)?;
        let app = router.clone();
        tracing::info!("Omog daemon listening on http://{addr}");
        handles.push(tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        }));
    }
    for h in handles {
        let _ = h.await;
    }
    Ok(())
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
        "dashboard_vitals": cfg.dashboard_vitals,
        "available_vitals": crate::config::VITALS_WIDGETS,
        "vetting_enabled": cfg.vetting_enabled,
        "give_back_enabled": cfg.give_back_enabled,
        "default_vetting_filter": crate::db::DEFAULT_VETTING_FILTER,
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
    dashboard_vitals: Option<Vec<String>>,
    #[serde(default)]
    vetting_enabled: Option<bool>,
    #[serde(default)]
    confirm_disable_vetting: Option<String>,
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
    let mut theme_updated = false;
    let mut policy_changed = false;
    {
        let mut cfg = st.cfg.write().expect("cfg lock");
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
        if let Some(v) = vitals {
            cfg.dashboard_vitals = v;
        }
        if let Some(v) = body.vetting_enabled {
            cfg.vetting_enabled = v;
        }
    }
    let persist_error = persist_config(&st);
    if theme_updated {
        let _ = st.events_tx.send(theme_changed_payload(&st, "settings"));
        let _ = st.events_tx.send("theme:changed".into());
    }
    if policy_changed
        && let Ok(mut guard) = st.news_last_refresh.lock()
    {
        *guard = None;
    }
    let _ = st.events_tx.send(
        json!({ "event": "settings.changed", "policy_changed": policy_changed }).to_string(),
    );
    let cfg = st.cfg.read().expect("cfg lock").clone();
    let mut out = settings_json(&cfg);
    out["saved"] = json!(persist_error.is_none() && st.config_path.is_some());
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

async fn news_ticker_handler(State(st): State<AppState>) -> Response {
    let (policy_enabled, show) = {
        let cfg = st.cfg.read().expect("cfg lock");
        (cfg.news_policy_enabled, cfg.show_news_ticker)
    };
    if !show {
        return Json(json!({ "enabled": false, "items": [], "policy_enabled": policy_enabled })).into_response();
    }
    let kinds = crate::news::resolve_kinds(Some("all"), policy_enabled).unwrap_or_default();
    match st.db.news_ticker(&kinds, 5) {
        Ok(items) => Json(json!({ "enabled": true, "items": items, "policy_enabled": policy_enabled })).into_response(),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn news_refresh_handler(State(st): State<AppState>) -> Response {
    let policy_enabled = st.cfg.read().expect("cfg lock").news_policy_enabled;
    if st.news_cooldown_secs > 0
        && let Ok(guard) = st.news_last_refresh.lock()
        && let Some(last) = *guard
    {
        let elapsed = last.elapsed().as_secs();
        if elapsed < st.news_cooldown_secs {
            let rem = st.news_cooldown_secs - elapsed;
            let feeds = crate::news::starter_feeds();
            let skipped = feeds.len().saturating_sub(crate::news::feeds_to_poll(&feeds, policy_enabled).len());
            return Json(json!({
                "policy_enabled": policy_enabled,
                "feeds": [],
                "policy_feeds_skipped": skipped,
                "cached": true,
                "cooldown_remaining_secs": rem,
                "items_added": 0,
                "status": "cached · cooldown",
            }))
            .into_response();
        }
    }
    let poller = crate::news::NewsPoller::with_starter_feeds(st.news_fetcher.clone());
    match poller.refresh(&st.db, policy_enabled).await {
        Ok(report) => {
            if let Ok(mut guard) = st.news_last_refresh.lock() {
                *guard = Some(std::time::Instant::now());
            }
            let items_added: usize = report.feeds.iter().map(|f| f.items).sum();
            let _ = st.events_tx.send("news:refreshed".into());
            let mut v = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
            v["cached"] = json!(false);
            v["cooldown_remaining_secs"] = json!(0);
            v["items_added"] = json!(items_added);
            Json(v).into_response()
        }
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn news_read_handler(State(st): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
    let policy_enabled = st.cfg.read().expect("cfg lock").news_policy_enabled;
    if let Ok(item) = st.db.get_news_item(&id)
        && item.kind == "policy"
        && !policy_enabled
    {
        return json_error(StatusCode::NOT_FOUND, format!("news item '{id}'"));
    }
    match st.db.mark_news_read(&id) {
        Ok(item) => Json(json!({ "item": item })).into_response(),
        Err(OmogError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn news_feeds_handler(State(st): State<AppState>) -> Response {
    let policy_enabled = st.cfg.read().expect("cfg lock").news_policy_enabled;
    let feeds = crate::news::starter_feeds();
    let polled = crate::news::feeds_to_poll(&feeds, policy_enabled);
    Json(json!({
        "feeds": feeds,
        "policy_enabled": policy_enabled,
        "polled_feed_ids": polled.iter().map(|f| f.id.clone()).collect::<Vec<_>>(),
    }))
    .into_response()
}

async fn library_seed_handler(State(st): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
    let cfg = st.cfg.read().expect("cfg lock").clone();
    match crate::vetting::seed_library_item(&cfg, &st.db, st.engine.as_ref(), &id).await {
        Ok(outcome) => {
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
            "scanned": 0,
            "present": 0,
            "missing": 0,
            "total_bytes": 0,
            "status": "rescan already in flight",
        }))
        .into_response();
    };
    let entries = match st.db.list_library(None) {
        Ok(list) => list,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let scan = tokio::task::spawn_blocking(move || {
        let mut present = 0usize;
        let mut missing = 0usize;
        let mut total_bytes = 0u64;
        for entry in &entries {
            match std::fs::metadata(&entry.dest_path) {
                Ok(meta) => {
                    present += 1;
                    total_bytes = total_bytes.saturating_add(meta.len());
                    let _ = meta.modified();
                }
                Err(_) => {
                    missing += 1;
                }
            }
        }
        (entries.len(), present, missing, total_bytes)
    })
    .await;
    match scan {
        Ok((scanned, present, missing, total_bytes)) => {
            let _ = st.events_tx.send("library:rescanned".into());
            Json(json!({
                "deduped": false,
                "in_flight": false,
                "scanned": scanned,
                "present": present,
                "missing": missing,
                "total_bytes": total_bytes,
                "status": "ok",
            }))
            .into_response()
        }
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
    match st.db.stage_queue_request(&agent, &variant_id, &reason, rig_vram, false) {
        Ok(item) => {
            let _ = st.events_tx.send(format!("queue:staged:{}", item.req_id));
            Json(item).into_response()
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
async fn news_pull_handler(State(st): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
    let rig = st.cfg.read().expect("cfg lock").rig_vram_gb;
    match crate::news_pull::pull_from_news(&st.db, &id, rig) {
        Ok(res) => {
            if res.action == "queued" {
                let _ = st.events_tx.send("queue:staged:news".into());
            }
            Json(res).into_response()
        }
        Err(OmogError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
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

        // ticker: top items, breaking first, no policy
        let (_, body) = call(&app, "GET", "/v1/news/ticker", None).await;
        let v = j(&body);
        assert_eq!(v["enabled"], true);
        let t = ids(&v);
        assert_eq!(t[0], "t1");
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
        assert_eq!(feeds.len(), 28);
        let count = |k: crate::news::NewsKind| feeds.iter().filter(|f| f.kind == k).count();
        assert_eq!(count(crate::news::NewsKind::Models), 7);
        assert_eq!(count(crate::news::NewsKind::Tools), 8);
        assert_eq!(count(crate::news::NewsKind::Datasets), 5);
        assert_eq!(count(crate::news::NewsKind::Policy), 8);
        assert!(feeds.iter().filter(|f| f.kind == crate::news::NewsKind::Policy).all(|f| !f.enabled || !f.enabled));
        let polled = crate::news::feeds_to_poll(&feeds, false);
        assert!(polled.iter().all(|f| f.kind != crate::news::NewsKind::Policy));
        assert_eq!(polled.len(), 20);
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
            .list_news(&crate::db::NewsQuery { q: None, kinds: vec!["policy".into()], limit: 50, breaking_only: false })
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
        assert!(policy_urls.iter().all(|u| reqs.contains(u)));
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
        assert_eq!(j(&body)["feeds"].as_array().unwrap().len(), 28);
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
        assert!(html.contains("02 Dashboard &amp; Vitals"));
        assert!(html.contains("08 Keybinds"));
        assert!(html.contains("id=\"about-backdrop\""));
        assert!(html.contains("id=\"inspect-backdrop\""));
        assert!(html.contains("id=\"news-backdrop\""));
        assert!(html.contains("id=\"keybinds-backdrop\""));
        assert!(html.contains("<kbd>?</kbd> keys"));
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
        assert!(html.contains("id=\"news-pull\" type=\"button\" title="));
        assert!(html.contains("id=\"news-inspect\""));
        assert!(html.contains("id=\"news-read\""));
        assert!(html.contains("id=\"tick-open-news\""));
        assert!(html.contains("id=\"traffic-filter-status\""));
        assert!(html.contains("id=\"library-seeding-only\""));
        assert!(js.contains("/pull\", { method: \"POST\" }"));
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
}


