use super::common::*;
use crate::transport::api::public_site::{self, LogsQuery};
use axum::extract::{ConnectInfo, Query, State};
use axum::http::StatusCode;
use providers::router::RoutingEngine;
use std::net::SocketAddr;
use std::sync::Arc;

fn peer() -> ConnectInfo<SocketAddr> {
    ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 43100)))
}

/// A GET request carrying the loopback peer, shaped like the extractor's
/// input in production (the limiter reads it off `ConnectInfo`).
fn req() -> axum::extract::Request {
    let mut r = axum::extract::Request::new(axum::body::Body::empty());
    r.extensions_mut().insert(peer());
    r
}

#[tokio::test]
async fn status_reports_server_uptime_and_run_history() {
    let pool = test_db("public-status").await;
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, priority_weight) VALUES (81, 'p', 'mock', 'k', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO server_runs (id, started_at, last_seen_at, stopped_at) VALUES \
         ('old', datetime('now', '+7 hours', 'start of day', '-3 days'), \
                 datetime('now', '+7 hours', 'start of day', '-3 days', '+12 hours'), \
                 datetime('now', '+7 hours', 'start of day', '-3 days', '+12 hours')), \
         ('live', datetime('now', '+7 hours', '-1 hour'), datetime('now', '+7 hours'), NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();

    let shared = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&shared, engine);

    let (status, body) = response_parts(public_site::status(State(state), req())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["status"], "operational");
    assert_eq!(body["data"]["db_ok"], true);
    assert!(
        body["data"]["db_latency_ms"].as_f64().is_some(),
        "database latency is measured, not rounded to a fixed integer"
    );
    assert_eq!(body["data"]["providers_configured"], 1);
    assert!(body["data"]["uptime_secs"].as_u64().is_some());
    assert_eq!(
        body["data"]["started_at"]
            .as_str()
            .unwrap_or_default()
            .len(),
        19,
        "the live run's start is reported for the current process"
    );
    assert!(
        body["data"]["requests_24h"].is_null(),
        "request metrics moved to the logs page"
    );
    let days = body["data"]["days"].as_array().unwrap();
    assert_eq!(
        days.len(),
        4,
        "history starts on the day of the first run, not 90 days back"
    );
    assert_eq!(
        body["data"]["history_start"], days[0]["day"],
        "the page labels the strip with the first recorded day"
    );
    let oldest = &days[0];
    assert_eq!(
        oldest["up_secs"],
        12 * 3_600,
        "the first run counts from the moment it started"
    );
    assert_eq!(oldest["down_secs"], 12 * 3_600);
    let today = &days[days.len() - 1];
    let today_up = today["up_secs"].as_i64().unwrap();
    assert!(
        today_up > 0 && today_up <= 3_600,
        "the live run counts up to now, capped by the elapsed part of today"
    );

    let hours = body["data"]["hours"].as_array().unwrap();
    assert_eq!(
        hours[0]["hour"],
        format!("{} 00:00", days[0]["day"].as_str().unwrap()),
        "hourly detail starts at the first run"
    );
    assert_eq!(
        hours.last().unwrap()["unknown_secs"],
        0,
        "hours after the first run are never unknown"
    );
    assert!(hours.last().unwrap()["up_secs"].as_i64().unwrap() > 0);

    let incidents = body["data"]["incidents"].as_array().unwrap();
    assert_eq!(
        incidents.len(),
        1,
        "the gap between the two runs is downtime"
    );
    assert_eq!(
        incidents[0]["from"],
        format!("{} 12:00:00", days[0]["day"].as_str().unwrap())
    );
    assert!(incidents[0]["secs"].as_i64().unwrap() > 0);
    assert_eq!(incidents[0]["to"], body["data"]["started_at"]);
}

