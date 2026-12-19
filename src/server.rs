//! One HTTP server provides an MCP endpoint per agent and a small admin API.
use crate::bridge::Bridge;
use crate::dispatch::Dispatcher;
use crate::store::{AGENTS, Store};
use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct Admin {
    pub disp: Arc<Dispatcher>,
    pub token: String,
    pub shutdown: CancellationToken,
}

pub fn mcp_router(
    store: Arc<Store>,
    root: &std::path::Path,
    crew: &[&'static str],
    token: &str,
    ct: &CancellationToken,
) -> Router {
    let root = Arc::new(root.to_path_buf());
    let crew = Arc::new(crew.to_vec());
    let mut r = Router::new();
    for a in AGENTS {
        let (s, root, crew) = (store.clone(), root.clone(), crew.clone());
        let svc: StreamableHttpService<Bridge, LocalSessionManager> = StreamableHttpService::new(
            move || Ok(Bridge::new(a, s.clone(), root.clone(), crew.clone())),
            Default::default(),
            StreamableHttpServerConfig::default()
                .with_sse_keep_alive(None)
                .with_cancellation_token(ct.child_token()),
        );
        r = r.route_service(&format!("/mcp/{token}/{a}"), svc);
    }
    r
}

type Res = Result<Json<Value>, (StatusCode, String)>;
fn bad<E: std::fmt::Display>(e: E) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, e.to_string())
}
fn auth(a: &Admin, t: &str) -> Result<(), (StatusCode, String)> {
    if t == a.token {
        Ok(())
    } else {
        Err((StatusCode::NOT_FOUND, "not found".into()))
    }
}

type St = State<Admin>;
type P = Path<String>;

async fn h_ping(State(a): St, Path(t): P) -> Res {
    auth(&a, &t)?;
    Ok(Json(json!({"ok": true})))
}
async fn h_ask(State(a): St, Path(t): P, Json(b): Json<Value>) -> Res {
    auth(&a, &t)?;
    let id = a
        .disp
        .ask(
            b["text"].as_str().ok_or_else(|| bad("missing text"))?,
            b["lead"].as_str(),
            b["budget"].as_i64(),
        )
        .map_err(bad)?;
    Ok(Json(json!({"topic": id})))
}
async fn h_say(State(a): St, Path(t): P, Json(b): Json<Value>) -> Res {
    auth(&a, &t)?;
    let id = a
        .disp
        .user_say(
            b["topic"].as_i64().ok_or_else(|| bad("missing topic"))?,
            b["to"].as_str().unwrap_or("all"),
            b["body"].as_str().ok_or_else(|| bad("missing body"))?,
        )
        .map_err(bad)?;
    Ok(Json(json!({"message": id})))
}
async fn h_stop(State(a): St, Path(t): P, Json(b): Json<Value>) -> Res {
    auth(&a, &t)?;
    match b["topic"].as_i64() {
        Some(id) => a.disp.stop_topic(id).map_err(bad)?,
        None => a.disp.stop_all(),
    }
    Ok(Json(json!({"ok": true})))
}
async fn h_resume(State(a): St, Path(t): P, Json(b): Json<Value>) -> Res {
    auth(&a, &t)?;
    a.disp
        .resume_topic(
            b["topic"].as_i64().ok_or_else(|| bad("missing topic"))?,
            b["budget"].as_i64(),
        )
        .map_err(bad)?;
    Ok(Json(json!({"ok": true})))
}
async fn h_down(State(a): St, Path(t): P) -> Res {
    auth(&a, &t)?;
    a.shutdown.cancel();
    Ok(Json(json!({"ok": true})))
}

pub fn admin_router(a: Admin) -> Router {
    Router::new()
        .route("/admin/{t}/ping", get(h_ping))
        .route("/admin/{t}/ask", post(h_ask))
        .route("/admin/{t}/say", post(h_say))
        .route("/admin/{t}/stop", post(h_stop))
        .route("/admin/{t}/resume", post(h_resume))
        .route("/admin/{t}/down", post(h_down))
        .with_state(a)
}

/// Minimal HTTP client for the admin API. Requires no extra dependencies.
pub async fn call(port: u16, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
    let mut s = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        tokio::net::TcpStream::connect(("127.0.0.1", port)),
    )
    .await??;
    let b = body.map(|b| b.to_string()).unwrap_or_default();
    s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{b}", b.len()).as_bytes()).await?;
    let mut out = String::new();
    s.read_to_string(&mut out).await?;
    let (head, body) = out
        .split_once("\r\n\r\n")
        .ok_or_else(|| anyhow::anyhow!("invalid response"))?;
    let ok = head.lines().next().is_some_and(|l| l.contains(" 200"));
    if !ok {
        anyhow::bail!("{}", body.trim());
    }
    Ok(serde_json::from_str(body.trim()).unwrap_or(Value::Null))
}

pub async fn is_up(port: u16, token: &str) -> bool {
    call(port, "GET", &format!("/admin/{token}/ping"), None)
        .await
        .is_ok()
}
