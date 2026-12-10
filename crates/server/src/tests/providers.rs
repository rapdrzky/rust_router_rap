use super::common::*;
use crate::transport::api::{ProviderInput, create_provider_handler, list_providers};
use axum::extract::Json;
use axum::http::StatusCode;
use engine::SharedState;
use providers::router::RoutingEngine;
use std::sync::Arc;
#[tokio::test]
async fn test_create_provider() {
    let pool = test_db("create-provider").await;
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let input = Json(ProviderInput {
        name: "TestProvider".into(),
        provider_type: "openai".into(),
        api_key: "sk-prov-test-999".into(),
        base_url: None,
        priority_weight: None,
        system_prompt: None,
        response_footer: None,
        rpm: None,
        timeout_secs: None,
        custom_headers: None,
    });
    let (status, payload) = response_parts(create_provider_handler(
        axum::extract::State(app_state(&shared, engine)),
        input,
    ))
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(payload.get("id").is_some(), "response must include id");
    assert_eq!(payload["api_key_masked"], "sk-prov-te******");
}
#[tokio::test]
async fn create_provider_treats_blank_base_url_as_unset() {
    let pool = test_db("create-provider-blank-url").await;
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let mk = |name: &str, base_url: Option<&str>| {
        Json(ProviderInput {
            name: name.to_string(),
            provider_type: "openai".into(),
            api_key: "sk-blank-url".into(),
            base_url: base_url.map(str::to_string),
            priority_weight: None,
            system_prompt: None,
            response_footer: None,
            rpm: None,
            timeout_secs: None,
            custom_headers: None,
        })
    };
    for (name, base_url) in [
        ("BlankUrl", Some("")),
        ("SpacesUrl", Some("   ")),
        ("NoUrl", None),
    ] {
        let (status, payload) = response_parts(create_provider_handler(
            axum::extract::State(app_state(&shared, engine.clone())),
            mk(name, base_url),
        ))
        .await;
        assert_eq!(status, StatusCode::CREATED, "{name} must be created");
        assert!(
            payload["base_url"].is_null(),
            "{name}: a blank URL must store NULL, got {}",
            payload["base_url"]
        );
    }
}
#[tokio::test]
async fn create_provider_duplicate_name_is_conflict() {
    let pool = test_db("create-provider-dup").await;
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let mk = |name: &str| {
        Json(ProviderInput {
            name: name.to_string(),
            provider_type: "openai".into(),
            api_key: "sk-dup".into(),
            base_url: None,
            priority_weight: None,
            system_prompt: None,
            response_footer: None,
            rpm: None,
            timeout_secs: None,
            custom_headers: None,
        })
    };
    let (first, _) = response_parts(create_provider_handler(
        axum::extract::State(app_state(&shared, engine.clone())),
        mk("Twin"),
    ))
    .await;
    assert_eq!(first, StatusCode::CREATED);
    let (second, payload) = response_parts(create_provider_handler(
        axum::extract::State(app_state(&shared, engine.clone())),
        mk("Twin"),
    ))
    .await;
    assert_eq!(second, StatusCode::CONFLICT);
    assert_eq!(
        payload["error"]["code"], "provider_name_taken",
        "the conflict must carry a stable code"
    );
    let msg = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(
        msg.contains("Twin"),
        "the conflict must name the provider, got {msg:?}"
    );
}
#[tokio::test]
async fn create_provider_rejects_whitespace_name() {
    let pool = test_db("create-provider-blank-name").await;
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (status, _) = response_parts(create_provider_handler(
        axum::extract::State(app_state(&shared, engine)),
        Json(ProviderInput {
            name: "   ".into(),
            provider_type: "openai".into(),
            api_key: "sk-x".into(),
            base_url: None,
            priority_weight: None,
            system_prompt: None,
            response_footer: None,
            rpm: None,
            timeout_secs: None,
            custom_headers: None,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
#[tokio::test]
async fn test_list_providers() {
    let pool = test_db("list-providers").await;
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    for (name, ptype, key) in &[
        ("ProvA", "openai", "sk-prova-aaaa"),
        ("ProvB", "anthropic", "sk-provb-bbbb"),
    ] {
        let input = Json(ProviderInput {
            name: name.to_string(),
            provider_type: ptype.to_string(),
            api_key: key.to_string(),
            base_url: None,
            priority_weight: None,
            system_prompt: None,
            response_footer: None,
            rpm: None,
            timeout_secs: None,
            custom_headers: None,
        });
        let (s, _) = response_parts(create_provider_handler(
            axum::extract::State(app_state(&shared, engine.clone())),
            input,
        ))
        .await;
        assert_eq!(s, StatusCode::CREATED);
    }
    let (status, payload) = response_parts(list_providers(axum::extract::State(shared))).await;
    assert_eq!(status, StatusCode::OK);
    let data = &payload["data"];
    assert!(data.as_array().is_some());
    assert_eq!(
        data.as_array().unwrap().len(),
        2,
        "must list exactly 2 providers"
    );
    let names: Vec<&str> = data
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"ProvA"));
    assert!(names.contains(&"ProvB"));
    let prov_a = data
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "ProvA")
        .unwrap();
    let keys = prov_a["api_keys"].as_array().unwrap();
    assert_eq!(keys.len(), 1, "one key set; the primary must be listed");
    assert_eq!(keys[0]["is_primary"], true);
    assert_eq!(keys[0]["api_key_masked"], "sk-prova-a******");
    assert!(
        keys[0]["id"].is_null(),
        "the primary has no rotation-row id to delete"
    );
    assert!(
        !serde_json::to_string(prov_a)
            .unwrap()
            .contains("sk-prova-aaaa"),
        "the cleartext key must never reach the client"
    );
}
#[tokio::test]
async fn add_provider_key_joins_the_listed_pool() {
    let pool = test_db("add-provider-key").await;
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (s, _) = response_parts(create_provider_handler(
        axum::extract::State(app_state(&shared, engine.clone())),
        Json(ProviderInput {
            name: "Rot".into(),
            provider_type: "openai".into(),
            api_key: "xxxxxxxx1234".into(),
            base_url: None,
            priority_weight: None,
            system_prompt: None,
            response_footer: None,
            rpm: None,
            timeout_secs: None,
            custom_headers: None,
        }),
    ))
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let pid: String = sqlx::query_scalar("SELECT id FROM providers WHERE name = 'Rot'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (s, added) = response_parts(crate::transport::api::add_provider_key(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path(pid),
        Json(crate::transport::api::RotationKeyInput {
            api_key: "sk-extra-5678".into(),
            keys: Vec::new(),
            label: None,
        }),
    ))
    .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(added["added"], 1);
    assert_eq!(added["api_key_masked"], "sk-extra-5******");
    let (_, body) = response_parts(list_providers(axum::extract::State(shared))).await;
    let keys = body["data"][0]["api_keys"].as_array().unwrap();
    assert_eq!(keys.len(), 2, "primary + one rotation key");
    assert_eq!(keys[0]["is_primary"], true);
    assert_eq!(keys[0]["api_key_masked"], "xxxxxxxx12******");
    assert_eq!(keys[1]["is_primary"], false);
    assert_eq!(keys[1]["api_key_masked"], "sk-extra-5******");
    assert!(
        keys[1]["id"].as_str().is_some(),
        "rotation rows stay deletable"
    );
}
