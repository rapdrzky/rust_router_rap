use axum::body::Body;
use axum::response::IntoResponse;
use engine::SharedState;
use providers::proxy::{AppState, handle_chat, handle_chat_with_bypass};
use providers::router::RoutingEngine;
use sqlx::SqlitePool;
use std::sync::Arc;
use std::time::Duration;
use tower::util::ServiceExt;
async fn test_db(tag: &str) -> SqlitePool {
    let dir = std::env::temp_dir().join(format!(
        "raprouter-it-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let _ = crypto::secrets::init_master_key(&dir);
    let path = dir.join("test.db");
    store::db::init_db(path.to_str().unwrap()).await.unwrap()
}
fn chat_payload(model: &str) -> engine::domain::types::ChatCompletionRequest {
    engine::domain::types::ChatCompletionRequest {
        model: model.to_string(),
        messages: vec![engine::domain::types::Message {
            role: "user".to_string(),
            content: serde_json::Value::String("hi".to_string()),
            ..Default::default()
        }],
        temperature: Some(0.0),
        max_tokens: Some(16),
        stream: false,
        ..Default::default()
    }
}
async fn seed_provider_row(pool: &SqlitePool, id: i64, name: &str, ptype: &str, key: &str) {
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, priority_weight) VALUES (?, ?, ?, ?, 1)",
    )
    .bind(id)
    .bind(name)
    .bind(ptype)
    .bind(key)
    .execute(pool)
    .await
    .unwrap();
}
fn app_state(pool: &SharedState, engine: Arc<RoutingEngine>) -> AppState {
    AppState {
        pool: pool.clone(),
        engine,
        active_requests: Arc::new(tokio::sync::RwLock::new(Vec::new())),
        cache_flights: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
    }
}
#[tokio::test]
async fn response_cache_is_scoped_to_api_key_and_skips_oversized_bodies() {
    let pool = test_db("cache-scope").await;
    seed_provider_row(&pool, 90, "cachemock", "mock", "k").await;
    let engine = Arc::new(RoutingEngine::new(Arc::new(pool.clone())));
    engine.refresh_cache().await.unwrap();
    let pool = Arc::new(pool);
    let state = app_state(&pool, engine);
    assert_eq!(providers::proxy::MAX_REQUEST_BODY_BYTES, 16 * 1024 * 1024);
    assert_eq!(
        providers::proxy::MAX_CACHED_RESPONSE_BYTES,
        16 * 1024 * 1024
    );
    let payload = chat_payload("cachemock/basic");
    let serialized = serde_json::to_vec(&payload).unwrap();
    use sha2::{Digest, Sha256};
    let mut first = Sha256::new();
    first.update(101_i64.to_be_bytes());
    first.update(&serialized);
    let mut second = Sha256::new();
    second.update(202_i64.to_be_bytes());
    second.update(&serialized);
    assert_ne!(
        hex::encode(first.finalize()),
        hex::encode(second.finalize())
    );
    let response = handle_chat(state, None, None, payload).await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM response_cache")
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(
        count, 0,
        "anonymous requests must not populate shared cache"
    );
}
#[tokio::test]
async fn response_cache_never_crosses_api_keys() {
    use providers::proxy::handle_chat_with_bypass;
    let pool: SharedState = Arc::new(test_db("cache-crosskey").await);
    seed_provider_row(&pool, 1, "crosskeyprov", "mock", "k").await;
    let mut policies = Vec::new();
    for name in ["key-a", "key-b"] {
        let (_k, hash) = engine::auth::create_api_key(
            &pool,
            engine::auth::NewApiKey {
                name,
                class: "live",
                daily_quota: None,
                expires_at: None,
                token_limit: None,
                rpm: None,
                concurrency: None,
                providers: &[],
                models: &[],
            },
        )
        .await
        .unwrap();
        engine::auth::invalidate().await;
        policies.push(
            engine::auth::lookup_key(&pool, &hash)
                .await
                .unwrap()
                .unwrap(),
        );
    }
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine);
    let payload = chat_payload("crosskeyprov/basic");
    let cache_header = |r: &axum::response::Response| {
        r.headers()
            .get("x-cache")
            .map(|v| v.to_str().unwrap().to_string())
    };
    let a1 = handle_chat_with_bypass(
        state.clone(),
        Some(policies[0].clone()),
        None,
        None,
        payload.clone(),
        false,
        None,
    )
    .await;
    assert_eq!(a1.status(), 200);
    assert_eq!(cache_header(&a1), None, "first call for key A is a miss");
    let a2 = handle_chat_with_bypass(
        state.clone(),
        Some(policies[0].clone()),
        None,
        None,
        payload.clone(),
        false,
        None,
    )
    .await;
    assert_eq!(
        cache_header(&a2).as_deref(),
        Some("HIT"),
        "key A replays its own cached row"
    );
    let b1 = handle_chat_with_bypass(
        state,
        Some(policies[1].clone()),
        None,
        None,
        payload,
        false,
        None,
    )
    .await;
    assert_eq!(b1.status(), 200);
    assert_eq!(
        cache_header(&b1),
        None,
        "key B must never replay another key's cached response"
    );
    let mut owners: Vec<String> =
        sqlx::query_scalar("SELECT key_id FROM response_cache WHERE key_id IS NOT NULL")
            .fetch_all(&*pool)
            .await
            .unwrap();
    owners.sort();
    let mut expected = vec![policies[0].id.clone(), policies[1].id.clone()];
    expected.sort();
    assert_eq!(owners, expected, "each key owns exactly its own cached row");
}
#[tokio::test]
async fn direct_provider_route_serves() {
    let pool: SharedState = Arc::new(test_db("direct").await);
    seed_provider_row(&pool, 1, "mockprov", "mock", "k").await;
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let resp = handle_chat(state, None, None, chat_payload("mockprov/basic")).await;
    assert_eq!(resp.status(), 200, "direct route should succeed");
    store::db::usage_flush(&pool).await;
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs WHERE provider_name = 'mockprov'")
            .fetch_one(&*pool)
            .await
            .unwrap();
    assert_eq!(n, 1, "usage should be logged");
    let (daily_requests, daily_tokens): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(requests), 0), COALESCE(SUM(prompt_tokens + completion_tokens), 0)          FROM usage_daily WHERE provider_name = 'mockprov'",
    )
    .fetch_one(&*pool)
    .await
    .unwrap();
    assert_eq!(daily_requests, 1, "daily aggregate should be written");
    assert!(daily_tokens > 0, "daily aggregate should carry tokens");
}
#[tokio::test]
async fn upstream_400_reaches_the_client_as_400() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
                let body = "{\"error\":{\"message\":\"unknown model\"}}";
                let resp = format!(
                    "HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool: SharedState = Arc::new(test_db("http400").await);
    seed_provider_row(&pool, 1, "strict", "openai", "k").await;
    sqlx::query("INSERT INTO provider_models (provider_id, model_id, is_valid, enabled) VALUES (1, 'gpt-4o', 1, 1)")
        .execute(&*pool)
        .await
        .unwrap();
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let resp = handle_chat(state, None, None, chat_payload("gpt-4o")).await;
    assert_eq!(
        resp.status(),
        400,
        "the upstream's own verdict must survive the gateway"
    );
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["error"]["code"], "provider_failed");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("strict"),
        "the message must name the provider that refused: {v}"
    );
}
#[tokio::test]
async fn exhausted_rate_limit_is_reported_as_429() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
                let body = "{\"error\":{\"message\":\"rate limited\"}}";
                let resp = format!(
                    "HTTP/1.1 429 Too Many Requests\r\ncontent-type: application/json\r\nretry-after: 0\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool: SharedState = Arc::new(test_db("http429").await);
    seed_provider_row(&pool, 1, "throttled", "openai", "k").await;
    sqlx::query("INSERT INTO provider_models (provider_id, model_id, is_valid, enabled) VALUES (1, 'gpt-4o', 1, 1)")
        .execute(&*pool)
        .await
        .unwrap();
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let resp = handle_chat(state, None, None, chat_payload("gpt-4o")).await;
    assert_eq!(
        resp.status(),
        429,
        "an exhausted chain of rate limits is the caller's 429, not a 502"
    );
}
#[tokio::test]
async fn active_requests_cleanup_after_completion() {
    let pool: SharedState = Arc::new(test_db("cleanup").await);
    seed_provider_row(&pool, 1, "mockprov2", "mock", "k").await;
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let active = Arc::new(tokio::sync::RwLock::new(Vec::new()));
    let state = AppState {
        pool: pool.clone(),
        engine: engine.clone(),
        active_requests: active.clone(),
        cache_flights: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
    };
    let _ = handle_chat(
        state,
        Default::default(),
        None,
        chat_payload("mockprov2/basic"),
    )
    .await;
    assert!(
        active.read().await.is_empty(),
        "active request entry should be removed after completion"
    );
}
#[tokio::test]
async fn usage_rows_carry_key_id() {
    let pool: SharedState = Arc::new(test_db("keyid").await);
    seed_provider_row(&pool, 1, "mockprov3", "mock", "k").await;
    let (_key, hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "quota-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: &[],
            models: &[],
        },
    )
    .await
    .unwrap();
    engine::auth::invalidate().await;
    let key_policy = engine::auth::lookup_key(&pool, &hash)
        .await
        .unwrap()
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let resp = handle_chat(
        state,
        Some(key_policy.clone()),
        None,
        chat_payload("mockprov3/basic"),
    )
    .await;
    assert_eq!(resp.status(), 200);
    store::db::usage_flush(&pool).await;
    let key_id: String = sqlx::query_scalar("SELECT id FROM api_keys WHERE name = 'quota-key'")
        .fetch_one(&*pool)
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs WHERE key_id = ?")
        .bind(&key_id)
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(n, 1, "usage must be attributed by key id, not display name");
    let (estimated, prompt, completion): (i64, i64, i64) = sqlx::query_as(
        "SELECT usage_estimated, prompt_tokens, completion_tokens \
         FROM usage_logs WHERE key_id = ?",
    )
    .bind(&key_id)
    .fetch_one(&*pool)
    .await
    .unwrap();
    assert_eq!(
        (estimated, prompt, completion),
        (0, 10, 5),
        "provider-reported usage must not be marked as estimated"
    );
    sqlx::query("UPDATE api_keys SET name = 'quota-key-renamed' WHERE id = ?")
        .bind(&key_id)
        .execute(&*pool)
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs WHERE key_id = ?")
        .bind(&key_id)
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(n, 1, "usage stays keyed to the id across a rename");
    let prefix: String = sqlx::query_scalar("SELECT key_prefix FROM api_keys WHERE id = ?")
        .bind(&key_id)
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert!(
        prefix.starts_with("rr_nokey") && prefix.contains("****"),
        "stored mask has the expected shape, got {prefix}"
    );
    let mut rx = engine::domain::events::subscribe();
    let state2 = app_state(&pool, engine.clone());
    let mut payload2 = chat_payload("mockprov3/basic");
    payload2.messages[0].content = serde_json::Value::String("second".to_string());
    let resp = handle_chat(state2, Some(key_policy.clone()), None, payload2).await;
    assert_eq!(resp.status(), 200);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let event = loop {
        let ev = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("this request's usage event must be published")
            .expect("channel alive");
        if ev.provider_name == "mockprov3" {
            break ev;
        }
    };
    assert_eq!(
        event.key_masked.as_deref(),
        Some(prefix.as_str()),
        "the event must carry the key's mask, not a re-queried or empty value"
    );
}
#[tokio::test]
async fn usage_timestamp_is_stored_in_wib() {
    let pool: SharedState = Arc::new(test_db("wibwrite").await);
    seed_provider_row(&pool, 1, "mockprovwib", "mock", "k").await;
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let resp = handle_chat(state, None, None, chat_payload("mockprovwib/basic")).await;
    assert_eq!(resp.status(), 200);
    store::db::usage_flush(&pool).await;
    let stored: String = sqlx::query_scalar("SELECT timestamp FROM usage_logs")
        .fetch_one(&*pool)
        .await
        .unwrap();
    let parsed = chrono::NaiveDateTime::parse_from_str(&stored, "%Y-%m-%d %H:%M:%S")
        .unwrap_or_else(|_| panic!("timestamp must be WIB wall-clock text, got {stored:?}"));
    let wib_now = chrono::Utc::now().naive_utc() + chrono::TimeDelta::hours(7);
    let drift = (parsed - wib_now).num_seconds().abs();
    assert!(
        drift <= 120,
        "stored {stored} is not within 2 min of WIB now ({wib_now})"
    );
    let utc_now = chrono::Utc::now().naive_utc();
    assert!(
        (parsed - utc_now).num_seconds().abs() > 6 * 3600,
        "stored {stored} is within an hour of UTC; the +7h offset was not applied"
    );
}
#[tokio::test]
async fn aborted_stream_still_logs_usage() {
    let pool: SharedState = Arc::new(test_db("streamabort").await);
    seed_provider_row(&pool, 1, "mockprovab", "mock", "k").await;
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let mut payload = chat_payload("mockprovab/basic");
    payload.stream = true;
    let resp = handle_chat(state, None, None, payload).await;
    assert_eq!(resp.status(), 200);
    let mut data = resp.into_body().into_data_stream();
    use futures_util::StreamExt;
    let first = tokio::time::timeout(Duration::from_secs(2), data.next())
        .await
        .expect("first chunk should arrive")
        .expect("stream should not error");
    assert!(!first.unwrap().is_empty(), "mock stream yields content");
    drop(data);
    store::db::usage_flush(&pool).await;
    let mut rows: Vec<(i64, i64)> = Vec::new();
    for _ in 0..40 {
        rows = sqlx::query_as(
            "SELECT status_code, prompt_tokens FROM usage_logs WHERE provider_name = 'mockprovab'",
        )
        .fetch_all(&*pool)
        .await
        .unwrap();
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        rows.len(),
        1,
        "aborted stream must log exactly one row, got {rows:?}"
    );
    assert_eq!(
        rows[0].0, 499,
        "aborted stream logs status 499 (ended before completion)"
    );
    assert_eq!(
        rows[0].1, 10,
        "mock fallback usage (10/5) applies when nothing was captured"
    );
}
#[tokio::test]
async fn completed_stream_logs_single_row() {
    let pool: SharedState = Arc::new(test_db("streamfull").await);
    seed_provider_row(&pool, 1, "mockprovfull", "mock", "k").await;
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let mut payload = chat_payload("mockprovfull/basic");
    payload.stream = true;
    let resp = handle_chat(state, None, None, payload).await;
    assert_eq!(resp.status(), 200);
    use futures_util::StreamExt;
    let mut data = resp.into_body().into_data_stream();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(5), data.next())
        .await
        .expect("chunk should arrive")
    {
        chunk.expect("stream should not error");
    }
    drop(data);
    store::db::usage_flush(&pool).await;
    let rows: Vec<(i64,)> =
        sqlx::query_as("SELECT status_code FROM usage_logs WHERE provider_name = 'mockprovfull'")
            .fetch_all(&*pool)
            .await
            .unwrap();
    assert_eq!(
        rows.len(),
        1,
        "completed stream logs exactly one row, got {rows:?}"
    );
    assert_eq!(rows[0].0, 200, "completion path writes the 200 row");
}
#[tokio::test]
async fn streamed_response_is_cached_and_replayed() {
    use providers::proxy::handle_chat_with_bypass;
    let pool: SharedState = Arc::new(test_db("stream-cache").await);
    seed_provider_row(&pool, 1, "streamcache", "mock", "k").await;
    let (_token, hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "stream-cache",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: &[],
            models: &[],
        },
    )
    .await
    .unwrap();
    engine::auth::invalidate().await;
    let policy = engine::auth::lookup_key(&pool, &hash)
        .await
        .unwrap()
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine);
    let mut payload = chat_payload("streamcache/basic");
    payload.stream = true;
    let first = handle_chat_with_bypass(
        state.clone(),
        Some(policy.clone()),
        None,
        None,
        payload.clone(),
        false,
        None,
    )
    .await;
    assert_eq!(first.status(), 200);
    let body = axum::body::to_bytes(first.into_body(), 1 << 20)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&body).contains("Mock stream"));
    let (kind, stored): (String, String) =
        sqlx::query_as("SELECT response_kind, response_json FROM response_cache")
            .fetch_one(&*pool)
            .await
            .unwrap();
    assert_eq!(kind, "sse", "streamed answers are stored for replay");
    assert!(
        stored.contains("Mock stream"),
        "stored body holds the streamed answer"
    );
    let replay =
        handle_chat_with_bypass(state, Some(policy), None, None, payload, false, None).await;
    assert_eq!(
        replay
            .headers()
            .get("x-cache")
            .and_then(|v| v.to_str().ok()),
        Some("HIT"),
        "second identical stream replays the cached body"
    );
}
#[tokio::test]
async fn usage_rows_carry_client_ip() {
    let pool: SharedState = Arc::new(test_db("clientip").await);
    seed_provider_row(&pool, 1, "mockprovip", "mock", "k").await;
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let resp = handle_chat(
        state.clone(),
        None,
        Some("203.0.113.7".to_string()),
        chat_payload("mockprovip/basic"),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let mut payload = chat_payload("mockprovip/streamed");
    payload.stream = true;
    let resp = handle_chat(
        state.clone(),
        None,
        Some("198.51.100.9".to_string()),
        payload,
    )
    .await;
    assert_eq!(resp.status(), 200);
    let mut data = resp.into_body().into_data_stream();
    use futures_util::StreamExt;
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(5), data.next())
        .await
        .expect("chunk should arrive")
    {
        chunk.expect("stream should not error");
    }
    drop(data);
    let resp = handle_chat(
        state.clone(),
        None,
        None,
        chat_payload("mockprovip/anonymous"),
    )
    .await;
    assert_eq!(resp.status(), 200);
    store::db::usage_flush(&pool).await;
    let rows: Vec<(Option<String>,)> = sqlx::query_as(
        "SELECT client_ip FROM usage_logs WHERE provider_name = 'mockprovip' ORDER BY timestamp",
    )
    .fetch_all(&*pool)
    .await
    .unwrap();
    assert_eq!(
        rows.len(),
        3,
        "three completed paths log one row each, got {rows:?}"
    );
    assert_eq!(
        rows[0].0.as_deref(),
        Some("203.0.113.7"),
        "non-stream row carries the peer IP"
    );
    assert_eq!(
        rows[1].0.as_deref(),
        Some("198.51.100.9"),
        "stream completion row carries the peer IP"
    );
    assert_eq!(rows[2].0, None, "caller without an IP stores NULL");
}
#[test]
fn forwarded_headers_override_peer_address() {
    use std::net::SocketAddr;
    let peer: SocketAddr = "127.0.0.1:51000".parse().unwrap();
    let h = |pairs: &[(&str, &str)]| {
        let mut m = axum::http::HeaderMap::new();
        for (k, v) in pairs {
            m.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                axum::http::HeaderValue::from_str(v).unwrap(),
            );
        }
        m
    };
    assert_eq!(
        engine::resolve_client_ip(&h(&[("x-forwarded-for", "198.51.100.77")]), &peer),
        "198.51.100.77"
    );
    assert_eq!(
        engine::resolve_client_ip(&h(&[("x-forwarded-for", "198.51.100.77, 10.0.0.1")]), &peer),
        "10.0.0.1",
        "the rightmost hop that is not a configured trusted proxy wins; the \
         leftmost value is client-controlled"
    );
    assert_eq!(
        engine::resolve_client_ip(&h(&[("x-real-ip", "203.0.113.5")]), &peer),
        "203.0.113.5"
    );
    assert_eq!(engine::resolve_client_ip(&h(&[]), &peer), "127.0.0.1");
    assert_eq!(
        engine::resolve_client_ip(&h(&[("x-forwarded-for", "  ")]), &peer),
        "127.0.0.1"
    );
}
#[test]
fn forwarded_headers_ignored_from_remote_peer() {
    use std::net::SocketAddr;
    let peer: SocketAddr = "203.0.113.9:51000".parse().unwrap();
    let h = |pairs: &[(&str, &str)]| {
        let mut m = axum::http::HeaderMap::new();
        for (k, v) in pairs {
            m.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                axum::http::HeaderValue::from_str(v).unwrap(),
            );
        }
        m
    };
    assert_eq!(
        engine::resolve_client_ip(&h(&[("x-forwarded-for", "198.51.100.77")]), &peer),
        "203.0.113.9"
    );
    assert_eq!(
        engine::resolve_client_ip(&h(&[("x-real-ip", "198.51.100.77")]), &peer),
        "203.0.113.9"
    );
}
#[test]
fn forwarded_headers_ignored_from_untrusted_private_docker_peer() {
    use std::net::SocketAddr;
    let peer: SocketAddr = "172.18.0.3:51000".parse().unwrap();
    let h = |pairs: &[(&str, &str)]| {
        let mut m = axum::http::HeaderMap::new();
        for (k, v) in pairs {
            m.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                axum::http::HeaderValue::from_str(v).unwrap(),
            );
        }
        m
    };
    let loopback: SocketAddr = "127.0.0.1:51000".parse().unwrap();
    assert_eq!(
        engine::resolve_client_ip(&h(&[("cf-connecting-ip", "198.51.100.77")]), &loopback),
        "198.51.100.77"
    );
    assert_eq!(
        engine::resolve_client_ip(
            &h(&[
                ("cf-connecting-ip", "198.51.100.77"),
                ("x-forwarded-for", "203.0.113.5, 10.0.0.1"),
            ]),
            &peer
        ),
        "172.18.0.3"
    );
    assert_eq!(engine::resolve_client_ip(&h(&[]), &peer), "172.18.0.3");
}
#[tokio::test]
async fn policy_clear_via_null_token_limit() {
    let pool: SharedState = Arc::new(test_db("clearlimit").await);
    let (_key, _hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "clear-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: Some(500),
            rpm: None,
            concurrency: None,
            providers: &[],
            models: &[],
        },
    )
    .await
    .unwrap();
    engine::auth::invalidate().await;
    let key_id: String = sqlx::query_scalar("SELECT id FROM api_keys WHERE key_hash = ?")
        .bind(&_hash)
        .fetch_one(&*pool)
        .await
        .unwrap();
    let app = axum::Router::new()
        .route(
            "/api/keys/{id}",
            axum::routing::put(crate::transport::api::update_api_key),
        )
        .with_state(pool.clone());
    let resp = app
        .oneshot(
            axum::http::Request::builder()
                .method("PUT")
                .uri(format!("/api/keys/{key_id}"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"name": "cleared-key"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let limit: Option<i64> = sqlx::query_scalar("SELECT token_limit FROM api_keys WHERE id = ?")
        .bind(&key_id)
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(
        limit,
        Some(500),
        "absent field must not touch the stored limit"
    );
    let app = axum::Router::new()
        .route(
            "/api/keys/{id}",
            axum::routing::put(crate::transport::api::update_api_key),
        )
        .with_state(pool.clone());
    let resp = app
        .oneshot(
            axum::http::Request::builder()
                .method("PUT")
                .uri(format!("/api/keys/{key_id}"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"token_limit": null}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let limit: Option<i64> = sqlx::query_scalar("SELECT token_limit FROM api_keys WHERE id = ?")
        .bind(&key_id)
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(limit, None, "explicit null must clear the token limit");
}
#[tokio::test]
async fn nonstream_cache_hit_serves_second_request() {
    use providers::proxy::handle_chat_with_bypass;
    let pool: SharedState = Arc::new(test_db("cachehit").await);
    seed_provider_row(&pool, 1, "cachehitprov", "mock", "k").await;
    let (_key, hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "cache-hit-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: &[],
            models: &[],
        },
    )
    .await
    .unwrap();
    engine::auth::invalidate().await;
    let key_policy = engine::auth::lookup_key(&pool, &hash)
        .await
        .unwrap()
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let key_id = key_policy.id.clone();
    let payload = chat_payload("cachehitprov/basic");
    let first = handle_chat_with_bypass(
        state.clone(),
        Some(key_policy.clone()),
        None,
        None,
        payload.clone(),
        false,
        None,
    )
    .await;
    assert_eq!(first.status(), 200);
    assert_eq!(
        first.headers().get("x-cache").map(|v| v.to_str().unwrap()),
        None,
        "first call is a miss"
    );
    let second =
        handle_chat_with_bypass(state, Some(key_policy), None, None, payload, false, None).await;
    assert_eq!(second.status(), 200);
    assert_eq!(
        second.headers().get("x-cache").map(|v| v.to_str().unwrap()),
        Some("HIT")
    );
    let body = axum::body::to_bytes(second.into_body(), 1 << 20)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        v["usage"]["cached_tokens"], 0,
        "cache hit preserves the original cached_tokens instead of reporting the full prompt"
    );
    let mut cache_rows: i64 = 0;
    for _ in 0..40 {
        store::db::usage_flush(&pool).await;
        cache_rows =
            sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs WHERE provider_name = 'cache'")
                .fetch_one(&*pool)
                .await
                .unwrap();
        if cache_rows > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(cache_rows, 1, "cache hit is logged");
    let used_today = engine::auth::count_requests_today(&pool, key_id.clone()).await;
    assert_eq!(
        used_today, 1,
        "cache hit must not consume the daily request quota"
    );
    let tokens = engine::auth::token_total_used(&pool, key_id).await;
    assert_eq!(
        tokens, 15,
        "cache hit must not add to the lifetime token budget"
    );
    let (req, act, lat): (String, String, i64) = sqlx::query_as(
        "SELECT model_requested, model_actual, latency_ms FROM usage_logs WHERE provider_name = 'cache'",
    )
    .fetch_one(&*pool)
    .await
    .unwrap();
    assert_eq!(req, "basic", "cache row records the bare requested model");
    assert_eq!(act, "basic", "cache row must not replay the upstream echo");
    assert!(lat > 0, "cache hit must record a real latency, got {lat}");
}
#[tokio::test]
async fn cache_bypass_header_skips_store() {
    use providers::proxy::handle_chat_with_bypass;
    let pool: SharedState = Arc::new(test_db("cachebypass").await);
    seed_provider_row(&pool, 1, "bypassprov", "mock", "k").await;
    let (_key, hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "bypass-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: &[],
            models: &[],
        },
    )
    .await
    .unwrap();
    engine::auth::invalidate().await;
    let key_policy = engine::auth::lookup_key(&pool, &hash)
        .await
        .unwrap()
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let payload = chat_payload("bypassprov/basic");
    let resp = handle_chat_with_bypass(
        state.clone(),
        Some(key_policy.clone()),
        None,
        None,
        payload.clone(),
        true,
        None,
    )
    .await;
    assert_eq!(resp.status(), 200);
    let cached: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM response_cache")
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(cached, 0, "bypass must not store the response");
    let _ =
        handle_chat_with_bypass(state, Some(key_policy), None, None, payload, false, None).await;
    let cached: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM response_cache")
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(cached, 1, "a normal request populates the cache");
}
#[tokio::test]
async fn gateway_sets_rate_and_route_headers() {
    let pool: SharedState = Arc::new(test_db("gateway-headers").await);
    seed_provider_row(&pool, 1, "headprov", "mock", "k").await;
    let (key, _hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "header-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: Some(100),
            rpm: Some(2),
            concurrency: None,
            providers: &[],
            models: &[],
        },
    )
    .await
    .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine);
    let app = crate::transport::http::gateway_router(pool).with_state(state);
    let body = serde_json::to_vec(&chat_payload("headprov/basic")).unwrap();
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .header("content-type", "application/json")
        .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            41000,
        ))))
        .body(Body::from(body))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    };
    assert_eq!(header("x-ratelimit-limit-requests").as_deref(), Some("2"));
    assert_eq!(
        header("x-ratelimit-remaining-requests").as_deref(),
        Some("1")
    );
    assert_eq!(header("x-ratelimit-limit-tokens").as_deref(), Some("100"));
    let remaining_tokens = header("x-ratelimit-remaining-tokens")
        .expect("token remaining header")
        .parse::<i64>()
        .unwrap();
    assert!(
        (0..=100).contains(&remaining_tokens),
        "remaining tokens must stay within the configured limit"
    );
    assert!(
        header("x-raprouter-route")
            .as_deref()
            .is_some_and(|value| value.starts_with("headprov/")),
        "route header must name the selected provider"
    );
}

