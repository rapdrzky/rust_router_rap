use super::common::test_db;
use engine::SharedState;
use providers::router::RoutingEngine;
use std::sync::Arc;

async fn seeded() -> (SharedState, Arc<RoutingEngine>) {
    let pool: SharedState = Arc::new(test_db("cache-invalidation").await);
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, base_url, priority_weight, is_active) \
         VALUES ('p1', 'Prov', 'openai', 'up-key', 'https://example.com', 1, 1)",
    )
    .execute(&*pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO provider_models (id, provider_id, model_id, enabled, is_valid, source) \
         VALUES ('m1', 'p1', 'model-x', 1, 1, 'fetch')",
    )
    .execute(&*pool)
    .await
    .unwrap();
    let engine = Arc::new(RoutingEngine::new(pool.clone()));
    engine.refresh_cache().await.unwrap();
    (pool, engine)
}

async fn cache_rows(pool: &SharedState) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM response_cache")
        .fetch_one(&**pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn prompt_change_purges_response_cache() {
    let (pool, engine) = seeded().await;
    sqlx::query(
        "INSERT INTO response_cache (key, model, response_json, prompt_tokens, completion_tokens) \
         VALUES ('k1', 'model-x', '{}', 1, 1)",
    )
    .execute(&*pool)
    .await
    .unwrap();
    assert_eq!(cache_rows(&pool).await, 1);

    sqlx::query("UPDATE provider_models SET system_prompt = 'new prompt' WHERE id = 'm1'")
        .execute(&*pool)
        .await
        .unwrap();
    engine.refresh_cache().await.unwrap();
    assert_eq!(cache_rows(&pool).await, 0);
}

#[tokio::test]
async fn footer_change_purges_response_cache() {
    let (pool, engine) = seeded().await;
    sqlx::query(
        "INSERT INTO response_cache (key, model, response_json, prompt_tokens, completion_tokens) \
         VALUES ('k1', 'model-x', '{}', 1, 1)",
    )
    .execute(&*pool)
    .await
    .unwrap();
    assert_eq!(cache_rows(&pool).await, 1);

    sqlx::query(
        "INSERT INTO gateway_settings (key, value) VALUES ('response_footer', 'new footer') \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .execute(&*pool)
    .await
    .unwrap();
    engine.refresh_cache().await.unwrap();
    assert_eq!(cache_rows(&pool).await, 0);
}
