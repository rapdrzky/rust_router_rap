use super::common::{app_state, test_db};
use crate::transport::api::sync_apply;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use engine::SharedState;
use providers::router::RoutingEngine;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn sync_apply_refreshes_the_routing_engine() {
    let pool: SharedState = Arc::new(test_db("sync-apply-refresh").await);
    sqlx::query(
        "INSERT INTO gateway_settings (key, value) VALUES ('sync_token', '0123456789ab') \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .execute(&*pool)
    .await
    .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    let state = app_state(&pool, engine.clone());

    let cols = [
        "id",
        "name",
        "type",
        "api_key",
        "base_url",
        "priority_weight",
        "is_active",
        "is_valid",
        "validated_at",
        "proxy_id",
        "proxy_pool_id",
        "system_prompt",
        "rpm",
        "timeout_secs",
        "custom_headers",
        "response_footer",
        "created_at",
    ];
    let payload = json!({
        "kind": "raprouter-sync",
        "version": 1,
        "tables": {
            "providers": {
                "cols": cols,
                "rows": [["p1", "Prov", "openai", "up-key", "https://example.com", "1", "1",
                          null, null, null, null, null, null, null, null, null, null]],
            }
        }
    });
    let req = Request::builder()
        .method("POST")
        .uri("/sync/apply")
        .header("authorization", "Bearer 0123456789ab")
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = sync_apply(State(state.clone()), req).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let providers = engine.get_all_providers().await;
    assert_eq!(providers.len(), 1, "sync must refresh the routing cache");
    assert_eq!(providers[0].name, "Prov");
}