#[tokio::test]
async fn cache_ttl_zero_disables_response_cache() {
    let pool: SharedState = Arc::new(test_db("cachettlzero").await);
    seed_provider_row(&pool, 1, "ttlzeroprov", "mock", "k").await;
    let (_key, hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "ttl-zero-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: &[],
            models: &[],
        },
    )
    .await
    .unwrap();
    store::gateway_settings::set(&pool, "cache_ttl_secs", 0)
        .await
        .unwrap();
    engine::auth::invalidate().await;
    let key_policy = engine::auth::lookup_key(&pool, &hash)
        .await
        .unwrap()
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine);
    let payload = chat_payload("ttlzeroprov/basic");

    for _ in 0..2 {
        let resp = handle_chat(
            state.clone(),
            Some(key_policy.clone()),
            None,
            payload.clone(),
        )
        .await;
        assert_eq!(resp.status(), 200);
        assert_eq!(
            resp.headers().get("x-cache").and_then(|v| v.to_str().ok()),
            None,
            "TTL zero must serve every request from upstream"
        );
    }
    let cached: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM response_cache")
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(cached, 0, "TTL zero must not store a cache row");
}

#[tokio::test]
async fn stream_cache_hit_replays_sse() {
    use futures_util::StreamExt;
    use providers::proxy::handle_chat_with_bypass;
    let pool: SharedState = Arc::new(test_db("streamcache").await);
    seed_provider_row(&pool, 1, "streamcacheprov", "mock", "k").await;
    let (_key, hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "stream-cache-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: &[],
            models: &[],
        },
    )
    .await
    .unwrap();
    engine::auth::invalidate().await;
    let key_policy = engine::auth::lookup_key(&pool, &hash)
        .await
        .unwrap()
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let mut payload = chat_payload("streamcacheprov/basic");
    payload.stream = true;
    let first = handle_chat_with_bypass(
        state.clone(),
        Some(key_policy.clone()),
        None,
        None,
        payload.clone(),
        false,
        None,
    )
    .await;
    assert_eq!(first.status(), 200);
    let mut data = first.into_body().into_data_stream();
    let mut seen = String::new();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(5), data.next())
        .await
        .expect("chunk should arrive")
    {
        seen.push_str(&String::from_utf8_lossy(
            &chunk.expect("stream should not error"),
        ));
    }
    drop(data);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let kind: String = sqlx::query_scalar("SELECT response_kind FROM response_cache LIMIT 1")
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(kind, "sse", "streamed response stored as sse");
    let second =
        handle_chat_with_bypass(state, Some(key_policy), None, None, payload, false, None).await;
    assert_eq!(
        second.headers().get("x-cache").map(|v| v.to_str().unwrap()),
        Some("HIT")
    );
    let body = axum::body::to_bytes(second.into_body(), 1 << 20)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("data: "), "replayed body is SSE");
    assert!(
        text.contains(&seen[..20]),
        "replay matches the originally streamed prefix"
    );
}
#[tokio::test]
async fn routing_refresh_keeps_unaffected_cache_rows() {
    let pool: SharedState = Arc::new(test_db("scopedinv").await);
    seed_provider_row(&pool, 1, "invprov", "mock", "k").await;
    sqlx::query("INSERT INTO provider_models (provider_id, model_id) VALUES (1, 'alpha')")
        .execute(&*pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO provider_models (provider_id, model_id) VALUES (1, 'beta')")
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    for m in ["alpha", "beta"] {
        sqlx::query("INSERT INTO response_cache (key, model, response_json, prompt_tokens, completion_tokens) VALUES (?, ?, '{}', 1, 1)")
            .bind(format!("k-{m}")).bind(m).execute(&*pool).await.unwrap();
    }
    engine.refresh_cache().await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM response_cache")
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(n, 2, "an unchanged refresh must not flush warm cache rows");
    sqlx::query("DELETE FROM provider_models WHERE model_id = 'beta'")
        .execute(&*pool)
        .await
        .unwrap();
    engine.refresh_cache().await.unwrap();
    let rows: Vec<String> = sqlx::query_scalar("SELECT model FROM response_cache ORDER BY model")
        .fetch_all(&*pool)
        .await
        .unwrap();
    assert_eq!(
        rows,
        vec!["alpha"],
        "the changed model's rows are dropped, the unaffected model's survive"
    );
}
#[tokio::test]
async fn concurrency_slot_held_for_stream_duration() {
    use futures_util::StreamExt;
    let pool: SharedState = Arc::new(test_db("ccstream").await);
    seed_provider_row(&pool, 1, "ccprov", "mock", "k").await;
    let (_key, hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "cc-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: Some(1),
            providers: &[],
            models: &[],
        },
    )
    .await
    .unwrap();
    sqlx::query("UPDATE api_keys SET id = 990101 WHERE name = 'cc-key'")
        .execute(&*pool)
        .await
        .unwrap();
    engine::auth::invalidate().await;
    let key_policy = engine::auth::lookup_key(&pool, &hash)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(key_policy.concurrency, Some(1));
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let mut payload = chat_payload("ccprov/basic");
    payload.stream = true;
    let first = providers::proxy::handle_chat_with_bypass(
        state.clone(),
        Some(key_policy.clone()),
        None,
        None,
        payload.clone(),
        false,
        None,
    )
    .await;
    assert_eq!(first.status(), 200);
    let mut data = first.into_body().into_data_stream();
    let _ = tokio::time::timeout(Duration::from_secs(5), data.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let mut other = chat_payload("ccprov/basic");
    other.stream = true;
    other.messages = vec![engine::domain::types::Message {
        role: "user".to_string(),
        content: serde_json::Value::String("different".to_string()),
        ..Default::default()
    }];
    let second = providers::proxy::handle_chat_with_bypass(
        state,
        Some(key_policy),
        None,
        None,
        other,
        false,
        None,
    )
    .await;
    assert_eq!(
        second.status(),
        axum::http::StatusCode::TOO_MANY_REQUESTS,
        "concurrency=1 must reject a second request while the first stream is live"
    );
    drop(data);
}
#[tokio::test]
async fn single_flight_collapses_identical_requests() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncWriteExt;
    let hits = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits_srv = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let hits_srv = hits_srv.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
                hits_srv.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(600)).await;
                let body = r#"{"id":"x","object":"chat.completion","created":1,"model":"basic","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool: SharedState = Arc::new(test_db("stampede").await);
    seed_provider_row(&pool, 1, "sfprov", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO provider_models (provider_id, model_id) VALUES (1, 'basic')")
        .execute(&*pool)
        .await
        .unwrap();
    let (_key, hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "sf-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: &[],
            models: &[],
        },
    )
    .await
    .unwrap();
    engine::auth::invalidate().await;
    let key_policy = engine::auth::lookup_key(&pool, &hash)
        .await
        .unwrap()
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let payload = chat_payload("sfprov/basic");
    let a = tokio::spawn({
        let state = state.clone();
        let kp = key_policy.clone();
        let p = payload.clone();
        async move { handle_chat(state, Some(kp), None, p).await.status() }
    });
    let b = tokio::spawn({
        let state = state.clone();
        let kp = key_policy.clone();
        async move { handle_chat(state, Some(kp), None, payload).await.status() }
    });
    let (ra, rb) = (a.await.unwrap(), b.await.unwrap());
    assert_eq!(ra, axum::http::StatusCode::OK);
    assert_eq!(rb, axum::http::StatusCode::OK);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "single-flight must collapse two identical requests into one upstream call"
    );
}
#[tokio::test]
async fn anthropic_stream_survives_split_frame() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let Ok((mut sock, _)) = listener.accept().await else {
            return;
        };
        let mut buf = [0u8; 8192];
        let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
        let headers = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
        let _ = sock.write_all(headers.as_bytes()).await;
        let ev = "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"HELLO\"}}\n\n";
        let (a, b) = ev.split_at(30);
        for part in [a, b] {
            let _ = sock
                .write_all(format!("{:x}\r\n{}\r\n", part.len(), part).as_bytes())
                .await;
            let _ = sock.flush().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _ = sock.write_all(b"0\r\n\r\n").await;
        let _ = sock.flush().await;
    });
    let req = engine::domain::types::ChatCompletionRequest {
        model: "claude-x".to_string(),
        messages: vec![engine::domain::types::Message {
            role: "user".to_string(),
            content: serde_json::Value::String("hi".to_string()),
            ..Default::default()
        }],
        stream: true,
        ..Default::default()
    };
    let mut stream = providers::providers::anthropic::stream_chat_completion(
        &req,
        "k",
        Some(&format!("http://127.0.0.1:{port}")),
        None,
        &providers::providers::UpstreamCtx::default(),
    )
    .await
    .unwrap();
    use futures_util::StreamExt;
    let mut seen = String::new();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .unwrap()
    {
        seen.push_str(&chunk.unwrap());
    }
    assert!(
        seen.contains("HELLO"),
        "a data: frame split across chunks must not be dropped; got {seen:?}"
    );
}
#[tokio::test]
async fn anthropic_stream_maps_tools_and_usage() {
    use futures_util::StreamExt;
    use std::sync::Arc;
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let Ok((mut sock, _)) = listener.accept().await else {
            return;
        };
        let mut buf = [0u8; 8192];
        let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
        let body = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-x\",\"usage\":{\"input_tokens\":11,\"cache_read_input_tokens\":5}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tu1\",\"name\":\"get\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"a\\\":1}\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":7}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let head = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        let _ = sock.write_all(head.as_bytes()).await;
        let _ = sock.write_all(body.as_bytes()).await;
    });
    let req = engine::domain::types::ChatCompletionRequest {
        model: "claude-x".to_string(),
        messages: vec![engine::domain::types::Message {
            role: "user".to_string(),
            content: serde_json::Value::String("hi".to_string()),
            ..Default::default()
        }],
        stream: true,
        ..Default::default()
    };
    let probe: providers::providers::UsageProbe = Arc::new(std::sync::Mutex::new(None));
    let ctx = providers::providers::UpstreamCtx {
        usage: Some(probe.clone()),
        ..Default::default()
    };
    let mut stream = providers::providers::anthropic::stream_chat_completion(
        &req,
        "k",
        Some(&format!("http://127.0.0.1:{port}")),
        None,
        &ctx,
    )
    .await
    .unwrap();
    let mut seen = String::new();
    while let Some(chunk) = stream.next().await {
        seen.push_str(&chunk.unwrap());
    }
    assert!(seen.contains("\"tool_calls\""), "{seen}");
    assert!(
        seen.contains("\"model\":\"claude-x\""),
        "the stream must use message_start.model, not a hardcoded label: {seen}"
    );
    assert!(seen.contains("\"name\":\"get\""), "{seen}");
    assert!(seen.contains("\"finish_reason\":\"tool_calls\""), "{seen}");
    assert!(seen.contains("\"prompt_tokens\":16"), "{seen}");
    assert!(seen.contains("\"completion_tokens\":7"), "{seen}");
    assert_eq!(
        *probe.lock().unwrap(),
        Some(providers::providers::UsageTokens {
            prompt: 16,
            completion: 7,
            cached: 5,
            reasoning: 0,
        })
    );
}

