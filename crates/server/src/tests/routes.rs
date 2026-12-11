use super::common::{app_state, call_route, seed_source, test_db};
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use axum::response::IntoResponse;
use engine::SharedState;
use providers::router::RoutingEngine;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tower::util::ServiceExt;

async fn router() -> (SharedState, axum::Router<()>) {
    let pool = test_db("routes").await;
    let state: SharedState = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(state.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(state.clone(), app_state(&state, engine));
    (state, app)
}

#[tokio::test]
async fn every_dashboard_route_is_mounted() {
    let (_state, app) = router().await;
    let cases: &[(&str, &str)] = &[
        // auth/session
        ("POST", "/session"),
        ("POST", "/login"),
        ("POST", "/logout"),
        ("POST", "/keycheck"),
        ("POST", "/user/session"),
        ("GET", "/session/me"),
        // api keys
        ("GET", "/keys"),
        ("POST", "/keys"),
        ("POST", "/keys/bulk"),
        ("GET", "/keys/defaults"),
        ("PUT", "/keys/defaults"),
        ("PUT", "/keys/k1"),
        ("DELETE", "/keys/k1"),
        ("POST", "/keys/k1/check"),
        ("POST", "/keys/k1/reveal"),
        ("POST", "/keys/k1/regenerate"),
        ("PUT", "/keys/k1/bansos-public"),
        ("GET", "/keys/k1/footer"),
        ("PUT", "/keys/k1/footer"),
        // prices / estimate
        ("GET", "/keys/k1/usage"),
        ("POST", "/prices/import/preview"),
        ("POST", "/prices/import/apply"),
        ("POST", "/estimate"),
        // providers
        ("GET", "/providers"),
        ("POST", "/providers"),
        ("PUT", "/providers/p1"),
        ("DELETE", "/providers/p1"),
        ("POST", "/providers/import"),
        ("GET", "/providers/export"),
        ("GET", "/providers/health"),
        ("GET", "/providers/breakers"),
        ("POST", "/providers/p1/test"),
        ("POST", "/providers/test"),
        ("POST", "/providers/preflight/models"),
        ("POST", "/providers/preflight/models/m1/test"),
        ("POST", "/providers/p1/models"),
        ("GET", "/providers/p1/models/list"),
        ("POST", "/providers/p1/models/bulk"),
        ("POST", "/providers/p1/models/m1/test"),
        ("POST", "/providers/p1/keys"),
        ("PUT", "/providers/p1/keys/k1"),
        ("DELETE", "/providers/p1/keys/k1"),
        ("PUT", "/providers/p1/key"),
        ("DELETE", "/providers/p1/key"),
        // oauth
        ("GET", "/oauth/providers"),
        ("POST", "/oauth/antigravity/connect"),
        ("GET", "/oauth/antigravity/callback"),
        ("GET", "/oauth/antigravity/secret"),
        ("PUT", "/oauth/antigravity/secret"),
        ("DELETE", "/oauth/antigravity"),
        ("DELETE", "/oauth/antigravity/connection/c1"),
        ("GET", "/oauth/antigravity/models"),
        ("POST", "/oauth/antigravity/models"),
        ("PUT", "/oauth/antigravity/models/bulk"),
        ("PUT", "/oauth/antigravity/models/m1"),
        ("DELETE", "/oauth/antigravity/models/m1"),
        ("POST", "/oauth/antigravity/models/m1/test"),
        ("POST", "/oauth/antigravity/test"),
        // catalog
        ("GET", "/catalog"),
        ("PUT", "/catalog/provider/p1"),
        ("POST", "/catalog/provider/p1/clone"),
        ("POST", "/catalog/provider/p1/model"),
        ("DELETE", "/catalog/provider/p1/model/m1"),
        ("PUT", "/catalog/provider/p1/enabled"),
        ("PUT", "/catalog/provider/p1/reset"),
        ("GET", "/audit"),
        // usage/stats/storage
        ("GET", "/usages"),
        ("GET", "/usages/stream"),
        ("GET", "/stats"),
        ("GET", "/stats/breakdown"),
        ("GET", "/active"),
        ("GET", "/storage"),
        ("POST", "/storage/prune-usage"),
        ("POST", "/storage/purge-cache"),
        // proxies
        ("GET", "/proxies"),
        ("POST", "/proxies"),
        ("PUT", "/proxies/x1"),
        ("DELETE", "/proxies/x1"),
        ("POST", "/proxies/bulk_delete"),
        ("POST", "/proxies/bulk"),
        ("POST", "/proxies/bulk_append"),
        ("POST", "/proxies/assign"),
        ("POST", "/proxies/deploy"),
        ("GET", "/proxies/relay-code"),
        // playground
        ("GET", "/playground/sessions"),
        ("POST", "/playground/sessions"),
        ("DELETE", "/playground/sessions"),
        ("GET", "/playground/sessions/s1"),
        ("PUT", "/playground/sessions/s1"),
        ("DELETE", "/playground/sessions/s1"),
        ("POST", "/playground/sessions/s1/messages"),
        ("DELETE", "/playground/sessions/s1/messages"),
        ("DELETE", "/playground/sessions/s1/messages/m1"),
        ("GET", "/playground/projects"),
        ("POST", "/playground/projects"),
        ("PUT", "/playground/projects/p1"),
        ("DELETE", "/playground/projects/p1"),
        ("GET", "/playground/folders"),
        ("POST", "/playground/folders"),
        ("PUT", "/playground/folders/f1"),
        ("DELETE", "/playground/folders/f1"),
        ("POST", "/playground/attachments"),
        ("GET", "/playground/attachments/a1"),
        ("DELETE", "/playground/attachments/a1"),
        ("GET", "/playground/attachments/a1/raw"),
        ("POST", "/playground/research"),
        ("POST", "/playground/chat"),
        ("POST", "/playground/speech"),
        // sync
        ("GET", "/sync/targets"),
        ("POST", "/sync/targets"),
        ("PUT", "/sync/targets/t1"),
        ("DELETE", "/sync/targets/t1"),
        ("POST", "/sync/targets/t1/run"),
        ("POST", "/sync/targets/t1/test"),
        ("POST", "/sync/run"),
        ("POST", "/sync/apply"),
        ("GET", "/sync/settings"),
        ("PUT", "/sync/settings"),
        // config/footer/prompt
        ("POST", "/config/export"),
        ("POST", "/config/import"),
        ("GET", "/footer"),
        ("PUT", "/footer"),
        ("GET", "/prompt-library"),
        ("POST", "/prompt-library"),
        ("PUT", "/prompt-library/pl1"),
        ("DELETE", "/prompt-library/pl1"),
        ("GET", "/backups"),
        ("POST", "/backups"),
        ("POST", "/backups/restore"),
        ("DELETE", "/backups/pending"),
    ];

    for (method, path) in cases {
        let req = Request::builder()
            .method(*method)
            .uri(*path)
            .body(Body::empty())
            .unwrap();
        // Do not read the body: SSE endpoints never finish.
        let res = app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        assert_ne!(
            status,
            StatusCode::METHOD_NOT_ALLOWED,
            "{method} {path} has no handler for that method"
        );
        if status == StatusCode::NOT_FOUND {
            assert!(
                res.headers().contains_key(header::CONTENT_TYPE),
                "{method} {path} is not mounted (empty 404 from the router)"
            );
        }
    }
}

#[tokio::test]
async fn new_routes_are_gated_by_the_dashboard_guard() {
    let _guard = super::ENV_LOCK.lock().await;
    let (_state, app) = router().await;
    for (method, path) in [
        ("GET", "/keys/k1/usage"),
        ("POST", "/prices/import/preview"),
        ("POST", "/prices/import/apply"),
        ("POST", "/estimate"),
    ] {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("sec-fetch-site", "same-origin")
            .extension(ConnectInfo(SocketAddr::from(([203, 0, 113, 7], 40000))))
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            res.status(),
            StatusCode::FORBIDDEN,
            "{method} {path} must stay behind the dashboard guard"
        );
    }
}

