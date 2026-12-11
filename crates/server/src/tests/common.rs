use axum::http::StatusCode;
use axum::response::IntoResponse;
use engine::SharedState;
use engine::config::ProviderConfig;
use providers::proxy::AppState;
use providers::router::RoutingEngine;
use serde_json::Value;
use sqlx::SqlitePool;
use std::future::Future;
use std::sync::Arc;
pub async fn test_db(tag: &str) -> SqlitePool {
    // Test builds always allow private upstreams (see engine::upstream::private_upstream_allowed).
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "raprouter-api-it-{}-{}-{}",
        tag,
        std::process::id(),
        std::sync::atomic::AtomicU64::fetch_add(&SEQ, 1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let _ = crypto::secrets::init_master_key(&dir);
    let path = dir.join("test.db");
    store::db::init_db(path.to_str().unwrap()).await.unwrap()
}
pub(super) async fn response_parts(
    response: impl Future<Output = impl IntoResponse>,
) -> (StatusCode, Value) {
    let resp = response.await.into_response();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, body)
}
pub(super) fn app_state(pool: &SharedState, engine: Arc<RoutingEngine>) -> AppState {
    AppState {
        pool: pool.clone(),
        engine,
        active_requests: Arc::new(tokio::sync::RwLock::new(Vec::new())),
        cache_flights: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
    }
}
pub(super) fn provider_cfg() -> ProviderConfig {
    ProviderConfig {
        id: "1".into(),
        name: "p".into(),
        provider_type: "mock".into(),
        api_key: "k".into(),
        api_keys: Vec::new(),
        base_url: None,
        priority_weight: 1,
        proxy_id: Some("1".into()),
        proxy_pool_id: None,
        system_prompt: None,
        response_footer: None,
        rpm: None,
        timeout_secs: None,
        custom_headers: Vec::new(),
    }
}
pub(super) fn assert_error(body: &serde_json::Value) {
    let e = &body["error"];
    if e.is_string() {
        return;
    }
    assert!(
        e["message"].is_string(),
        "expected an error message, got {e}"
    );
    assert!(
        e["code"].is_string(),
        "canonical errors carry a code, got {e}"
    );
}
pub(super) fn error_text(body: &serde_json::Value) -> String {
    let e = &body["error"];
    if let Some(s) = e.as_str() {
        return s.to_string();
    }
    e["message"].as_str().unwrap_or_default().to_string()
}
pub(super) async fn call_route(
    app: &axum::Router<()>,
    method: &str,
    uri: &str,
    body: Option<&str>,
) -> (StatusCode, Value) {
    use tower::util::ServiceExt;
    let mut builder = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        // Emulate what a browser sends on same-origin dashboard calls; the
        // CSRF guard refuses state-changing requests that carry no origin
        // signal at all.
        .header("sec-fetch-site", "same-origin")
        .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            40000,
        ))));
    let payload = match body {
        Some(b) => {
            builder = builder.header("content-type", "application/json");
            axum::body::Body::from(b.to_string())
        }
        None => axum::body::Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(builder.body(payload).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
pub(super) async fn seed_source(pool: &SqlitePool) {
    sqlx::query(
        "INSERT INTO proxies (id, name, url, kind, is_active, created_at) \
         VALUES (1, 'px', 'socks5://127.0.0.1:1080', 'forward', 1, '2026-01-01 00:00:00')",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, base_url, priority_weight, is_active, system_prompt, rpm, proxy_id) \
         VALUES (1, 'anthropic', 'anthropic', ?, 'https://api.anthropic.com/v1', 5, 1, 'be terse', 60, 1)",
    )
    .bind(crypto::secrets::seal_in("providers.api_key", "sk-ant-live").unwrap())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, base_url, priority_weight, is_active) \
         VALUES (2, 'openai', 'openai', ?, 'https://api.openai.com/v1', 1, 1)",
    )
    .bind(crypto::secrets::seal_in("providers.api_key", "sk-openai-live").unwrap())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO provider_api_keys (provider_id, api_key, label) VALUES (1, ?, 'backup key')",
    )
    .bind(crypto::secrets::seal_in("provider_api_keys.api_key", "sk-ant-rotation").unwrap())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, display_name, alias, system_prompt, enabled) \
         VALUES (1, 'claude-sonnet-4', 'Claude', 'sonnet', 'injected', 1), \
                (2, 'gpt-4o', 'GPT', NULL, NULL, 0)",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO api_keys (id, key_hash, name, is_active, created_at, daily_quota, rpm, key_prefix) \
         VALUES (1, 'hash-1', 'cursor-cli', 1, '2026-01-01 00:00:00', 500, 10, 'sk_rap_abc****wxyz')",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO api_key_providers (key_id, provider_id) VALUES (1, 1)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO api_key_models (key_id, model_id) VALUES (1, 'sonnet')")
        .execute(pool)
        .await
        .unwrap();
}