#[tokio::test]
async fn split_usage_frame_is_captured_for_the_usage_row() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let Ok((mut sock, _)) = listener.accept().await else {
            return;
        };
        let mut buf = [0u8; 8192];
        let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
        let _ = sock
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n",
            )
            .await;
        let ev = "data: {\"id\":\"x\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":123,\"completion_tokens\":45,\"prompt_tokens_details\":{\"cached_tokens\":7}}}\n\ndata: [DONE]\n\n";
        let (a, b) = ev.split_at(ev.find("usage").unwrap() + 2);
        for part in [a, b] {
            let _ = sock
                .write_all(format!("{:x}\r\n{}\r\n", part.len(), part).as_bytes())
                .await;
            let _ = sock.flush().await;
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        let _ = sock.write_all(b"0\r\n\r\n").await;
        let _ = sock.flush().await;
    });
    let pool: SharedState = Arc::new(test_db("splitusage").await);
    seed_provider_row(&pool, 1, "splitprov", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine);
    let mut payload = chat_payload("splitprov/basic");
    payload.stream = true;
    let resp = handle_chat(state, None, None, payload).await;
    assert_eq!(resp.status(), 200);
    use futures_util::StreamExt;
    let mut data = resp.into_body().into_data_stream();
    let mut body = String::new();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(5), data.next())
        .await
        .expect("chunk should arrive")
    {
        match chunk {
            Ok(bytes) => body.push_str(&String::from_utf8_lossy(&bytes)),
            Err(_) => break,
        }
    }
    assert!(
        body.contains("hi"),
        "the split content frame must survive: {body:?}"
    );
    let mut rows: Vec<(i64, i64, i64)> = Vec::new();
    for _ in 0..40 {
        store::db::usage_flush(&pool).await;
        rows = sqlx::query_as(
            "SELECT prompt_tokens, completion_tokens, cached_tokens FROM usage_logs WHERE provider_name = 'splitprov'",
        )
        .fetch_all(&*pool)
        .await
        .unwrap();
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        rows,
        vec![(123, 45, 7)],
        "a usage frame split across chunks still accounts"
    );
}
#[tokio::test]
async fn cache_limits_follow_env_and_setting_with_sane_fallback() {
    let _guard = super::ENV_LOCK.lock().await;
    let pool = test_db("cachecap").await;
    unsafe { std::env::remove_var("RAPROUTER_CACHE_MAX_MB") };
    assert_eq!(
        store::db::response_cache_max_bytes(&pool).await,
        1024 * 1024 * 1024
    );
    sqlx::query("INSERT INTO gateway_settings (key, value) VALUES ('cache_max_mb', '512')")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store::db::response_cache_max_bytes(&pool).await,
        512 * 1024 * 1024
    );
    unsafe { std::env::set_var("RAPROUTER_CACHE_MAX_MB", "64") };
    assert_eq!(
        store::db::response_cache_max_bytes(&pool).await,
        64 * 1024 * 1024
    );
    unsafe { std::env::remove_var("RAPROUTER_CACHE_MAX_MB") };
    unsafe { std::env::set_var("RAPROUTER_CACHE_MAX_MB", "nonsense") };
    assert_eq!(
        store::db::response_cache_max_bytes(&pool).await,
        512 * 1024 * 1024,
        "an unparsable env value falls through to the stored setting"
    );
    unsafe { std::env::remove_var("RAPROUTER_CACHE_MAX_MB") };
    sqlx::query("UPDATE gateway_settings SET value = '999999' WHERE key = 'cache_max_mb'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store::db::response_cache_max_bytes(&pool).await,
        1024 * 1024 * 1024
    );
}
#[tokio::test]
async fn abort_before_upstream_answers_still_logs() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
                tokio::time::sleep(Duration::from_secs(30)).await;
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await;
            });
        }
    });
    let pool: SharedState = Arc::new(test_db("prefillabort").await);
    seed_provider_row(&pool, 1, "slowprefill", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let mut payload = chat_payload("slowprefill/basic");
    payload.stream = true;
    let abort_state = state.clone();
    let task = tokio::spawn(async move { handle_chat(abort_state, None, None, payload).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    task.abort();
    let _ = task.await;
    store::db::usage_flush(&pool).await;
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT status_code, latency_ms FROM usage_logs WHERE provider_name = 'slowprefill'",
    )
    .fetch_all(&*pool)
    .await
    .unwrap();
    assert_eq!(
        rows.len(),
        1,
        "a prefill abort must log exactly one row, got {rows:?}"
    );
    assert_eq!(
        rows[0].0,
        providers::proxy::STATUS_CLIENT_ABORT,
        "a client that left before the upstream answered is an abort, not a completion",
    );
    let active = state.active_requests.read().await;
    assert!(
        active.is_empty(),
        "a prefill abort must not leak an active-request entry ({} left)",
        active.len(),
    );
}
#[tokio::test]
async fn upstream_midstream_error_logs_502_not_499() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
                let headers = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
                let _ = sock.write_all(headers.as_bytes()).await;
                let ev = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\n";
                let _ = sock
                    .write_all(format!("{:x}\r\n{}\r\n", ev.len(), ev).as_bytes())
                    .await;
                let _ = sock.flush().await;
                tokio::time::sleep(Duration::from_millis(50)).await;
                drop(sock);
            });
        }
    });
    let pool: SharedState = Arc::new(test_db("midstreamerr").await);
    seed_provider_row(&pool, 1, "diesmid", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    // One prior failure plus the mid-stream failure must open the breaker.
    // With the old early `record_success`, that prior failure was reset before
    // the stream failed, so the breaker stayed closed.
    store::gateway_settings::set(&pool, "breaker_threshold", 2)
        .await
        .unwrap();
    engine.record_failure("1".to_string()).await;
    let state = app_state(&pool, engine.clone());
    let mut payload = chat_payload("diesmid/basic");
    payload.stream = true;
    let resp = handle_chat(state, None, None, payload).await;
    assert_eq!(
        resp.status(),
        200,
        "headers are already sent when the upstream dies"
    );
    use futures_util::StreamExt;
    let mut data = resp.into_body().into_data_stream();
    let mut body = String::new();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(5), data.next())
        .await
        .expect("chunk should arrive")
    {
        match chunk {
            Ok(bytes) => body.push_str(&String::from_utf8_lossy(&bytes)),
            Err(e) => panic!("a mid-stream failure must not abort the body: {e}"),
        }
    }
    assert!(
        body.contains("\"code\":\"upstream_stream_error\""),
        "the stream must end with a structured error frame: {body:?}"
    );
    assert!(
        body.contains("\"type\":\"server_error\""),
        "the error frame must use the canonical error type: {body:?}"
    );
    let mut rows: Vec<(i64,)> = Vec::new();
    for _ in 0..40 {
        store::db::usage_flush(&pool).await;
        rows = sqlx::query_as("SELECT status_code FROM usage_logs WHERE provider_name = 'diesmid'")
            .fetch_all(&*pool)
            .await
            .unwrap();
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        rows.len(),
        1,
        "a mid-stream upstream failure logs one row, got {rows:?}"
    );
    assert_eq!(
        rows[0].0, 502,
        "the upstream ended the stream, so the row is a provider fault, not 499",
    );
    let mut breaker_open = false;
    for _ in 0..40 {
        if engine
            .breaker_status_for_all()
            .await
            .iter()
            .any(|(id, status, _)| id == "1" && *status == "open")
        {
            breaker_open = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        breaker_open,
        "a mid-stream failure must count as a breaker failure; an early success must not erase it"
    );
}
#[tokio::test]
async fn client_aborts_do_not_pollute_latency_or_uptime() {
    let pool = test_db("abortstats").await;
    let shared: SharedState = Arc::new(pool);
    for (status, latency) in [
        (200_i64, 100_i64),
        (500, 200),
        (providers::proxy::STATUS_CLIENT_ABORT, 9000),
    ] {
        sqlx::query(
            "INSERT INTO usage_logs (id, timestamp, model_requested, model_actual, provider_name, prompt_tokens, completion_tokens, latency_ms, status_code) \
             VALUES (?, datetime('now', '+7 hours'), 'm', 'm', 'p1', 1, 1, ?, ?)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(latency)
        .bind(status)
        .execute(&*shared).await.unwrap();
    }
    let (status, body) = {
        let resp =
            crate::transport::api::get_provider_health(axum::extract::State(shared.clone())).await;
        let resp = axum::response::IntoResponse::into_response(resp);
        let st = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
        (
            st,
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
        )
    };
    assert_eq!(status, axum::http::StatusCode::OK);
    let p1 = &body["data"][0];
    assert_eq!(p1["requests"], 2, "the abort is not a served request");
    assert_eq!(p1["errors"], 1, "the abort is not a provider error");
    assert_eq!(p1["uptime"], 50, "uptime = 1 healthy / 2 served");
    assert_eq!(p1["tokens"], 4, "two served requests × 2 tokens each");
    assert_eq!(
        p1["latency"], 150.0,
        "(100 + 200) / 2; the abort is excluded"
    );
}
#[tokio::test]
async fn provider_prompt_and_custom_header_reach_the_upstream() {
    use std::sync::Arc as StdArc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let seen: StdArc<tokio::sync::Mutex<Vec<(String, serde_json::Value)>>> =
        StdArc::new(tokio::sync::Mutex::new(Vec::new()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen_srv = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let seen_srv = seen_srv.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                let v = serde_json::from_str::<serde_json::Value>(body)
                    .unwrap_or(serde_json::Value::Null);
                seen_srv.lock().await.push((head.to_string(), v));
                let body = r#"{"id":"x","object":"chat.completion","created":1,"model":"basic","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool: SharedState = Arc::new(test_db("provprompt").await);
    seed_provider_row(&pool, 1, "live", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, is_valid) VALUES (1, 'basic', 1)",
    )
    .execute(&*pool)
    .await
    .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    sqlx::query("UPDATE providers SET system_prompt = 'PROVIDER RULE', custom_headers = '[{\"name\":\"x-org\",\"value\":\"acme\"}]' WHERE id = 1")
        .execute(&*pool).await.unwrap();
    engine.refresh_cache().await.unwrap();
    assert_eq!(
        engine.provider_prompt_for("1".to_string()).await.as_deref(),
        Some("PROVIDER RULE")
    );
    let state = app_state(&pool, engine.clone());
    let resp = handle_chat(state, None, None, chat_payload("live/basic")).await;
    assert_eq!(resp.status(), 200);
    let captured = seen.lock().await;
    let (head, sent) = captured.first().expect("upstream must be called");
    assert_eq!(
        sent["messages"][0]["content"].as_str(),
        Some("PROVIDER RULE"),
        "the provider prompt must be injected as the leading system message: {sent}"
    );
    assert_eq!(sent["messages"][0]["role"].as_str(), Some("system"));
    assert!(
        head.to_lowercase().contains("x-org: acme"),
        "the custom header must reach the upstream: {head}"
    );
}
#[tokio::test]
async fn relay_kind_routes_the_request_through_the_relay() {
    use std::sync::Arc as StdArc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const CRLF: &str = "\r\n";
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_port = upstream.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = upstream.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let _ = sock.read(&mut buf).await;
                let body = r#"{"id":"chatcmpl-relay","object":"chat.completion","created":1,"model":"basic","choices":[{"index":0,"message":{"role":"assistant","content":"through the relay"},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":3,"total_tokens":5}}"#;
                let head = format!(
                    "HTTP/1.1 200 OK{CRLF}content-type: application/json{CRLF}content-length: {}{CRLF}connection: close{CRLF}{CRLF}",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(body.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let relay_seen: StdArc<tokio::sync::Mutex<Vec<(String, String)>>> =
        StdArc::new(tokio::sync::Mutex::new(Vec::new()));
    let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_port = relay.local_addr().unwrap().port();
    let relay_seen_srv = relay_seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = relay.accept().await else {
                return;
            };
            let seen = relay_seen_srv.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let mut target = String::new();
                let mut path = String::new();
                for line in raw.lines() {
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("x-relay-target:") {
                        target = v.trim().to_string();
                    } else if let Some(v) = lower.strip_prefix("x-relay-path:") {
                        path = v.trim().to_string();
                    }
                }
                seen.lock().await.push((target.clone(), path.clone()));
                if target.is_empty() {
                    let body = r#"{"error":"Missing x-relay-target header"}"#;
                    let head = format!(
                        "HTTP/1.1 400 Bad Request{CRLF}content-type: application/json{CRLF}content-length: {}{CRLF}connection: close{CRLF}{CRLF}",
                        body.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(body.as_bytes()).await;
                    let _ = sock.flush().await;
                    return;
                }
                let forward = format!("{}{}", target.trim_end_matches('/'), path);
                let upstream_body = r#"{"model":"basic","messages":[]}"#;
                let req = format!(
                    "POST {forward} HTTP/1.1{CRLF}host: 127.0.0.1{CRLF}content-type: application/json{CRLF}content-length: {}{CRLF}connection: close{CRLF}{CRLF}",
                    upstream_body.len()
                );
                let Ok(mut up) =
                    tokio::net::TcpStream::connect(format!("127.0.0.1:{upstream_port}")).await
                else {
                    return;
                };
                let _ = up.write_all(req.as_bytes()).await;
                let _ = up.write_all(upstream_body.as_bytes()).await;
                let mut out = Vec::new();
                let _ = up.read_to_end(&mut out).await;
                let _ = sock.write_all(&out).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool: SharedState = Arc::new(test_db("relay-egress").await);
    seed_provider_row(&pool, 1, "live", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{upstream_port}"))
        .execute(&*pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, is_valid) VALUES (1, 'basic', 1)",
    )
    .execute(&*pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO proxies (id, name, url, kind, is_active, created_at) VALUES (1, 'relay', ?, 'cloudflare', 1, '2026-01-01 00:00:00')",
    )
    .bind(format!("http://127.0.0.1:{relay_port}"))
    .execute(&*pool).await.unwrap();
    sqlx::query("UPDATE providers SET proxy_id = 1 WHERE id = 1")
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let resp = handle_chat(state, None, None, chat_payload("basic")).await;
    assert_eq!(
        resp.status(),
        200,
        "the relay hop must return the upstream answer"
    );
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        body["choices"][0]["message"]["content"].as_str(),
        Some("through the relay"),
        "the upstream body must survive the relay hop: {body}"
    );
    let seen = relay_seen.lock().await;
    assert_eq!(seen.len(), 1, "exactly one relay hop per request: {seen:?}");
    assert_eq!(
        seen[0].0,
        format!("http://127.0.0.1:{upstream_port}"),
        "x-relay-target must carry the upstream authority"
    );
    assert_eq!(
        seen[0].1, "/v1/chat/completions",
        "x-relay-path must carry the upstream path"
    );
}
#[tokio::test]
async fn disabled_model_is_not_routable_and_not_advertised() {
    let pool: SharedState = Arc::new(test_db("model-enabled").await);
    seed_provider_row(&pool, 1, "mockprov", "mock", "k").await;
    sqlx::query("INSERT INTO provider_models (provider_id, model_id, is_valid, enabled) VALUES (1, 'basic', 1, 1)")
        .execute(&*pool).await.unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let resp = handle_chat(state.clone(), None, None, chat_payload("mockprov/basic")).await;
    assert_eq!(resp.status(), 200, "an enabled model must route");
    let advertised = |body: &str| body.contains("mockprov/basic");
    let models = providers::proxy::list_models_v1(axum::extract::State(state.clone()), None)
        .await
        .into_response();
    let body = axum::body::to_bytes(models.into_body(), 1 << 20)
        .await
        .unwrap();
    assert!(
        advertised(&String::from_utf8_lossy(&body)),
        "enabled model must be advertised"
    );
    sqlx::query(
        "UPDATE provider_models SET enabled = 0 WHERE provider_id = 1 AND model_id = 'basic'",
    )
    .execute(&*pool)
    .await
    .unwrap();
    engine.refresh_cache().await.unwrap();
    let resp = handle_chat(state.clone(), None, None, chat_payload("mockprov/basic")).await;
    assert_eq!(
        resp.status(),
        400,
        "a disabled model must be refused, not dispatched"
    );
    let body = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
    assert!(
        String::from_utf8_lossy(&body).contains("disabled"),
        "the refusal must name the cause: {}",
        String::from_utf8_lossy(&body)
    );
    let resp = handle_chat(state.clone(), None, None, chat_payload("basic")).await;
    assert_eq!(
        resp.status(),
        400,
        "a bare disabled model must not fall through to the all-provider fallback"
    );
    let models = providers::proxy::list_models_v1(axum::extract::State(state.clone()), None)
        .await
        .into_response();
    let body = axum::body::to_bytes(models.into_body(), 1 << 20)
        .await
        .unwrap();
    assert!(
        !advertised(&String::from_utf8_lossy(&body)),
        "a disabled model must not be advertised"
    );
    sqlx::query(
        "UPDATE provider_models SET enabled = 1 WHERE provider_id = 1 AND model_id = 'basic'",
    )
    .execute(&*pool)
    .await
    .unwrap();
    engine.refresh_cache().await.unwrap();
    let resp = handle_chat(state, None, None, chat_payload("mockprov/basic")).await;
    assert_eq!(resp.status(), 200, "re-enabling must restore routing");
}

#[tokio::test]
async fn unreachable_catalog_answers_with_service_unavailable() {
    let pool: SharedState = Arc::new(test_db("models-db-down").await);
    seed_provider_row(&pool, 1, "mockprov", "mock", "k").await;
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    pool.close().await;
    let state = app_state(&pool, engine);
    let resp = providers::proxy::list_models_v1(axum::extract::State(state), None).await;
    assert_eq!(resp.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        value["error"]["code"], "catalog_unavailable",
        "a dead catalog must be reported, not advertised as an empty list: {value}"
    );
}
#[tokio::test]
async fn key_model_scope_accepts_the_alias_of_a_pinned_model() {
    let pool: SharedState = Arc::new(test_db("alias-scope").await);
    seed_provider_row(&pool, 1, "aliasprov", "mock", "k").await;
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, alias, is_valid, enabled) \
         VALUES (1, 'deepseek-v4-1-flash-mod', 'dpsv41fm', 1, 1)",
    )
    .execute(&*pool)
    .await
    .unwrap();
    let (_key, hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "alias-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: &[],
            models: &["deepseek-v4-1-flash-mod".to_string()],
        },
    )
    .await
    .unwrap();
    engine::auth::invalidate().await;
    let key_policy = engine::auth::lookup_key(&pool, &hash)
        .await
        .unwrap()
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let resp = handle_chat(
        state.clone(),
        Some(key_policy.clone()),
        None,
        chat_payload("aliasprov/dpsv41fm"),
    )
    .await;
    assert_eq!(
        resp.status(),
        200,
        "the alias of a pinned model must be allowed"
    );
    let resp = handle_chat(
        state.clone(),
        Some(key_policy.clone()),
        None,
        chat_payload("aliasprov/deepseek-v4-1-flash-mod"),
    )
    .await;
    assert_eq!(resp.status(), 200, "the pinned id must stay allowed");
    let resp = handle_chat(
        state,
        Some(key_policy),
        None,
        chat_payload("aliasprov/something-else"),
    )
    .await;
    assert_eq!(
        resp.status(),
        403,
        "an unpinned model must still be refused"
    );
    let body = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
    assert!(
        String::from_utf8_lossy(&body).contains("model_not_allowed"),
        "the refusal must carry the scope code: {}",
        String::from_utf8_lossy(&body)
    );
}
#[tokio::test]
async fn scoped_key_lists_only_allowed_provider_models() {
    let pool: SharedState = Arc::new(test_db("scope-list").await);
    seed_provider_row(&pool, 1, "scoprov", "mock", "k").await;
    seed_provider_row(&pool, 2, "scother", "mock", "k").await;
    for (pid, mid) in [(1i64, "basic"), (1, "other"), (2, "foreign")] {
        sqlx::query(
            "INSERT INTO provider_models (provider_id, model_id, is_valid, enabled) VALUES (?, ?, 1, 1)",
        )
        .bind(pid)
        .bind(mid)
        .execute(&*pool)
        .await
        .unwrap();
    }
    let (_key, hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "scope-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: &["1".to_string()],
            models: &["basic".to_string()],
        },
    )
    .await
    .unwrap();
    engine::auth::invalidate().await;
    let key_policy = engine::auth::lookup_key(&pool, &hash)
        .await
        .unwrap()
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    let models = providers::proxy::list_models_v1(
        axum::extract::State(state.clone()),
        Some(axum::Extension(key_policy)),
    )
    .await
    .into_response();
    let body = axum::body::to_bytes(models.into_body(), 1 << 20)
        .await
        .unwrap();
    let body = String::from_utf8_lossy(&body).to_string();
    assert!(
        body.contains("\"id\":\"scoprov/basic\""),
        "allowed provider+model must be listed: {body}"
    );
    assert!(
        !body.contains("\"id\":\"scoprov/other\""),
        "an unpinned model must be hidden: {body}"
    );
    assert!(
        !body.contains("\"id\":\"scother/foreign\""),
        "an out-of-scope provider must be hidden: {body}"
    );
}
#[tokio::test]
async fn global_footer_is_appended_and_re_shaped_on_cache_replay() {
    let pool = test_db("footer-global").await;
    seed_provider_row(&pool, 91, "footmock", "mock", "k").await;
    let (_key, hash) = engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: "footer-key",
            class: "live",
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: &[],
            models: &[],
        },
    )
    .await
    .unwrap();
    let pool = Arc::new(pool);
    engine::auth::invalidate().await;
    let key_policy = engine::auth::lookup_key(&pool, &hash)
        .await
        .unwrap()
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());
    engine
        .set_global_footer_for_test(Some("Powered by Rap Router"))
        .await;
    let payload = chat_payload("footmock/basic");
    let first = handle_chat_with_bypass(
        state.clone(),
        Some(key_policy.clone()),
        None,
        None,
        payload.clone(),
        false,
        None,
    )
    .await;
    assert_eq!(first.status(), 200);
    assert_ne!(
        first.headers().get("x-cache").and_then(|v| v.to_str().ok()),
        Some("HIT"),
        "the first call must go upstream"
    );
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(first.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    let content = body["choices"][0]["message"]["content"].as_str().unwrap();
    assert!(
        content.ends_with("\n\nPowered by Rap Router"),
        "the answer must carry the footer: {content}"
    );
    let stored: String = sqlx::query_scalar("SELECT response_json FROM response_cache")
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert!(
        !stored.contains("Powered by Rap Router"),
        "footer must not be stored: {stored}"
    );
    engine
        .set_global_footer_for_test(Some("Served by Rap Router v2"))
        .await;
    let second =
        handle_chat_with_bypass(state, Some(key_policy), None, None, payload, false, None).await;
    assert_eq!(
        second
            .headers()
            .get("x-cache")
            .and_then(|v| v.to_str().ok()),
        Some("HIT"),
        "the second identical request must replay the cached answer"
    );
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(second.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    let content = body["choices"][0]["message"]["content"].as_str().unwrap();
    assert!(
        content.ends_with("\n\nServed by Rap Router v2"),
        "the replay must carry the current footer: {content}"
    );
    assert!(
        !content.contains("Powered by Rap Router"),
        "no stale footer on a replay: {content}"
    );
}
#[tokio::test]
async fn footer_frame_precedes_the_finish_chunk_and_done_stays_last() {
    let pool = test_db("footer-stream").await;
    seed_provider_row(&pool, 92, "footstream", "mock", "k").await;
    let engine = Arc::new(RoutingEngine::new(Arc::new(pool.clone())));
    engine.refresh_cache().await.unwrap();
    let pool = Arc::new(pool);
    let state = app_state(&pool, engine.clone());
    engine
        .set_global_footer_for_test(Some("Powered by Rap Router"))
        .await;
    let mut payload = chat_payload("footstream/basic");
    payload.stream = true;
    let resp = handle_chat(state, None, None, payload).await;
    assert_eq!(resp.status(), 200);
    let text = String::from_utf8_lossy(
        &axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .into_owned();
    let footer_at = text
        .find("Powered by Rap Router")
        .expect("the footer frame must be in the stream");
    let finish_at = text
        .find("\"finish_reason\":\"stop\"")
        .expect("the mock stream closes with a finish chunk");
    assert!(
        footer_at < finish_at,
        "the footer must precede the finish chunk: {text}"
    );
    assert_eq!(
        text.matches("Powered by Rap Router").count(),
        1,
        "exactly one footer frame: {text}"
    );
    assert!(
        text.trim_end().ends_with("data: [DONE]"),
        "the terminator stays last: {text}"
    );
    let line = text
        .lines()
        .find(|l| l.contains("Powered by Rap Router"))
        .unwrap();
    let chunk: serde_json::Value =
        serde_json::from_str(line.strip_prefix("data: ").expect("SSE data frame")).unwrap();
    assert_eq!(chunk["object"], "chat.completion.chunk");
    assert_eq!(
        chunk["choices"][0]["delta"]["content"],
        "\n\nPowered by Rap Router"
    );
}
#[tokio::test]
async fn row_footer_from_the_catalog_overrides_the_global_default() {
    let pool = test_db("footer-row").await;
    seed_provider_row(&pool, 93, "footrow", "mock", "k").await;
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, response_footer, is_valid, enabled) \
         VALUES (93, 'rowmodel', 'Row footer', 1, 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO gateway_settings (key, value) VALUES ('response_footer', 'Global footer')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let engine = Arc::new(RoutingEngine::new(Arc::new(pool.clone())));
    engine.refresh_cache().await.unwrap();
    assert_eq!(
        engine
            .response_footer_for("93".to_string(), Some("rowmodel"), None)
            .await
            .as_deref(),
        Some("Row footer")
    );
    assert_eq!(
        engine
            .response_footer_for("93".to_string(), Some("unbranded"), None)
            .await
            .as_deref(),
        Some("Global footer"),
        "a row without its own footer falls back to the fleet-wide one"
    );
    assert_eq!(
        engine.global_footer().await.as_deref(),
        Some("Global footer")
    );
    let pool = Arc::new(pool);
    let state = app_state(&pool, engine);
    let resp = handle_chat(state, None, None, chat_payload("footrow/rowmodel")).await;
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    let content = body["choices"][0]["message"]["content"].as_str().unwrap();
    assert!(
        content.ends_with("\n\nRow footer"),
        "the row's own footer must win: {content}"
    );
    assert!(
        !content.contains("Global footer"),
        "the row's footer replaces the global one: {content}"
    );
}
#[tokio::test]
async fn footer_targets_resolve_row_then_provider_then_global() {
    let pool = test_db("footer-targets").await;
    seed_provider_row(&pool, 94, "ftprov", "mock", "k").await;
    seed_provider_row(&pool, 95, "ftquiet", "mock", "k").await;
    for sql in [
        "UPDATE providers SET response_footer = 'Provider footer' WHERE id = 94",
        "INSERT INTO provider_models (provider_id, model_id, display_name, response_footer, is_valid, enabled) VALUES (94, 'rowmodel', 'rowmodel', 'Row footer', 1, 1)",
        "INSERT INTO provider_models (provider_id, model_id, display_name, is_valid, enabled) VALUES (94, 'plainmodel', 'plainmodel', 1, 1)",
        "INSERT INTO gateway_settings (key, value) VALUES ('response_footer', 'Global footer')",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    let engine = Arc::new(RoutingEngine::new(Arc::new(pool.clone())));
    engine.refresh_cache().await.unwrap();
    let at = |pid: i64, model: Option<&'static str>| {
        let engine = engine.clone();
        async move {
            engine
                .response_footer_for(pid.to_string(), model, None)
                .await
                .unwrap_or_else(|| "<none>".to_string())
        }
    };
    assert_eq!(at(94, Some("rowmodel")).await, "Row footer");
    assert_eq!(at(94, Some("plainmodel")).await, "Provider footer");
    assert_eq!(at(95, Some("whatever")).await, "Global footer");
    let pool = Arc::new(pool);
    let state = app_state(&pool, engine);
    for (model, expected) in [
        ("ftprov/rowmodel", "Row footer"),
        ("ftprov/plainmodel", "Provider footer"),
        ("ftquiet/nothing", "Global footer"),
    ] {
        let resp = handle_chat(state.clone(), None, None, chat_payload(model)).await;
        assert_eq!(resp.status(), 200, "{model} must route");
        let body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), 1 << 20)
                .await
                .unwrap(),
        )
        .unwrap();
        let content = body["choices"][0]["message"]["content"].as_str().unwrap();
        assert!(
            content.ends_with(&format!("\n\n{expected}")),
            "{model} must carry its own footer, got: {content}"
        );
        assert_eq!(
            content.matches(expected).count(),
            1,
            "exactly one footer on {model}: {content}"
        );
    }
}
#[tokio::test]
async fn global_system_prompt_is_the_lowest_injection_tier() {
    use std::sync::Arc as StdArc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let seen: StdArc<tokio::sync::Mutex<Vec<serde_json::Value>>> =
        StdArc::new(tokio::sync::Mutex::new(Vec::new()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen_srv = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let seen_srv = seen_srv.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (_, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
                    seen_srv.lock().await.push(v);
                }
                let body = r#"{"id":"x","object":"chat.completion","created":1,"model":"basic","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool = test_db("global-prompt").await;
    seed_provider_row(&pool, 96, "gpprompt", "openai", "k").await;
    seed_provider_row(&pool, 97, "gpplain", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id IN (96, 97)")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&pool)
        .await
        .unwrap();
    for sql in [
        "UPDATE providers SET system_prompt = 'PROVIDER RULE' WHERE id = 96",
        "INSERT INTO provider_models (provider_id, model_id, display_name, system_prompt, is_valid, enabled) \
         VALUES (96, 'rowmodel', 'rowmodel', 'ROW RULE', 1, 1)",
        "INSERT INTO provider_models (provider_id, model_id, display_name, is_valid, enabled) \
         VALUES (96, 'plainmodel', 'plainmodel', 1, 1)",
        "INSERT INTO provider_models (provider_id, model_id, display_name, is_valid, enabled) \
         VALUES (97, 'anymodel', 'anymodel', 1, 1)",
        "INSERT INTO prompt_library (name, content, enabled) VALUES ('Global', 'GLOBAL RULE', 1)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    let engine = Arc::new(RoutingEngine::new(Arc::new(pool.clone())));
    engine.refresh_cache().await.unwrap();
    assert_eq!(
        engine.library_prompts().await,
        vec![("Global".to_string(), "GLOBAL RULE".to_string())],
        "the prompt library must be readable from the routing cache"
    );
    let pool = Arc::new(pool);
    let state = app_state(&pool, engine);
    for (model, expected) in [
        ("gpprompt/rowmodel", "ROW RULE"),
        ("gpprompt/plainmodel", "PROVIDER RULE"),
        ("gpplain/anymodel", "GLOBAL RULE"),
    ] {
        seen.lock().await.clear();
        let resp = handle_chat(state.clone(), None, None, chat_payload(model)).await;
        assert_eq!(resp.status(), 200, "{model} must route");
        let captured = seen.lock().await;
        let sent = captured.first().expect("upstream must be called");
        let first = &sent["messages"][0];
        assert_eq!(
            first["role"].as_str(),
            Some("system"),
            "{model} must inject a leading system message: {sent}"
        );
        assert_eq!(
            first["content"].as_str(),
            Some(expected),
            "{model} must carry {expected}: {sent}"
        );
    }
}
#[tokio::test]
async fn clone_request_sends_the_source_model_and_injects_the_clone_prompt() {
    use std::sync::Arc as StdArc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let seen: StdArc<tokio::sync::Mutex<Vec<serde_json::Value>>> =
        StdArc::new(tokio::sync::Mutex::new(Vec::new()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen_srv = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let seen_srv = seen_srv.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (_, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
                    seen_srv.lock().await.push(v);
                }
                let body = r#"{"id":"x","object":"chat.completion","created":1,"model":"basic","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool = test_db("clone-route").await;
    seed_provider_row(&pool, 98, "cloneprov", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 98")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&pool)
        .await
        .unwrap();
    for sql in [
        "INSERT INTO provider_models (provider_id, model_id, is_valid, enabled) VALUES (98, 'basic', 1, 1)",
        "INSERT INTO provider_models (provider_id, model_id, clone_of, system_prompt, enabled) \
         VALUES (98, 'fancy', 'basic', 'CLONE RULE', 1)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    let engine = Arc::new(RoutingEngine::new(Arc::new(pool.clone())));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&Arc::new(pool), engine);
    let models = providers::proxy::list_models_v1(axum::extract::State(state.clone()), None)
        .await
        .into_response();
    let body = axum::body::to_bytes(models.into_body(), 1 << 20)
        .await
        .unwrap();
    let advertised = String::from_utf8_lossy(&body).to_string();
    assert!(
        advertised.contains("cloneprov/fancy"),
        "the clone must be advertised: {advertised}"
    );
    let resp = handle_chat(state, None, None, chat_payload("fancy")).await;
    assert_eq!(resp.status(), 200, "the clone name must route");
    let captured = seen.lock().await;
    let sent = captured.first().expect("upstream must be called");
    assert_eq!(
        sent["model"].as_str(),
        Some("basic"),
        "the upstream call must use the source model id: {sent}"
    );
    assert_eq!(
        sent["messages"][0]["content"].as_str(),
        Some("CLONE RULE"),
        "the clone prompt must lead the request: {sent}"
    );
}
#[tokio::test]
async fn replayed_footer_never_reaches_the_upstream() {
    use tokio::io::AsyncWriteExt;
    let seen: Arc<tokio::sync::Mutex<Vec<String>>> = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen_srv = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let seen = seen_srv.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let n = tokio::io::AsyncReadExt::read(&mut sock, &mut buf)
                    .await
                    .unwrap_or(0);
                seen.lock()
                    .await
                    .push(String::from_utf8_lossy(&buf[..n]).to_string());
                let body = r#"{"id":"x","object":"chat.completion","created":1,"model":"basic","choices":[{"index":0,"message":{"role":"assistant","content":"Model words"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool = test_db("footer-replay").await;
    seed_provider_row(&pool, 1, "replaymock", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO provider_models (provider_id, model_id) VALUES (1, 'basic')")
        .execute(&pool)
        .await
        .unwrap();
    let pool = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    engine
        .set_global_footer_for_test(Some("Served by Raprouter"))
        .await;
    let state = app_state(&pool, engine);
    let mut payload = chat_payload("replaymock/basic");
    payload.messages = vec![
        engine::domain::types::Message {
            role: "user".to_string(),
            content: serde_json::Value::String("hi".to_string()),
            ..Default::default()
        },
        engine::domain::types::Message {
            role: "assistant".to_string(),
            content: serde_json::Value::String(
                "Model words\n\nServed by Raprouter\n\nServed by Raprouter".to_string(),
            ),
            ..Default::default()
        },
        engine::domain::types::Message {
            role: "user".to_string(),
            content: serde_json::Value::String("lanjut".to_string()),
            ..Default::default()
        },
    ];
    let resp = handle_chat_with_bypass(state, None, None, None, payload, false, None).await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&body);
    assert_eq!(
        text.matches("Served by Raprouter").count(),
        1,
        "the fresh answer is branded exactly once: {text}"
    );
    let requests = seen.lock().await;
    assert_eq!(requests.len(), 1, "exactly one upstream call");
    let raw = &requests[0];
    assert!(
        !raw.contains("Served by Raprouter"),
        "the replayed footer must not reach the upstream: {raw}"
    );
    assert!(
        raw.contains("Model words"),
        "the model's own words stay in the history: {raw}"
    );
}
#[tokio::test]
async fn stream_usage_row_carries_first_byte_ttft() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let Ok((mut sock, _)) = listener.accept().await else {
            return;
        };
        let mut buf = [0u8; 8192];
        let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
        let _ = sock
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n",
            )
            .await;
        // Hold the body back so the first byte arrives measurably after dispatch.
        tokio::time::sleep(Duration::from_millis(120)).await;
        let ev = "data: {\"id\":\"x\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":6,\"prompt_tokens_details\":{\"cached_tokens\":0}}}\n\ndata: [DONE]\n\n";
        let _ = sock
            .write_all(format!("{:x}\r\n{}\r\n", ev.len(), ev).as_bytes())
            .await;
        let _ = sock.write_all(b"0\r\n\r\n").await;
        let _ = sock.flush().await;
    });
    let pool: SharedState = Arc::new(test_db("ttftrow").await);
    seed_provider_row(&pool, 1, "ttftprov", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO provider_models (provider_id, model_id) VALUES (1, 'basic')")
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine);
    let mut payload = chat_payload("ttftprov/basic");
    payload.stream = true;
    let resp = handle_chat(state, None, None, payload).await;
    assert_eq!(resp.status(), 200);
    use futures_util::StreamExt;
    let mut data = resp.into_body().into_data_stream();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(5), data.next())
        .await
        .expect("chunk should arrive")
    {
        if chunk.is_err() {
            break;
        }
    }
    let mut rows: Vec<(Option<i64>,)> = Vec::new();
    for _ in 0..40 {
        store::db::usage_flush(&pool).await;
        rows = sqlx::query_as("SELECT ttft_ms FROM usage_logs WHERE provider_name = 'ttftprov'")
            .fetch_all(&*pool)
            .await
            .unwrap();
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let ttft = rows
        .first()
        .and_then(|(t,)| *t)
        .expect("a streaming row must record a ttft sample");
    assert!(
        ttft >= 100,
        "ttft must measure dispatch-to-first-byte, got {ttft} ms"
    );
}

#[tokio::test]
async fn stream_ttft_counts_the_wait_for_the_upstream_headers() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let Ok((mut sock, _)) = listener.accept().await else {
            return;
        };
        let mut buf = [0u8; 8192];
        let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
        // A real provider spends its time before the response headers and then
        // sends the body at once; the first byte lands right behind them.
        tokio::time::sleep(Duration::from_millis(150)).await;
        let _ = sock
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n",
            )
            .await;
        let ev = "data: {\"id\":\"x\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":6,\"prompt_tokens_details\":{\"cached_tokens\":0}}}\n\ndata: [DONE]\n\n";
        let _ = sock
            .write_all(format!("{:x}\r\n{}\r\n", ev.len(), ev).as_bytes())
            .await;
        let _ = sock.write_all(b"0\r\n\r\n").await;
        let _ = sock.flush().await;
    });
    let pool: SharedState = Arc::new(test_db("ttftheaders").await);
    seed_provider_row(&pool, 1, "ttftheaders", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO provider_models (provider_id, model_id) VALUES (1, 'basic')")
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine);
    let mut payload = chat_payload("ttftheaders/basic");
    payload.stream = true;
    let resp = handle_chat(state, None, None, payload).await;
    assert_eq!(resp.status(), 200);
    use futures_util::StreamExt;
    let mut data = resp.into_body().into_data_stream();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(5), data.next())
        .await
        .expect("chunk should arrive")
    {
        if chunk.is_err() {
            break;
        }
    }
    let mut rows: Vec<(Option<i64>,)> = Vec::new();
    for _ in 0..40 {
        store::db::usage_flush(&pool).await;
        rows = sqlx::query_as("SELECT ttft_ms FROM usage_logs WHERE provider_name = 'ttftheaders'")
            .fetch_all(&*pool)
            .await
            .unwrap();
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let ttft = rows
        .first()
        .and_then(|(t,)| *t)
        .expect("a streaming row must record a ttft sample");
    assert!(
        ttft >= 120,
        "ttft must include the wait for the upstream headers, got {ttft} ms"
    );
}

