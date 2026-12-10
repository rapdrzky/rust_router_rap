use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::response::IntoResponse;
use providers::proxy::AppState;
use providers::router::RoutingEngine;

use crate::transport::api::{LimitUpdate, list_limits, update_limit};

async fn test_state(tag: &str) -> (std::path::PathBuf, AppState) {
    let dir = std::env::temp_dir().join(format!(
        "raprouter-settings-api-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pool = store::db::init_db(dir.join("test.db").to_str().unwrap())
        .await
        .unwrap();
    let shared = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let state = AppState {
        pool: shared,
        engine,
        active_requests: Arc::new(tokio::sync::RwLock::new(Vec::new())),
        cache_flights: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
    };
    (dir, state)
}

async fn body_json(resp: axum::response::Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn limits_endpoint_lists_provenance_and_rejects_bad_values() {
    let (dir, state) = test_state("api").await;
    let listed = list_limits(State(state.clone())).await.into_response();
    let body = body_json(listed).await;
    let entries = body["data"].as_array().expect("data array");
    assert!(
        entries.iter().any(|e| e["key"] == "request_timeout_secs"),
        "runtime limits are listed"
    );

    let updated = update_limit(
        State(state.clone()),
        Json(LimitUpdate {
            key: "request_timeout_secs".to_string(),
            value: Some(45),
        }),
    )
    .await;
    assert_eq!(updated.status(), 200);
    let body = body_json(updated).await;
    assert_eq!(body["data"]["value"], 45);
    assert_eq!(body["data"]["source"], "setting");
    let (timeout, _) = store::gateway_settings::timeouts(&state.pool).await;
    assert_eq!(
        timeout, 45,
        "the gateway path picks the value up immediately"
    );

    let cleared = update_limit(
        State(state.clone()),
        Json(LimitUpdate {
            key: "request_timeout_secs".to_string(),
            value: None,
        }),
    )
    .await;
    let body = body_json(cleared).await;
    assert_eq!(body["data"]["source"], "default");

    let rejected = update_limit(
        State(state.clone()),
        Json(LimitUpdate {
            key: "request_timeout_secs".to_string(),
            value: Some(1),
        }),
    )
    .await;
    assert_eq!(rejected.status(), 400);
    let body = body_json(rejected).await;
    assert_eq!(body["error"]["code"], "invalid_setting");

    let unknown = update_limit(
        State(state),
        Json(LimitUpdate {
            key: "nope".to_string(),
            value: Some(1),
        }),
    )
    .await;
    assert_eq!(unknown.status(), 400);
    std::fs::remove_dir_all(&dir).unwrap();
}
