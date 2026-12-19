# Rust web services

Verified against `axum 0.8`, `tokio 1`, `sqlx 0.8`, and `serde 1`. Language idioms live in [rust.md](rust.md); general transaction, logging, and security rules live in [../backend.md](../backend.md).

## Axum routing, state, extractors, and errors

Use `axum` as the baseline recipe when running on `tokio` and `tower`. Define routes with `axum 0.8` brace path syntax (`"/orders/{id}"`), share dependencies via `State<T>` holding cheap-to-clone handles such as `Arc` or a connection pool, and use typed extractors (`Path`, `Json`, or a custom auth extractor) so handlers remain thin adapters without business logic. Translate domain errors in one error enum implementing `IntoResponse`: map authorization and missing-record failures to responses that do not reveal existence, and return generic messages for internal failures while logging details once at the boundary.

```rust
use std::sync::Arc;

use axum::{
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct OrderView {
    pub id: String,
    pub total_cents: i64,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: &'static str,
}

#[derive(Debug)]
pub enum ApiError {
    NotFound,
    Forbidden,
    BadRequest(&'static str),
    Internal,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::NotFound | Self::Forbidden => (StatusCode::NOT_FOUND, "order not found"),
            Self::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg),
            Self::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "internal error"),
        };
        (status, Json(ErrorBody { error: message })).into_response()
    }
}

pub trait OrderService: Send + Sync {
    fn find(&self, actor: &str, id: &str) -> Result<OrderView, ApiError>;
}

#[derive(Clone)]
pub struct AppState {
    pub orders: Arc<dyn OrderService>,
}

async fn get_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<OrderView>, ApiError> {
    let actor = headers
        .get("x-user")
        .and_then(|value| value.to_str().ok())
        .ok_or(ApiError::BadRequest("missing actor"))?;
    let order = state.orders.find(actor, &id)?;
    Ok(Json(order))
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/orders/{id}", get(get_order))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .with_state(state)
}
```

## Middleware, validation, logging, and shutdown

Compose cross-cutting concerns with `tower` layers (`.layer(...)` or `tower::ServiceBuilder`), pairing `DefaultBodyLimit::max(...)` with timeout, compression, and tracing layers from crates such as `tower-http` (verify exact layer constructors and feature flags in the crate documentation; see [../understand.md](../understand.md)). Validate request payloads on dedicated `#[serde(deny_unknown_fields)]` DTOs, adding a validation crate such as `validator` or `garde` when rules outgrow simple checks. Never log raw request bodies, cookies, or authorization tokens in tracing middleware; log method, matched path, status, latency, and a request identifier only (see [../backend.md](../backend.md)). Wire graceful shutdown with `axum::serve(listener, app).with_graceful_shutdown(...)` listening for OS termination signals so active requests finish before exit.

## Other Rust web frameworks

Choose a web framework by runtime fit and team convention:

- **`axum`**: fits services built on `tokio` and `tower` that want standard `tower` middleware composition and minimal macro magic.
- **`actix-web`**: fits teams wanting its mature extractor model, built-in middleware ecosystem, and worker-per-core design.
- **`rocket`**: fits teams preferring attribute-driven route declarations and built-in request guards and fairings.

These are examples, not a closed list; unlisted frameworks (such as `poem` or `salvo`) follow the same mapping: router, shared state, request extractors and validation, one centralized error-to-response type, middleware, and an in-process test client. Verify exact extractor and responder traits in the chosen framework's documentation.

## Persistence and transactions

With `sqlx 0.8`, open one transaction per use case via `pool.begin().await?`, execute every statement against `&mut *tx`, and finish with `tx.commit().await?`. If any earlier `?` returns an error, `tx` is dropped uncommitted and `sqlx` schedules a rollback automatically. Use `sqlx::query!` when you want compile-time SQL checking against a schema or offline metadata, and apply versioned migrations explicitly (for example via `sqlx::migrate!()` or a dedicated migration CLI) outside request handling.

```rust
use sqlx::PgPool;

pub async fn move_stock(
    pool: &PgPool,
    from: &str,
    to: &str,
    units: i64,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;

    sqlx::query("UPDATE stock SET units = units - $1 WHERE warehouse = $2")
        .bind(units)
        .bind(from)
        .execute(&mut *tx)
        .await?;

    sqlx::query("UPDATE stock SET units = units + $1 WHERE warehouse = $2")
        .bind(units)
        .bind(to)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}
```

Database crates are examples along a spectrum of SQL control versus ORM abstraction: `sqlx` suits teams writing async SQL directly; `diesel` suits teams wanting a compile-time typed query builder generated from schema definitions; `sea-orm` suits teams preferring async entity and ActiveRecord workflows. Unlisted persistence crates follow the same trade-off and existing-stack criterion (see [../technology.md](../technology.md)).

## Testing at the HTTP layer

Exercise routes, extractors, middleware, and error mapping directly through the `Router` using `tower::ServiceExt::oneshot` without opening a network socket (see [../backend.md](../backend.md) and [../tests.md](../tests.md)). Write attacker-style tests: act as one user against another user's record to confirm the refusal hides existence, and submit unknown or forbidden fields to confirm rejection and unchanged stored state.

```rust
use axum::{
    body::Body,
    extract::Path,
    http::{HeaderMap, Request, StatusCode},
    routing::get,
    Router,
};
use tower::ServiceExt;

async fn get_order(headers: HeaderMap, Path(id): Path<String>) -> StatusCode {
    let actor = headers.get("x-user").and_then(|value| value.to_str().ok());
    if actor == Some("alice") && id == "ord-1" {
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    }
}

#[tokio::test]
async fn other_user_cannot_read_order() {
    let app = Router::new().route("/orders/{id}", get(get_order));

    let req = Request::builder()
        .method("GET")
        .uri("/orders/ord-1")
        .header("x-user", "bob")
        .body(Body::empty())
        .expect("valid test request");

    let res = app.oneshot(req).await.expect("infallible router");

    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}
```