#[tokio::test]
async fn oauth_model_mutations_refresh_routing_cache() {
    let _guard = super::ENV_LOCK.lock().await;
    let pool = test_db("oauth-models-refresh").await;
    sqlx::query(
        "INSERT INTO oauth_connections (id, provider, name, access_token) \
         VALUES ('c1', 'codex', 'codex-main', ?)",
    )
    .bind(crypto::secrets::seal_in("oauth_connections.access_token", "tok").unwrap())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO oauth_models (id, connection_id, model_id, enabled) \
         VALUES ('m1', 'c1', 'gpt-x', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(
        shared.clone(),
        app_state(&shared, engine.clone()),
    );
    async fn routes_to(engine: &RoutingEngine, model: &str) -> bool {
        engine.resolve(model).await.is_ok()
    }
    assert!(
        routes_to(&engine, "gpt-x").await,
        "the seeded model must be in the cache"
    );
    let (status, body) = call_route(
        &app,
        "PUT",
        "/oauth/codex/models/gpt-x",
        Some(r#"{"enabled":false}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false);
    assert!(
        !routes_to(&engine, "gpt-x").await,
        "a disabled model must leave the routing cache"
    );
    let (status, body) = call_route(
        &app,
        "POST",
        "/oauth/codex/models",
        Some(r#"{"model_id":"gpt-y"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        routes_to(&engine, "gpt-y").await,
        "an added model must reach the routing cache"
    );
    let (status, body) = call_route(
        &app,
        "PUT",
        "/oauth/codex/models/bulk",
        Some(r#"{"action":"disable_all"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !routes_to(&engine, "gpt-y").await,
        "a bulk-disabled model must leave the routing cache"
    );
    let (status, body) = call_route(
        &app,
        "PUT",
        "/oauth/codex/models/gpt-y",
        Some(r#"{"enabled":true}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        routes_to(&engine, "gpt-y").await,
        "a re-enabled model must return to the routing cache"
    );
    let (status, body) = call_route(&app, "DELETE", "/oauth/codex/models/gpt-y", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !routes_to(&engine, "gpt-y").await,
        "a deleted model must leave the routing cache"
    );
}

static METRICS_ENV_LOCK: Mutex<()> = Mutex::new(());

struct MetricsEnv {
    _lock: std::sync::MutexGuard<'static, ()>,
    previous: Option<String>,
}

impl MetricsEnv {
    fn set(value: Option<&str>) -> Self {
        let lock = METRICS_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = std::env::var(crate::infra::metrics::TOKEN_ENV).ok();
        unsafe {
            match value {
                Some(value) => std::env::set_var(crate::infra::metrics::TOKEN_ENV, value),
                None => std::env::remove_var(crate::infra::metrics::TOKEN_ENV),
            }
        }
        Self {
            _lock: lock,
            previous,
        }
    }
}

impl Drop for MetricsEnv {
    fn drop(&mut self) {
        unsafe {
            match &self.previous {
                Some(value) => std::env::set_var(crate::infra::metrics::TOKEN_ENV, value),
                None => std::env::remove_var(crate::infra::metrics::TOKEN_ENV),
            }
        }
    }
}

async fn ops_app(tag: &str, seed: bool) -> (SharedState, axum::Router<()>) {
    let pool = test_db(tag).await;
    let state: SharedState = Arc::new(pool);
    if seed {
        seed_source(state.as_ref()).await;
    }
    let engine = Arc::new(RoutingEngine::new(state.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::ops_router(app_state(&state, engine));
    (state, app)
}

fn ops_request(uri: &str, ip: [u8; 4], bearer: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .uri(uri)
        .extension(ConnectInfo(SocketAddr::from((ip, 41000))));
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, token);
    }
    builder.body(Body::empty()).unwrap()
}

async fn status_body(app: &axum::Router<()>, req: Request<Body>) -> (StatusCode, String) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn usage_api_exposes_the_estimated_flag() {
    let (state, _) = ops_app("usage-estimated", false).await;
    sqlx::query(
        "INSERT INTO usage_logs (id, timestamp, provider_name, usage_estimated) \
         VALUES ('estimated', datetime('now', '+7 hours'), 'p', 1)",
    )
    .execute(&*state)
    .await
    .unwrap();
    let resp = crate::transport::api::list_usages(
        axum::extract::State(state),
        axum::extract::Query(crate::transport::api::gateway::usage::PaginationParams {
            limit: Some(10),
            offset: None,
            sort: None,
        }),
    )
    .await
    .into_response();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["data"][0]["usage_estimated"], 1);
}

#[tokio::test]
async fn audit_api_lists_persisted_events() {
    let (state, _) = ops_app("audit-api", false).await;
    store::logs::record_audit(
        &state,
        &store::logs::SecurityEvent::new(
            store::logs::SEV_WARN,
            store::logs::CAT_CONFIG,
            "provider_updated",
            store::logs::OUT_ALLOW,
            "provider settings changed",
        )
        .key("primary"),
    )
    .await
    .unwrap();
    let resp = crate::transport::api::list_audit(
        axum::extract::State(state),
        axum::extract::Query(crate::transport::api::AuditParams {
            limit: Some(10),
            offset: None,
            severity: None,
            category: None,
            outcome: None,
            q: None,
        }),
    )
    .await
    .into_response();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["total"], 1);
    assert_eq!(body["data"][0]["action"], "provider_updated");
}

#[tokio::test]
async fn health_stays_up_when_the_database_is_down() {
    let (state, app) = ops_app("ops-health", false).await;
    state.close().await;
    let (status, _) = status_body(&app, ops_request("/health", [127, 0, 0, 1], None)).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn ready_is_ok_when_database_and_routing_config_load() {
    let (_state, app) = ops_app("ops-ready", true).await;
    let (status, body) = status_body(&app, ops_request("/ready", [127, 0, 0, 1], None)).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
}

#[tokio::test]
async fn ready_fails_without_routing_config() {
    let (_state, app) = ops_app("ops-not-ready", false).await;
    let (status, body) = status_body(&app, ops_request("/ready", [127, 0, 0, 1], None)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "body: {body}");
}

#[tokio::test]
async fn ready_fails_when_the_database_is_down() {
    let (state, app) = ops_app("ops-ready-db-down", true).await;
    state.close().await;
    let (status, body) = status_body(&app, ops_request("/ready", [127, 0, 0, 1], None)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "body: {body}");
    assert!(body.contains("database"), "body: {body}");
}

#[tokio::test]
async fn metrics_allows_loopback_without_a_token() {
    let _env = MetricsEnv::set(None);
    let (_state, app) = ops_app("ops-metrics-loopback", false).await;
    let (status, body) = status_body(&app, ops_request("/metrics", [127, 0, 0, 1], None)).await;
    assert_eq!(status, StatusCode::OK);
    for family in [
        "raprouter_requests_total",
        "raprouter_requests_in_flight",
        "raprouter_request_duration_seconds_sum",
        "raprouter_responses_total",
        "accounting_dropped_total",
    ] {
        assert!(body.contains(family), "missing metric family {family}");
    }
}

#[tokio::test]
async fn metrics_rejects_non_loopback_peers_without_a_token() {
    let _env = MetricsEnv::set(None);
    let (_state, app) = ops_app("ops-metrics-remote", false).await;
    let (status, _) = status_body(&app, ops_request("/metrics", [203, 0, 113, 7], None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn metrics_requires_the_configured_bearer_token() {
    let _env = MetricsEnv::set(Some("s3cret-metrics-token"));
    let (_state, app) = ops_app("ops-metrics-token", false).await;
    let (missing, _) = status_body(&app, ops_request("/metrics", [127, 0, 0, 1], None)).await;
    let (wrong, _) = status_body(
        &app,
        ops_request("/metrics", [127, 0, 0, 1], Some("Bearer wrong-token")),
    )
    .await;
    let (wrong_scheme, _) = status_body(
        &app,
        ops_request(
            "/metrics",
            [203, 0, 113, 7],
            Some("Basic s3cret-metrics-token"),
        ),
    )
    .await;
    let (allowed, body) = status_body(
        &app,
        ops_request(
            "/metrics",
            [203, 0, 113, 7],
            Some("Bearer s3cret-metrics-token"),
        ),
    )
    .await;
    assert_eq!(missing, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong_scheme, StatusCode::UNAUTHORIZED);
    assert_eq!(allowed, StatusCode::OK);
    assert!(body.contains("raprouter_requests_total"));
}
