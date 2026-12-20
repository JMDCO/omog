use crate::config::OmogConfig;
use crate::db::Database;
use crate::doctor::run_doctor;
use crate::error::{OmogError, Result};
use crate::mcp::{JsonRpcRequest, handle_rpc};
use crate::theme::ThemePalette;
use crate::web::INDEX_HTML;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::Stream;
use serde::Deserialize;
use serde_json::{Value, json};
use socket2::{Domain, Protocol, Socket, Type};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<OmogConfig>,
    pub db: Database,
    pub events_tx: broadcast::Sender<String>,
}

#[derive(Debug, Deserialize)]
pub struct FilterQuery {
    pub asset_type: Option<String>,
    pub q: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ThemeQuery {
    pub mode: Option<String>,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index_handler))
        .route("/v1/health", get(health_handler))
        .route("/v1/theme", get(theme_json_handler))
        .route("/v1/theme.css", get(theme_css_handler))
        .route("/v1/drops", get(drops_handler))
        .route("/v1/inspect/{*id}", get(inspect_handler))
        .route("/v1/swarm", get(swarm_handler))
        .route("/v1/library", get(library_handler))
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

async fn health_handler(State(st): State<AppState>) -> Json<Value> {
    let doc = run_doctor(&st.cfg);
    Json(json!({ "status": "ok", "version": env!("CARGO_PKG_VERSION"), "doctor": doc }))
}

async fn theme_json_handler(State(st): State<AppState>, Query(q): Query<ThemeQuery>) -> Json<ThemePalette> {
    let mode = q.mode.as_deref().unwrap_or(&st.cfg.default_theme_mode);
    Json(ThemePalette::load_for_mode(mode, &st.cfg.omarchy_theme_dir))
}

async fn theme_css_handler(State(st): State<AppState>, Query(q): Query<ThemeQuery>) -> Response {
    let mode = q.mode.as_deref().unwrap_or(&st.cfg.default_theme_mode);
    let palette = ThemePalette::load_for_mode(mode, &st.cfg.omarchy_theme_dir);
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        palette.to_css(),
    )
        .into_response()
}

async fn drops_handler(State(st): State<AppState>, Query(q): Query<FilterQuery>) -> Response {
    match st.db.list_catalog(q.asset_type.as_deref(), q.q.as_deref()) {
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

async fn swarm_handler(State(st): State<AppState>) -> Response {
    match (st.db.list_transfers(), st.db.list_seed_rules()) {
        (Ok(transfers), Ok(seed_rules)) => Json(json!({ "transfers": transfers, "seed_rules": seed_rules })).into_response(),
        (Err(e), _) | (_, Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn library_handler(State(st): State<AppState>, Query(q): Query<FilterQuery>) -> Response {
    match st.db.list_library(q.asset_type.as_deref()) {
        Ok(library) => Json(json!({ "library": library })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn queue_handler(State(st): State<AppState>) -> Response {
    match st.db.list_queue() {
        Ok(queue) => Json(json!({ "queue": queue })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn approve_queue_handler(State(st): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
    match st.db.set_queue_status(&id, "approved") {
        Ok(item) => {
            let _ = st.events_tx.send(format!("queue:approved:{id}"));
            Json(item).into_response()
        }
        Err(OmogError::NotFound(m)) => (StatusCode::NOT_FOUND, m).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn reject_queue_handler(State(st): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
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
    match handle_rpc(req, &st.cfg, &st.db) {
        Some(resp) => Json(resp).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// Bind a TCP listener with IP_FREEBIND on Linux so Tailscale IPs do not fail on boot race.
pub fn bind_listener_freebind(addr: SocketAddr) -> Result<TcpListener> {
    if addr.ip().is_unspecified() {
        return Err(OmogError::Config(format!("refusing unspecified bind address {addr}")));
    }
    let domain = if addr.is_ipv4() { Domain::IPV4 } else { Domain::IPV6 };
    let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_reuse_address(true)?;
    #[cfg(target_os = "linux")]
    {
        if !addr.ip().is_loopback() {
            socket.set_freebind_v4(true)?;
        }
    }
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(128)?;
    let std_listener: std::net::TcpListener = socket.into();
    Ok(TcpListener::from_std(std_listener)?)
}

pub async fn serve_daemon(cfg: OmogConfig, db: Database) -> Result<()> {
    let addrs = cfg.parsed_bind_addrs()?;
    let (events_tx, _) = broadcast::channel(64);
    let state = AppState {
        cfg: Arc::new(cfg),
        db,
        events_tx,
    };
    let mut handles = Vec::new();
    for addr in addrs {
        let listener = bind_listener_freebind(addr)?;
        tracing::info!("omog daemon listening on http://{addr}");
        let app = build_router(state.clone());
        handles.push(tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                tracing::error!("server error on {addr}: {e}");
            }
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

    #[tokio::test]
    async fn web_ui_and_api_routes_work_offline() {
        let db = Database::open_in_memory().unwrap();
        seed_offline_catalog(&db).unwrap();
        let (tx, _) = broadcast::channel(16);
        let app = build_router(AppState {
            cfg: Arc::new(OmogConfig::default()),
            db,
            events_tx: tx,
        });

        let html_resp = app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(html_resp.status(), StatusCode::OK);

        let css_resp = app
            .clone()
            .oneshot(Request::builder().uri("/v1/theme.css?mode=dark").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(css_resp.status(), StatusCode::OK);

        let drops_resp = app
            .clone()
            .oneshot(Request::builder().uri("/v1/drops?asset_type=tool").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(drops_resp.status(), StatusCode::OK);

        let mcp_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(mcp_resp.status(), StatusCode::OK);
    }
}
