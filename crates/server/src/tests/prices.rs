use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::response::IntoResponse;
use providers::proxy::AppState;
use providers::router::RoutingEngine;

use crate::transport::api::{
    PriceDeleteQuery, PriceInput, PriceQuery, delete_price, list_prices, put_price,
};

async fn test_state(tag: &str) -> (std::path::PathBuf, AppState) {
    let dir = std::env::temp_dir().join(format!(
        "raprouter-prices-api-{}-{}-{}",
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

async fn insert_provider(state: &AppState, id: &str) {
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key) VALUES (?, ?, 'openai', 'sk-test')",
    )
    .bind(id)
    .bind(format!("Provider {id}"))
    .execute(&*state.pool)
    .await
    .unwrap();
}

async fn body_json(resp: axum::response::Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn price(
    provider_id: &str,
    model_id: &str,
    effective_from: &str,
    input: i64,
    output: i64,
) -> PriceInput {
    PriceInput {
        provider_id: provider_id.to_string(),
        model_id: model_id.to_string(),
        effective_from: effective_from.to_string(),
        input_micro_per_mtok: input,
        output_micro_per_mtok: output,
        cached_input_micro_per_mtok: None,
        reasoning_micro_per_mtok: None,
    }
}

#[tokio::test]
async fn price_is_saved_listed_and_bare_dates_are_normalised() {
    let (dir, state) = test_state("crud").await;
    insert_provider(&state, "p1").await;

    let created = put_price(
        State(state.clone()),
        Json(PriceInput {
            cached_input_micro_per_mtok: Some(250_000),
            reasoning_micro_per_mtok: Some(4_000_000),
            ..price("p1", "m1", "2026-01-01", 1_000_000, 3_000_000)
        }),
    )
    .await;
    assert_eq!(created.status(), 200);
    let body = body_json(created).await;
    assert_eq!(body["data"]["provider_id"], "p1");
    assert_eq!(body["data"]["model_id"], "m1");
    assert_eq!(body["data"]["effective_from"], "2026-01-01 00:00:00");
    assert_eq!(body["data"]["input_micro_per_mtok"], 1_000_000);
    assert_eq!(body["data"]["cached_input_micro_per_mtok"], 250_000);

    let stored = store::db::prices::price_at(&state.pool, "p1", "m1", "2026-02-01 00:00:00")
        .await
        .expect("saved card is in force");
    assert_eq!(stored.output_micro_per_mtok, 3_000_000);

    let second = put_price(
        State(state.clone()),
        Json(price(
            "p1",
            "m1",
            "2026-06-01 12:00:00",
            2_000_000,
            6_000_000,
        )),
    )
    .await;
    assert_eq!(second.status(), 200);
    let body = body_json(second).await;
    assert_eq!(body["data"]["effective_from"], "2026-06-01 12:00:00");

    let listed = list_prices(
        State(state.clone()),
        Query(PriceQuery {
            provider_id: Some("p1".to_string()),
            model_id: Some("m1".to_string()),
        }),
    )
    .await
    .into_response();
    assert_eq!(listed.status(), 200);
    let body = body_json(listed).await;
    let entries = body["data"].as_array().expect("data array");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["effective_from"], "2026-06-01 12:00:00");
    assert_eq!(entries[1]["effective_from"], "2026-01-01 00:00:00");
    assert_eq!(entries[1]["reasoning_micro_per_mtok"], 4_000_000);

    let all = body_json(
        list_prices(
            State(state.clone()),
            Query(PriceQuery {
                provider_id: None,
                model_id: None,
            }),
        )
        .await
        .into_response(),
    )
    .await;
    assert_eq!(all["data"].as_array().unwrap().len(), 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn bad_prices_and_unknown_providers_are_rejected() {
    let (dir, state) = test_state("validate").await;
    insert_provider(&state, "p1").await;

    let negative = put_price(
        State(state.clone()),
        Json(price("p1", "m1", "2026-01-01", -1, 1_000_000)),
    )
    .await;
    assert_eq!(negative.status(), 400);
    let body = body_json(negative).await;
    assert_eq!(body["error"]["code"], "invalid_price");

    let too_large = put_price(
        State(state.clone()),
        Json(price("p1", "m1", "2026-01-01", 1_000_000_001, 0)),
    )
    .await;
    assert_eq!(too_large.status(), 400);

    let unknown = put_price(
        State(state.clone()),
        Json(price("missing", "m1", "2026-01-01", 1_000_000, 1_000_000)),
    )
    .await;
    assert_eq!(unknown.status(), 404);
    let body = body_json(unknown).await;
    assert_eq!(body["error"]["code"], "provider_not_found");

    let empty_model = put_price(
        State(state.clone()),
        Json(price("p1", "  ", "2026-01-01", 1_000_000, 1_000_000)),
    )
    .await;
    assert_eq!(empty_model.status(), 400);
    let body = body_json(empty_model).await;
    assert_eq!(body["error"]["code"], "invalid_price");

    let bad_date = put_price(
        State(state.clone()),
        Json(price("p1", "m1", "2026-13-40", 1_000_000, 1_000_000)),
    )
    .await;
    assert_eq!(bad_date.status(), 400);

    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM model_prices")
        .fetch_one(&*state.pool)
        .await
        .unwrap();
    assert_eq!(stored, 0, "rejected writes persist nothing");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn delete_removes_only_the_requested_version() {
    let (dir, state) = test_state("delete").await;
    insert_provider(&state, "p1").await;

    for (at, input) in [("2026-01-01", 1_000_000), ("2026-06-01", 2_000_000)] {
        let resp = put_price(
            State(state.clone()),
            Json(price("p1", "m1", at, input, input)),
        )
        .await;
        assert_eq!(resp.status(), 200);
    }

    let removed = delete_price(
        State(state.clone()),
        Query(PriceDeleteQuery {
            provider_id: Some("p1".to_string()),
            model_id: Some("m1".to_string()),
            effective_from: Some("2026-06-01".to_string()),
        }),
    )
    .await;
    assert_eq!(removed.status(), 200);
    let body = body_json(removed).await;
    assert_eq!(body["deleted"], true);

    let remaining = body_json(
        list_prices(
            State(state.clone()),
            Query(PriceQuery {
                provider_id: Some("p1".to_string()),
                model_id: Some("m1".to_string()),
            }),
        )
        .await
        .into_response(),
    )
    .await;
    let entries = remaining["data"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["effective_from"], "2026-01-01 00:00:00");

    let again = delete_price(
        State(state.clone()),
        Query(PriceDeleteQuery {
            provider_id: Some("p1".to_string()),
            model_id: Some("m1".to_string()),
            effective_from: Some("2026-06-01 00:00:00".to_string()),
        }),
    )
    .await;
    assert_eq!(again.status(), 404);
    let body = body_json(again).await;
    assert_eq!(body["error"]["code"], "price_not_found");

    let older_in_force =
        store::db::prices::price_at(&state.pool, "p1", "m1", "2026-07-01 00:00:00")
            .await
            .expect("the older version still applies");
    assert_eq!(older_in_force.input_micro_per_mtok, 1_000_000);

    let missing_params = delete_price(
        State(state),
        Query(PriceDeleteQuery {
            provider_id: None,
            model_id: Some("m1".to_string()),
            effective_from: Some("2026-01-01".to_string()),
        }),
    )
    .await;
    assert_eq!(missing_params.status(), 400);
    std::fs::remove_dir_all(&dir).unwrap();
}