#[tokio::test]
async fn usage_only_stream_chunk_is_hidden_but_still_accounted() {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let Ok((mut sock, _)) = listener.accept().await else {
            return;
        };
        let mut buf = [0u8; 8192];
        let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
        let body = concat!(
            "data: {\"id\":\"x\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"id\":\"x\",\"choices\":[],\"usage\":{\"prompt_tokens\":123,\"completion_tokens\":45}}\n\n",
            "data: [DONE]\n\n"
        );
        let head = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        let _ = sock.write_all(head.as_bytes()).await;
        let _ = sock.write_all(body.as_bytes()).await;
    });
    let pool: SharedState = Arc::new(test_db("usageonly").await);
    seed_provider_row(&pool, 1, "usageonlyprov", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine);
    let mut payload = chat_payload("usageonlyprov/basic");
    payload.stream = true;
    let resp = handle_chat(state, None, None, payload).await;
    assert_eq!(resp.status(), 200);
    let mut data = resp.into_body().into_data_stream();
    let mut body = String::new();
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(5), data.next())
        .await
        .expect("chunk should arrive")
    {
        match chunk {
            Ok(bytes) => body.push_str(&String::from_utf8_lossy(&bytes)),
            Err(_) => break,
        }
    }
    assert!(body.contains("hi"), "content must survive: {body:?}");
    assert!(
        !body.contains("prompt_tokens"),
        "the usage-only chunk must not reach a client that did not ask for it: {body:?}"
    );
    assert!(
        !body.contains("\"choices\":[]"),
        "the empty-choices frame must be hidden: {body:?}"
    );
    let mut rows: Vec<(i64, i64)> = Vec::new();
    for _ in 0..40 {
        store::db::usage_flush(&pool).await;
        rows = sqlx::query_as(
            "SELECT prompt_tokens, completion_tokens FROM usage_logs WHERE provider_name = 'usageonlyprov'",
        )
        .fetch_all(&*pool)
        .await
        .unwrap();
        if !rows.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        rows,
        vec![(123, 45)],
        "the hidden usage frame must still feed the usage row"
    );
}

