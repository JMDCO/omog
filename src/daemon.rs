use crate::adapters::sync_live_adapters;
use crate::config::{OmogConfig, validate_vetting_override};
use crate::db::{Database, SeedRule};
use crate::error::{OmogError, Result};
use crate::mcp::{JsonRpcRequest, handle_rpc};
use crate::theme::{ThemePalette, spawn_theme_watcher};
use crate::web::{ICON_SVG, INDEX_HTML, TOKENS_CSS, WORDMARK_SVG};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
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
        .route("/v1/theme.css", get(theme_css_handler))
        .route("/theme/omarchy-live.css", get(theme_live_css_handler))
        .route("/v1/health", get(health_handler))
        .route("/v1/drops", get(drops_handler))
        .route("/v1/inspect/{*id}", get(inspect_handler))
        .route("/v1/swarm", get(swarm_handler))
        .route("/v1/library", get(library_handler))
        .route("/v1/quarantine/{id}", get(get_quarantine_handler))
        .route("/v1/quarantine/{id}", delete(delete_quarantine_handler))
        .route("/v1/seed-rules", post(update_seed_rules_handler))
        .route("/v1/setup", get(get_setup_handler).post(post_setup_handler))
        .route("/v1/settings/vetting", post(post_vetting_handler))
        .route("/v1/sync", post(sync_handler))
        .route("/v1/queue", get(queue_handler))
        .route("/v1/queue/{id}/approve", post(approve_queue_handler))
        .route("/v1/queue/{id}/reject", post(reject_queue_handler))
        .route("/v1/events", get(events_handler))
        .route("/mcp", post(mcp_http_handler))
        .with_state(state)
}

async fn index_handler() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn wordmark_handler() -> Response {
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static("image/svg+xml"))],
        WORDMARK_SVG,
    )
        .into_response()
}

async fn icon_handler() -> Response {
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static("image/svg+xml"))],
        ICON_SVG,
    )
        .into_response()
}

async fn tokens_css_handler() -> Response {
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static("text/css; charset=utf-8"))],
        TOKENS_CSS,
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
    let mode = q.mode.as_deref().unwrap_or(&cfg.default_theme_mode);
    let palette = ThemePalette::load_for_mode(mode, &cfg.omarchy_theme_dir);
    css_no_store(palette.to_css())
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
    match st
        .db
        .search_catalog_filtered(kind, q.q.as_deref(), q.vetting.as_deref())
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
        st.db.list_transfers_filtered(q.vetting.as_deref()),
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
        .list_library_filtered(q.item_type.as_deref(), q.vetting.as_deref())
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

pub async fn serve_daemon(cfg: OmogConfig, db: Database) -> Result<()> {
    cfg.validate()?;
    let (events_tx, _) = broadcast::channel(128);
    let _watcher = spawn_theme_watcher(cfg.omarchy_theme_dir.clone(), events_tx.clone());
    let bind_addrs = cfg.bind_addrs.clone();
    let state = AppState {
        cfg: Arc::new(RwLock::new(cfg)),
        db,
        events_tx,
    };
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
        build_router(AppState {
            cfg: Arc::new(RwLock::new(OmogConfig::default())),
            db,
            events_tx: tx,
        })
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
        let app = build_router(AppState {
            cfg: Arc::new(RwLock::new(OmogConfig::default())),
            db,
            events_tx: tx,
        });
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

        // The served page renders the hint with custom CSS (no Tailwind).
        let page = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let html = String::from_utf8(axum::body::to_bytes(page.into_body(), 1 << 22).await.unwrap().to_vec()).unwrap();
        assert!(html.contains("it.match_reason"));
        assert!(html.contains(".match-hint"));
    }
}
