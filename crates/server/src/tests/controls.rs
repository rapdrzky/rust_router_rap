use super::common::*;
use crate::transport::api::{
    Clearable, ProviderUpdate, export_providers, list_providers, update_provider,
};
use axum::extract::Json;
use axum::http::StatusCode;
use engine::SharedState;
use providers::router::RoutingEngine;
use serde_json::Value;
use std::sync::Arc;
#[test]
fn custom_headers_reject_reserved_names() {
    use engine::upstream::{HeaderPair, validate_custom_headers};
    let reserved = [
        "authorization",
        "X-Api-Key",
        "Content-Type",
        "Host",
        "connection",
    ];
    for name in reserved {
        let pairs = vec![HeaderPair {
            name: name.into(),
            value: "x".into(),
        }];
        assert!(
            validate_custom_headers(&pairs).is_err(),
            "{name} must be rejected as gateway-managed"
        );
    }
    let ok = validate_custom_headers(&[HeaderPair {
        name: "x-org".into(),
        value: "acme".into(),
    }])
    .unwrap();
    assert_eq!(ok.len(), 1);
    assert!(
        validate_custom_headers(&[HeaderPair {
            name: "x-bad".into(),
            value: "a\r\nHost: evil".into()
        }])
        .is_err()
    );
    assert!(
        validate_custom_headers(&[HeaderPair {
            name: "".into(),
            value: "v".into()
        }])
        .is_err()
    );
}
#[tokio::test]
async fn provider_update_with_empty_headers_edits_and_clears() {
    let pool = test_db("provider-empty-headers").await;
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, priority_weight, rpm, timeout_secs, custom_headers) \
         VALUES (1, 'p', 'mock', 'k', 1, 60, 45, '[{\"name\":\"x-org\",\"value\":\"acme\"}]')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (status, body) = response_parts(update_provider(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path("1".to_string()),
        Json(ProviderUpdate {
            name: Some("renamed".into()),
            provider_type: Some("auto".into()),
            api_key: None,
            base_url: Some(Clearable::Null),
            priority_weight: None,
            is_active: Some(true),
            system_prompt: Some(String::new()),
            response_footer: None,
            rpm: Some(Clearable::Null),
            timeout_secs: Some(Clearable::Null),
            custom_headers: Some(Vec::new()),
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["updated"], true,
        "an edit carrying an empty header list must still match its row: {body}"
    );
    let (_, listed) = response_parts(list_providers(axum::extract::State(shared.clone()))).await;
    assert_eq!(listed["data"][0]["name"], "renamed");
    assert_eq!(listed["data"][0]["rpm"], Value::Null);
    assert_eq!(listed["data"][0]["timeout_secs"], Value::Null);
    assert_eq!(listed["data"][0]["base_url"], Value::Null);
    assert_eq!(
        listed["data"][0]["custom_headers"]
            .as_array()
            .map(|a| a.len()),
        Some(0),
        "an empty list clears the stored headers"
    );
}
#[tokio::test]
async fn provider_controls_round_trip_and_reach_the_engine() {
    let pool = test_db("provider-controls").await;
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, priority_weight) \
         VALUES (1, 'p', 'mock', 'k', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, is_valid) VALUES (1, 'basic', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (status, _) = response_parts(update_provider(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path("1".to_string()),
        Json(ProviderUpdate {
            name: None,
            provider_type: None,
            api_key: None,
            base_url: None,
            priority_weight: None,
            is_active: None,
            system_prompt: Some("PROVIDER RULE".into()),
            response_footer: None,
            rpm: Some(Clearable::Value(120)),
            timeout_secs: Some(Clearable::Value(45)),
            custom_headers: Some(vec![engine::upstream::HeaderPair {
                name: "x-org".into(),
                value: "acme".into(),
            }]),
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        engine.provider_prompt_for("1".to_string()).await.as_deref(),
        Some("PROVIDER RULE")
    );
    let (_, body) = response_parts(list_providers(axum::extract::State(shared.clone()))).await;
    assert_eq!(body["data"][0]["rpm"], 120);
    assert_eq!(body["data"][0]["timeout_secs"], 45);
    assert_eq!(body["data"][0]["custom_headers"][0]["name"], "x-org");
    assert_eq!(body["data"][0]["system_prompt"], "PROVIDER RULE");
    let (status, _) = response_parts(update_provider(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path("1".to_string()),
        Json(ProviderUpdate {
            name: None,
            provider_type: None,
            api_key: None,
            base_url: None,
            priority_weight: None,
            is_active: None,
            system_prompt: None,
            response_footer: None,
            rpm: None,
            timeout_secs: None,
            custom_headers: Some(vec![engine::upstream::HeaderPair {
                name: "authorization".into(),
                value: "Bearer x".into(),
            }]),
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
#[tokio::test]
async fn provider_response_footer_round_trip() {
    let pool = test_db("provider-footer").await;
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, priority_weight) \
         VALUES (1, 'p', 'mock', 'k', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (status, _) = response_parts(update_provider(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path("1".to_string()),
        Json(ProviderUpdate {
            name: None,
            provider_type: None,
            api_key: None,
            base_url: None,
            priority_weight: None,
            is_active: None,
            system_prompt: None,
            response_footer: Some("  served by Rap Router  ".into()),
            rpm: None,
            timeout_secs: None,
            custom_headers: None,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    let stored: Option<String> =
        sqlx::query_scalar("SELECT response_footer FROM providers WHERE id = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored.as_deref(), Some("served by Rap Router"));
    let (_, listed) = response_parts(list_providers(axum::extract::State(shared.clone()))).await;
    assert_eq!(listed["data"][0]["response_footer"], "served by Rap Router");
    let (_, exported) =
        response_parts(export_providers(axum::extract::State(shared.clone()))).await;
    assert_eq!(
        exported["data"][0]["response_footer"], "served by Rap Router",
        "a footer missing from the export would vanish on a move: {exported}"
    );
    let (status, _) = response_parts(update_provider(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path("1".to_string()),
        Json(ProviderUpdate {
            name: None,
            provider_type: None,
            api_key: None,
            base_url: None,
            priority_weight: None,
            is_active: None,
            system_prompt: None,
            response_footer: Some("   ".into()),
            rpm: None,
            timeout_secs: None,
            custom_headers: None,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    let cleared: Option<String> =
        sqlx::query_scalar("SELECT response_footer FROM providers WHERE id = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(cleared, None, "a blank footer must clear the column");
    let (_, listed) = response_parts(list_providers(axum::extract::State(shared))).await;
    assert_eq!(listed["data"][0]["response_footer"], Value::Null);
}
#[tokio::test]
async fn provider_rpm_ceiling_admits_under_and_refuses_over() {
    let pool = test_db("provider-rpm").await;
    let engine = Arc::new(RoutingEngine::new(Arc::new(pool)));
    assert!(
        engine.admit_provider("7".to_string(), 2).await.is_ok(),
        "first under the ceiling"
    );
    assert!(
        engine.admit_provider("7".to_string(), 2).await.is_ok(),
        "second under the ceiling"
    );
    let over = engine.admit_provider("7".to_string(), 2).await;
    assert!(over.is_err(), "third attempt must be refused");
    assert!(over.unwrap_err().contains("rpm ceiling"));
}
#[tokio::test]
async fn bulk_disable_failed_targets_only_invalid_rows() {
    let pool = test_db("bulk-models").await;
    sqlx::query("INSERT INTO providers (id, name, type, api_key, priority_weight) VALUES (1, 'p', 'mock', 'k', 1)")
        .execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, is_valid) VALUES (1, 'good', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, is_valid) VALUES (1, 'dead', 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, is_valid) VALUES (1, 'new', NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (status, body) = response_parts(crate::transport::api::bulk_provider_models(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path("1".to_string()),
        Json(crate::transport::api::BulkModelAction {
            action: "disable_failed".into(),
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["updated"], 1, "exactly the one failed row");
    let states: Vec<(String, bool)> = sqlx::query_as(
        "SELECT model_id, enabled FROM provider_models WHERE provider_id = 1 ORDER BY model_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        states,
        vec![
            ("dead".into(), false),
            ("good".into(), true),
            ("new".into(), true)
        ]
    );
    assert!(engine.resolve("p/dead").await.is_err());
    assert!(engine.resolve("p/good").await.is_ok());
    let (status, _) = response_parts(crate::transport::api::bulk_provider_models(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path("1".to_string()),
        Json(crate::transport::api::BulkModelAction {
            action: "nope".into(),
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