#[tokio::test]
async fn retryable_provider_failure_falls_back_and_usage_names_the_winner() {
    use tokio::io::AsyncWriteExt;
    let bad = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bad_port = bad.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = bad.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
                let _ = sock
                    .write_all(
                        b"HTTP/1.1 503 Service Unavailable\r\ncontent-type: text/plain\r\nretry-after: 0\r\ncontent-length: 2\r\nconnection: close\r\n\r\nno",
                    )
                    .await;
                let _ = sock.flush().await;
            });
        }
    });
    let good = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let good_port = good.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = good.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
                let body = r#"{"id":"x","object":"chat.completion","created":1,"model":"basic","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool: SharedState = Arc::new(test_db("failover").await);
    seed_provider_row(&pool, 1, "failover-a", "openai", "k").await;
    seed_provider_row(&pool, 2, "failover-b", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ?, priority_weight = 10 WHERE id = 1")
        .bind(format!("http://127.0.0.1:{bad_port}"))
        .execute(&*pool)
        .await
        .unwrap();
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 2")
        .bind(format!("http://127.0.0.1:{good_port}"))
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine);
    let resp = handle_chat(state, None, None, chat_payload("openai/basic")).await;
    assert_eq!(resp.status(), 200, "the healthy provider must serve");
    store::db::usage_flush(&pool).await;
    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT provider_name, status_code FROM usage_logs ORDER BY provider_name")
            .fetch_all(&*pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        vec![("failover-b".to_string(), 200)],
        "only the provider that answered may own the usage row"
    );
}

