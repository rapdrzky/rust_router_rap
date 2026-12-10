use axum::Router;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use engine;
use engine::auth;
use providers::proxy;
pub fn gateway_router(pool: engine::SharedState) -> Router<proxy::AppState> {
    Router::<proxy::AppState>::new()
        .route("/v1/chat/completions", post(proxy::chat_handler))
        .route("/v1/messages", post(proxy::messages_handler))
        .route("/v1/models", get(proxy::list_models_v1))
        .layer(DefaultBodyLimit::max(proxy::MAX_REQUEST_BODY_BYTES))
        .layer(middleware::from_fn(rate_limit_headers))
        .layer(middleware::from_fn_with_state(pool, auth::auth_middleware))
}

fn put_header(headers: &mut HeaderMap, name: &'static str, value: String) {
    if let Ok(value) = HeaderValue::from_str(&value) {
        headers.insert(HeaderName::from_static(name), value);
    }
}

async fn rate_limit_headers(req: Request, next: Next) -> Response {
    let key = req.extensions().get::<engine::auth::KeyInfo>().cloned();
    let mut response = next.run(req).await;
    let Some(key) = key else {
        return response;
    };
    let snapshot = engine::auth::rate_snapshot(&key).await;
    let headers = response.headers_mut();
    if let Some(limit) = snapshot.rpm_limit {
        put_header(headers, "x-ratelimit-limit-requests", limit.to_string());
        if let Some(remaining) = snapshot.rpm_remaining {
            put_header(
                headers,
                "x-ratelimit-remaining-requests",
                remaining.to_string(),
            );
        }
        if let Some(reset) = snapshot.rpm_reset_secs {
            put_header(headers, "x-ratelimit-reset-requests", format!("{reset}s"));
        }
    }
    if let Some(limit) = snapshot.token_limit {
        put_header(headers, "x-ratelimit-limit-tokens", limit.to_string());
        if let Some(used) = snapshot.tokens_used {
            put_header(
                headers,
                "x-ratelimit-remaining-tokens",
                (limit - used).max(0).to_string(),
            );
        }
    }
    response
}
fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    Some(token.trim())
}
fn metrics_authorized(peer: std::net::IpAddr, headers: &HeaderMap) -> Result<(), Response> {
    match crate::infra::metrics::configured_token() {
        Some(expected) => {
            let presented = bearer_token(headers).unwrap_or_default();
            if auth::session::ct_eq(&expected, presented) {
                Ok(())
            } else {
                Err((
                    StatusCode::UNAUTHORIZED,
                    "invalid or missing metrics bearer token",
                )
                    .into_response())
            }
        }
        None if !peer.is_loopback() => Err((
            StatusCode::FORBIDDEN,
            "metrics are only exposed to loopback peers unless RAPROUTER_METRICS_TOKEN is set",
        )
            .into_response()),
        None => Ok(()),
    }
}
async fn health() -> StatusCode {
    StatusCode::OK
}
async fn ready(State(st): State<proxy::AppState>) -> Response {
    if let Err(e) = sqlx::query_scalar::<_, i64>("SELECT 1")
        .fetch_one(&*st.pool)
        .await
    {
        tracing::error!("Readiness check failed: database unreachable: {e}");
        return (StatusCode::SERVICE_UNAVAILABLE, "database unreachable").into_response();
    }
    if st.engine.get_all_providers().await.is_empty() {
        tracing::warn!("Readiness check failed: no routing configuration loaded");
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "routing configuration not loaded",
        )
            .into_response();
    }
    (StatusCode::OK, "ok").into_response()
}
async fn metrics(
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = metrics_authorized(peer.ip(), &headers) {
        return resp;
    }
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        crate::infra::metrics::render(),
    )
        .into_response()
}
pub fn ops_router(app_state: proxy::AppState) -> Router<()> {
    Router::new()
        .route("/metrics", get(metrics))
        .route("/health", get(health))
        .route("/ready", get(ready))
        .with_state(app_state)
}