#[tokio::test]
async fn logs_filter_by_status_period_and_search() {
    let pool = test_db("public-logs").await;
    sqlx::query(
        "INSERT INTO usage_logs \
         (id, timestamp, model_requested, model_actual, provider_name, prompt_tokens, \
          completion_tokens, cached_tokens, latency_ms, ttft_ms, status_code, is_stream) \
         VALUES \
         ('req_ok', datetime('now', '+7 hours'), 'gpt', 'gpt-4o', 'openai', 100, 20, 5, 120, 40, 200, 1), \
         ('req_429', datetime('now', '+7 hours'), 'gpt', 'gpt-4o', 'openai', 50, 0, 0, 80, NULL, 429, 0), \
         ('req_500', datetime('now', '+7 hours'), 'claude', 'claude-3', 'anthropic', 30, 0, 0, 200, NULL, 500, 0), \
         ('req_old', datetime('now', '+7 hours', '-3 days'), 'gpt', 'gpt-4o', 'openai', 10, 5, 0, 90, NULL, 200, 0)",
    )
    .execute(&pool)
    .await
    .unwrap();

    let shared = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&shared, engine);

    let (status, body) = response_parts(public_site::logs(
        State(state.clone()),
        peer(),
        Query(LogsQuery {
            limit: Some(10),
            offset: None,
            period: Some("24h".into()),
            status: Some("4xx".into()),
            q: None,
        }),
    req(),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1);
    assert_eq!(body["data"][0]["status_code"], 429);
    assert!(body["data"][0]["timestamp"].as_str().is_some());
    assert_eq!(body["data"][0]["ttft_ms"], serde_json::Value::Null);
    assert!(
        body["data"][0]["id"].is_null() && body["data"][0]["key_masked"].is_null(),
        "request ids and keys stay out of the public payload"
    );

    let (_, body) = response_parts(public_site::logs(
        State(state.clone()),
        peer(),
        Query(LogsQuery {
            limit: Some(10),
            offset: None,
            period: Some("all".into()),
            status: Some("all".into()),
            q: Some("openai".into()),
        }),
    req(),
    ))
    .await;
    assert_eq!(body["total"], 3);
    let first = &body["data"][0];
    assert_eq!(
        (first["status_code"].clone(), first["prompt_tokens"].clone()),
        (serde_json::json!(200), serde_json::json!(100)),
        "rows are newest first"
    );
    assert_eq!(first["completion_tokens"], 20);
    assert_eq!(first["cached_tokens"], 5);
    assert_eq!(first["ttft_ms"], 40);
    assert_eq!(
        first["model"], "gpt",
        "the table leads with the requested alias"
    );
    assert_eq!(
        first["model_actual"], "gpt-4o",
        "the provider's own name is reported alongside the alias"
    );
    let rate_limited = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["status_code"] == 429)
        .unwrap();
    assert_eq!(rate_limited["prompt_tokens"], 50);
    assert_eq!(rate_limited["completion_tokens"], 0);
    assert_eq!(rate_limited["cached_tokens"], 0);

    let non_stream = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["prompt_tokens"] == 10)
        .unwrap();
    assert_eq!(
        non_stream["ttft_ms"], 90,
        "a non-stream reply has no first byte before the body, so its ttft is the latency"
    );

    let (_, body) = response_parts(public_site::logs(
        State(state),
        peer(),
        Query(LogsQuery {
            limit: Some(1),
            offset: Some(1),
            period: Some("all".into()),
            status: Some("all".into()),
            q: None,
        }),
    req(),
    ))
    .await;
    assert_eq!(body["total"], 4);
    assert_eq!(body["data"].as_array().unwrap().len(), 1);
    assert_eq!(body["has_more"], true);
}

#[tokio::test]
async fn bansos_key_is_only_public_after_the_owner_publishes_it() {
    let pool = test_db("public-bansos").await;
    let shared = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&shared, engine);

    let (status, body) = response_parts(public_site::bansos(State(state.clone()), req())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["available"], false);
    assert_eq!(body["data"]["reason"], "not_published");
    assert_eq!(body["data"]["active_keys"], 0);

    let key = "rr_bankey_0123456789abcdef0123456789abcdef";
    let sealed = crypto::secrets::seal_in("api_keys.key_sealed", key).unwrap();
    sqlx::query(
        "INSERT INTO api_keys \
         (id, key_hash, name, is_active, rpm, daily_quota, concurrency, token_limit, key_prefix, key_sealed) \
         VALUES ('k1', ?, 'community', 1, 10, 50, 2, 5000, 'rr_bankey*********', ?)",
    )
    .bind(engine::auth::hash_key(key))
    .bind(&sealed)
    .execute(&*shared)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO usage_logs \
         (id, timestamp, model_requested, model_actual, provider_name, prompt_tokens, \
          completion_tokens, latency_ms, status_code, key_id) \
         VALUES \
         ('u1', datetime('now', '+7 hours'), 'm', 'm', 'p', 10, 20, 50, 200, 'k1'), \
         ('u_before', datetime('now', '+7 hours', 'start of day', '-1 hour'), 'm', 'm', 'p', 100, 100, 50, 200, 'k1'), \
         ('u_after', datetime('now', '+7 hours', 'start of day', '+1 hour'), 'm', 'm', 'p', 1, 1, 50, 200, 'k1')",
    )
    .execute(&*shared)
    .await
    .unwrap();

    // An existing bansos key stays private until the owner puts it on the page.
    let (status, body) = response_parts(public_site::bansos(State(state.clone()), req())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["available"], false);
    assert_eq!(body["data"]["reason"], "not_published");
    assert_eq!(body["data"]["active_keys"], 1);

    engine::auth::set_published_bansos_key(&shared, Some("k1"))
        .await
        .unwrap();
    let (status, body) = response_parts(public_site::bansos(State(state.clone()), req())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["available"], true);
    assert_eq!(body["data"]["key"], key);
    assert_eq!(body["data"]["limits"]["rpm"], 10);
    assert_eq!(body["data"]["limits"]["daily_quota"], 50);
    assert_eq!(
        body["data"]["usage"]["requests_today"], 2,
        "WIB midnight is the cutoff; yesterday 23:00 must not count"
    );
    assert_eq!(body["data"]["usage"]["tokens_today"], 32);

    // Switching the key off takes it off the page without a second write.
    sqlx::query("UPDATE api_keys SET is_active = 0 WHERE id = 'k1'")
        .execute(&*shared)
        .await
        .unwrap();
    let (status, body) = response_parts(public_site::bansos(State(state.clone()), req())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["available"], false);
    assert_eq!(body["data"]["reason"], "not_published");
    assert_eq!(body["data"]["active_keys"], 0);

    // Deleting the chosen key leaves no stale choice behind either.
    sqlx::query("DELETE FROM api_keys WHERE id = 'k1'")
        .execute(&*shared)
        .await
        .unwrap();
    assert!(
        engine::auth::published_bansos_key_id(&shared)
            .await
            .is_none(),
        "a deleted key must not stay published"
    );
    let (_, _body) = response_parts(public_site::bansos(State(state), req())).await;
    assert_eq!(status, StatusCode::OK);
}