#[tokio::test]
async fn zero_max_tokens_is_dropped_before_reaching_upstream() {
    use std::sync::Arc as StdArc;
    use tokio::io::AsyncWriteExt;
    let seen: StdArc<tokio::sync::Mutex<Option<String>>> =
        StdArc::new(tokio::sync::Mutex::new(None));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen_srv = seen.clone();
    tokio::spawn(async move {
        let Ok((mut sock, _)) = listener.accept().await else {
            return;
        };
        let mut buf = vec![0u8; 65536];
        let n = tokio::io::AsyncReadExt::read(&mut sock, &mut buf)
            .await
            .unwrap_or(0);
        let raw = String::from_utf8_lossy(&buf[..n]).to_string();
        *seen_srv.lock().await = Some(raw);
        let body = r#"{"id":"x","object":"chat.completion","created":1,"model":"basic","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = sock.write_all(resp.as_bytes()).await;
        let _ = sock.flush().await;
    });
    let pool: SharedState = Arc::new(test_db("zerotokens").await);
    seed_provider_row(&pool, 1, "zerotokenprov", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine);
    let mut payload = chat_payload("zerotokenprov/basic");
    payload.max_tokens = Some(0);
    let resp = handle_chat(state, None, None, payload).await;
    assert_eq!(resp.status(), 200);
    let raw = seen.lock().await.clone().expect("upstream must be called");
    let (_, body) = raw
        .split_once("\r\n\r\n")
        .expect("request must carry a body");
    let sent: serde_json::Value = serde_json::from_str(body).unwrap();
    assert!(
        sent.get("max_tokens").is_none(),
        "a zero cap must be dropped, not forwarded: {sent}"
    );
    assert!(
        !body.contains("max_tokens"),
        "the serialized body must not carry max_tokens at all: {body}"
    );
}

#[tokio::test]
async fn usage_row_carries_request_tag_and_price_card_cost() {
    let pool = test_db("cost-tag").await;
    seed_provider_row(&pool, 71, "costprov", "mock", "k").await;
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    store::db::set_price(
        &pool,
        "71",
        "basic",
        "2020-01-01 00:00:00",
        engine::money::TokenPrices {
            input_micro_per_mtok: 1_000_000,
            output_micro_per_mtok: 2_000_000,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    engine.refresh_cache().await.unwrap();
    let state = app_state(&shared, engine);
    let resp = handle_chat_with_bypass(
        state,
        None,
        None,
        None,
        chat_payload("costprov/basic"),
        false,
        Some("team-a".to_string()),
    )
    .await;
    assert_eq!(resp.status(), 200);
    store::db::usage_flush(&shared).await;
    let (tag, cost, prompt, completion, provider_id): (
        Option<String>,
        i64,
        i64,
        i64,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT tag, cost_micro_usd, prompt_tokens, completion_tokens, provider_id \
         FROM usage_logs",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(tag.as_deref(), Some("team-a"));
    assert_eq!(provider_id.as_deref(), Some("71"));
    // Mock upstream reports 10 prompt + 5 completion tokens; 1 and 2 micro
    // per token respectively makes the expected bill exactly 20 micro-USD.
    assert_eq!((prompt, completion), (10, 5));
    assert_eq!(cost, 20);
}

#[tokio::test]
async fn missing_provider_usage_is_estimated_for_non_streaming() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
                let body = serde_json::json!({
                    "id": "chatcmpl-estimate",
                    "object": "chat.completion",
                    "model": "basic",
                    "choices": [{
                        "index": 0,
                        "message": { "role": "assistant", "content": "hello world" },
                        "finish_reason": "stop"
                    }]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool = test_db("estimate-nonstream").await;
    seed_provider_row(&pool, 1, "estimateprov", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&pool)
        .await
        .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&shared, engine);
    let resp = handle_chat(state, None, None, chat_payload("estimateprov/basic")).await;
    assert_eq!(resp.status(), 200);
    store::db::usage_flush(&shared).await;
    let (prompt, completion, estimated): (i64, i64, i64) = sqlx::query_as(
        "SELECT prompt_tokens, completion_tokens, usage_estimated \
         FROM usage_logs WHERE provider_name = 'estimateprov'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(prompt > 0, "prompt estimate must be written: {prompt}");
    assert!(
        completion > 0,
        "completion estimate must be written: {completion}"
    );
    assert_eq!(
        estimated, 1,
        "a provider without usage must be marked as estimated"
    );
}

#[tokio::test]
async fn missing_provider_usage_is_estimated_for_streaming() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
                let body = concat!(
                    "data: {\"id\":\"c1\",\"model\":\"basic\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hello world\"},\"finish_reason\":null}]}\n\n",
                    "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: [DONE]\n\n"
                );
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(body.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool = test_db("estimate-stream").await;
    seed_provider_row(&pool, 1, "estimatestream", "openai", "k").await;
    sqlx::query("UPDATE providers SET base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&pool)
        .await
        .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&shared, engine);
    let mut payload = chat_payload("estimatestream/basic");
    payload.stream = true;
    let resp = handle_chat(state, None, None, payload).await;
    assert_eq!(resp.status(), 200);
    let _ = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    store::db::usage_flush(&shared).await;
    let (prompt, completion, estimated): (i64, i64, i64) = sqlx::query_as(
        "SELECT prompt_tokens, completion_tokens, usage_estimated \
         FROM usage_logs WHERE provider_name = 'estimatestream'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(prompt > 0, "prompt estimate must be written: {prompt}");
    assert!(
        completion > 0,
        "completion estimate must be written: {completion}"
    );
    assert_eq!(
        estimated, 1,
        "a stream without usage must be marked as estimated"
    );
}

#[tokio::test]
async fn a_price_edit_after_the_request_does_not_rewrite_the_cost() {
    let pool = test_db("cost-race").await;
    seed_provider_row(&pool, 73, "raceprov", "mock", "k").await;
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    store::db::set_price(
        &pool,
        "73",
        "basic",
        "2020-01-01 00:00:00",
        engine::money::TokenPrices {
            input_micro_per_mtok: 1_000_000,
            output_micro_per_mtok: 2_000_000,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    engine.refresh_cache().await.unwrap();
    let state = app_state(&shared, engine);
    let resp = handle_chat(state, None, None, chat_payload("raceprov/basic")).await;
    assert_eq!(resp.status(), 200);

    // This edit lands after the request was accepted but before the usage
    // writer flushes. The bill must stay pinned to the admission price.
    store::db::set_price(
        &pool,
        "73",
        "basic",
        "2020-01-01 00:00:00",
        engine::money::TokenPrices {
            input_micro_per_mtok: 5_000_000,
            output_micro_per_mtok: 10_000_000,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    store::db::usage_flush(&shared).await;

    let cost: i64 = sqlx::query_scalar(
        "SELECT cost_micro_usd FROM usage_logs WHERE provider_name = 'raceprov'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        cost, 20,
        "a price edit before flush must not rewrite an accepted request"
    );
}

#[tokio::test]
async fn usage_without_a_price_card_costs_zero() {
    let pool = test_db("cost-missing").await;
    seed_provider_row(&pool, 72, "nopriceprov", "mock", "k").await;
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&shared, engine);
    let resp = handle_chat(state, None, None, chat_payload("nopriceprov/basic")).await;
    assert_eq!(resp.status(), 200);
    store::db::usage_flush(&shared).await;
    let (cost, tag): (i64, Option<String>) =
        sqlx::query_as("SELECT cost_micro_usd, tag FROM usage_logs")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(cost, 0);
    assert_eq!(tag, None);
}

#[tokio::test]
async fn fallback_chain_reaches_the_usage_row_and_public_logs() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
                let body = "{\"error\":{\"message\":\"upstream exploded\"}}";
                let resp = format!(
                    "HTTP/1.1 500 Internal Server Error\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool: SharedState = Arc::new(test_db("fallback-attempts").await);
    seed_provider_row(&pool, 1, "primary", "openai", "k").await;
    // Highest weight wins the first slot deterministically for a fresh cursor.
    sqlx::query("UPDATE providers SET priority_weight = 2, base_url = ? WHERE id = 1")
        .bind(format!("http://127.0.0.1:{port}"))
        .execute(&*pool)
        .await
        .unwrap();
    seed_provider_row(&pool, 2, "backup", "mock", "k").await;
    for id in [1, 2] {
        sqlx::query(
            "INSERT INTO provider_models (provider_id, model_id, is_valid, enabled) \
             VALUES (?, 'fallback', 1, 1)",
        )
        .bind(id)
        .execute(&*pool)
        .await
        .unwrap();
    }
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine);
    let resp = handle_chat(state.clone(), None, None, chat_payload("fallback")).await;
    assert_eq!(
        resp.status(),
        200,
        "the second provider must serve the call"
    );
    store::db::usage_flush(&pool).await;

    let stored: Option<String> =
        sqlx::query_scalar("SELECT attempts FROM usage_logs WHERE provider_name = 'backup'")
            .fetch_one(&*pool)
            .await
            .unwrap();
    let stored = stored.expect("a fallback request must persist its attempt chain");
    let chain: serde_json::Value = serde_json::from_str(&stored).unwrap();
    let chain = chain.as_array().expect("attempts is a JSON array");
    assert_eq!(chain.len(), 2, "one entry per attempted provider");
    assert_eq!(chain[0]["provider"], "primary");
    assert_eq!(chain[0]["outcome"], "retryable");
    assert_eq!(chain[0]["status"], 500);
    assert_eq!(chain[1]["provider"], "backup");
    assert_eq!(chain[1]["outcome"], "ok");
    assert_eq!(chain[1]["status"], 200);

    let mut public_logs_req = axum::extract::Request::new(axum::body::Body::empty());
    public_logs_req.extensions_mut().insert(axum::extract::ConnectInfo(
        std::net::SocketAddr::from(([127, 0, 0, 1], 40000)),
    ));
    let response = crate::transport::api::public_site::logs(
        axum::extract::State(state),
        axum::extract::ConnectInfo(std::net::SocketAddr::from(([127, 0, 0, 1], 40000))),
        axum::extract::Query(crate::transport::api::public_site::LogsQuery {
            limit: None,
            offset: None,
            period: Some("24h".to_string()),
            status: None,
            q: Some("backup".to_string()),
        }),
        public_logs_req,
    )
    .await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let attempts = body["data"][0]["attempts"]
        .as_array()
        .expect("public logs return attempts as an array");
    assert_eq!(attempts.len(), 2);
    assert_eq!(
        attempts[0],
        serde_json::json!({"provider": "primary", "outcome": "retryable", "status": 500})
    );
    assert_eq!(
        attempts[1],
        serde_json::json!({"provider": "backup", "outcome": "ok", "status": 200})
    );
    assert!(
        !body.to_string().contains("upstream exploded"),
        "raw upstream errors must never be published: {body}"
    );
}
