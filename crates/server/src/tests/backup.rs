use super::common::*;
use crate::transport::api::{
    ExportInput, ImportInput, config_export, config_import, export_providers, import_providers,
};
use axum::extract::Json;
use axum::http::StatusCode;
use engine::SharedState;
use providers::router::RoutingEngine;
use std::sync::Arc;
#[tokio::test]
async fn export_omits_keys_and_import_is_additive() {
    let pool = test_db("export-import").await;
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, priority_weight, rpm) \
         VALUES (1, 'existing', 'openai', 'sk-secret', 3, 60)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let (status, body) =
        response_parts(export_providers(axum::extract::State(shared.clone()))).await;
    assert_eq!(status, StatusCode::OK);
    let serialized = serde_json::to_string(&body).unwrap();
    assert!(
        !serialized.contains("sk-secret"),
        "export must not carry the key"
    );
    assert_eq!(body["data"][0]["name"], "existing");
    assert_eq!(body["data"][0]["rpm"], 60);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let payload = serde_json::json!({
        "version": 1,
        "data": [
            { "name": "existing", "provider_type": "openai", "base_url": "https://api.example.com" },
            { "name": "imported", "provider_type": "openai", "base_url": "https://api.other.com", "rpm": 10 }
        ]
    });
    let (status, body) = response_parts(import_providers(
        axum::extract::State(app_state(&shared, engine.clone())),
        Json(payload),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["created"], 1);
    assert_eq!(body["skipped"][0], "existing");
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM providers WHERE name = 'imported'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
    let bad = serde_json::json!({ "data": [{ "name": "bad", "provider_type": "openai", "base_url": "http://10.0.0.5" }] });
    let (_, body) = response_parts(import_providers(
        axum::extract::State(app_state(&shared, engine.clone())),
        Json(bad),
    ))
    .await;
    assert_eq!(body["created"], 0);
    assert_eq!(body["failed"].as_array().unwrap().len(), 1);
}
#[tokio::test]
async fn config_backup_never_widens_an_incomplete_api_key_scope() {
    let target = test_db("cfg-scope-widen").await;
    let shared: SharedState = Arc::new(target.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let cases = [
        serde_json::json!({
            "name": "flagged", "providers": ["a"], "models": [], "scope_incomplete": true,
        }),
        serde_json::json!({ "name": "no-scope" }),
    ];
    for entry in cases {
        let name = entry["name"].as_str().unwrap().to_string();
        let payload = serde_json::json!({
            "version": 1, "providers": [], "proxies": [], "api_keys": [entry],
        });
        let bundle =
            crate::infra::config_bundle::seal_bundle("correct horse battery", &payload, Vec::new())
                .unwrap();
        let (status, body) = response_parts(config_import(
            axum::extract::State(app_state(&shared, engine.clone())),
            Json(ImportInput {
                password: "correct horse battery".into(),
                bundle,
            }),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(
            body["failed"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f.as_str().unwrap().contains(&name)),
            "key '{name}' must be refused: {body}"
        );
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_keys WHERE name = ?")
            .bind(&name)
            .fetch_one(&target)
            .await
            .unwrap();
        assert_eq!(
            n, 0,
            "key '{name}' must not exist with an unrestricted scope"
        );
    }
}
#[tokio::test]
async fn config_backup_imports_a_deliberately_unrestricted_api_key() {
    let target = test_db("cfg-scope-open").await;
    let shared: SharedState = Arc::new(target.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let payload = serde_json::json!({
        "version": 1, "providers": [], "proxies": [],
        "api_keys": [{ "name": "open-key", "providers": [], "models": [], "rpm": 3 }],
    });
    let bundle =
        crate::infra::config_bundle::seal_bundle("correct horse battery", &payload, Vec::new())
            .unwrap();
    let (status, body) = response_parts(config_import(
        axum::extract::State(app_state(&shared, engine)),
        Json(ImportInput {
            password: "correct horse battery".into(),
            bundle,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["api_keys"]["created"], 1, "{body}");
    assert!(body["failed"].as_array().unwrap().is_empty(), "{body}");
    let scoped: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_key_providers")
        .fetch_one(&target)
        .await
        .unwrap();
    assert_eq!(scoped, 0, "an empty scope stays empty (all providers)");
}
#[tokio::test]
async fn config_backup_roundtrip_restores_a_fresh_install() {
    let source = test_db("cfg-export-src").await;
    seed_source(&source).await;
    let shared: SharedState = Arc::new(source.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (status, body) = response_parts(config_export(
        axum::extract::State(app_state(&shared, engine.clone())),
        Json(ExportInput {
            password: "correct horse battery".into(),
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "export failed: {body}");
    assert_eq!(body["summary"]["providers"], 2);
    assert_eq!(body["summary"]["proxies"], 1);
    assert_eq!(body["summary"]["api_keys"], 1);
    let bundle = body["bundle"].as_str().unwrap().to_string();
    for secret in ["sk-ant-live", "sk-openai-live", "sk-ant-rotation", "hash-1"] {
        assert!(!bundle.contains(secret), "export leaked {secret}");
    }
    let target = test_db("cfg-import-dst").await;
    let target_shared: SharedState = Arc::new(target.clone());
    let target_engine = Arc::new(RoutingEngine::new(target_shared.clone()));
    target_engine.refresh_cache().await.unwrap();
    let (status, body) = response_parts(config_import(
        axum::extract::State(app_state(&target_shared, target_engine.clone())),
        Json(ImportInput {
            password: "correct horse battery".into(),
            bundle: bundle.clone(),
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "import failed: {body}");
    assert_eq!(body["providers"]["created"], 2);
    assert_eq!(body["proxies"]["created"], 1);
    assert_eq!(body["api_keys"]["created"], 1);
    assert_eq!(
        body["failed"].as_array().unwrap().len(),
        0,
        "no unresolved references: {body}"
    );
    let sealed: String =
        sqlx::query_scalar("SELECT api_key FROM providers WHERE name = 'anthropic'")
            .fetch_one(&target)
            .await
            .unwrap();
    assert_ne!(sealed, "sk-ant-live", "credential must be stored sealed");
    assert_eq!(
        crypto::secrets::open_in("providers.api_key", &sealed).unwrap(),
        "sk-ant-live",
        "restored credential must open under the new install's master key"
    );
    let rotation: String = sqlx::query_scalar("SELECT api_key FROM provider_api_keys WHERE provider_id = (SELECT id FROM providers WHERE name = 'anthropic')")
        .fetch_one(&target)
        .await
        .unwrap();
    assert_eq!(
        crypto::secrets::open_in("provider_api_keys.api_key", &rotation).unwrap(),
        "sk-ant-rotation"
    );
    let proxy_name: Option<String> = sqlx::query_scalar(
        "SELECT p.name FROM proxies p JOIN providers pr ON pr.proxy_id = p.id WHERE pr.name = 'anthropic'",
    )
    .fetch_one(&target)
    .await
    .unwrap();
    assert_eq!(
        proxy_name.as_deref(),
        Some("px"),
        "proxy assignment restored by name"
    );
    let (alias, prompt, enabled): (Option<String>, Option<String>, bool) = sqlx::query_as(
        "SELECT alias, system_prompt, enabled FROM provider_models \
         WHERE provider_id = (SELECT id FROM providers WHERE name = 'anthropic') AND model_id = 'claude-sonnet-4'",
    )
    .fetch_one(&target)
    .await
    .unwrap();
    assert_eq!(alias.as_deref(), Some("sonnet"));
    assert_eq!(prompt.as_deref(), Some("injected"));
    assert!(enabled);
    let disabled: bool = sqlx::query_scalar(
        "SELECT enabled FROM provider_models \
         WHERE provider_id = (SELECT id FROM providers WHERE name = 'openai') AND model_id = 'gpt-4o'",
    )
    .fetch_one(&target)
    .await
    .unwrap();
    assert!(
        !disabled,
        "a taken-out model must stay out of service after a restore"
    );
    let (quota, rpm): (Option<i64>, Option<i64>) =
        sqlx::query_as("SELECT daily_quota, rpm FROM api_keys WHERE name = 'cursor-cli'")
            .fetch_one(&target)
            .await
            .unwrap();
    assert_eq!(quota, Some(500));
    assert_eq!(rpm, Some(10));
    let issued = body["new_api_keys"].as_array().unwrap();
    assert_eq!(issued.len(), 1);
    assert!(
        issued[0]["api_key"]
            .as_str()
            .unwrap()
            .starts_with("rr_nokey")
    );
    let scoped: String = sqlx::query_scalar(
        "SELECT pr.name FROM api_key_providers kp JOIN providers pr ON pr.id = kp.provider_id \
         WHERE kp.key_id = (SELECT id FROM api_keys WHERE name = 'cursor-cli')",
    )
    .fetch_one(&target)
    .await
    .unwrap();
    assert_eq!(scoped, "anthropic");
}
#[tokio::test]
async fn config_backup_import_is_additive_and_never_deletes() {
    let source = test_db("cfg-additive-src").await;
    seed_source(&source).await;
    let shared: SharedState = Arc::new(source);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (_, body) = response_parts(config_export(
        axum::extract::State(app_state(&shared, engine)),
        Json(ExportInput {
            password: "correct horse battery".into(),
        }),
    ))
    .await;
    let bundle = body["bundle"].as_str().unwrap().to_string();
    let target = test_db("cfg-additive-dst").await;
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, base_url, priority_weight) \
         VALUES (1, 'anthropic', 'anthropic', 'stale', 'https://api.anthropic.com/v1', 99)",
    )
    .execute(&target)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, base_url, priority_weight) \
         VALUES (2, 'local-only', 'openai', 'x', 'https://local.example.com/v1', 1)",
    )
    .execute(&target)
    .await
    .unwrap();
    let target_shared: SharedState = Arc::new(target.clone());
    let target_engine = Arc::new(RoutingEngine::new(target_shared.clone()));
    target_engine.refresh_cache().await.unwrap();
    let (status, body) = response_parts(config_import(
        axum::extract::State(app_state(&target_shared, target_engine)),
        Json(ImportInput {
            password: "correct horse battery".into(),
            bundle,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["providers"]["updated"], 1,
        "anthropic updated in place"
    );
    assert_eq!(body["providers"]["created"], 1, "openai created");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM providers WHERE name = 'anthropic'")
        .fetch_one(&target)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let weight: i64 =
        sqlx::query_scalar("SELECT priority_weight FROM providers WHERE name = 'anthropic'")
            .fetch_one(&target)
            .await
            .unwrap();
    assert_eq!(weight, 5, "the bundle's value wins for a matched name");
    let untouched: i64 =
        sqlx::query_scalar("SELECT priority_weight FROM providers WHERE name = 'local-only'")
            .fetch_one(&target)
            .await
            .unwrap();
    assert_eq!(untouched, 1);
}
#[tokio::test]
async fn config_backup_wrong_password_changes_nothing() {
    let source = test_db("cfg-wrongpw-src").await;
    seed_source(&source).await;
    let shared: SharedState = Arc::new(source);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (_, body) = response_parts(config_export(
        axum::extract::State(app_state(&shared, engine)),
        Json(ExportInput {
            password: "correct horse battery".into(),
        }),
    ))
    .await;
    let bundle = body["bundle"].as_str().unwrap().to_string();
    let target = test_db("cfg-wrongpw-dst").await;
    let target_shared: SharedState = Arc::new(target.clone());
    let target_engine = Arc::new(RoutingEngine::new(target_shared.clone()));
    target_engine.refresh_cache().await.unwrap();
    let (status, body) = response_parts(config_import(
        axum::extract::State(app_state(&target_shared, target_engine)),
        Json(ImportInput {
            password: "wrong horse battery".into(),
            bundle,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("wrong password"),
        "got: {body}"
    );
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM providers")
        .fetch_one(&target)
        .await
        .unwrap();
    assert_eq!(n, 0, "a refused import must not write anything");
}
#[tokio::test]
async fn config_backup_rejects_a_short_password() {
    let pool = test_db("cfg-shortpw").await;
    let shared: SharedState = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (status, body) = response_parts(config_export(
        axum::extract::State(app_state(&shared, engine.clone())),
        Json(ExportInput {
            password: "short".into(),
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("at least 8"),
        "got: {body}"
    );
    let (status, _) = response_parts(config_import(
        axum::extract::State(app_state(&shared, engine)),
        Json(ImportInput {
            password: "short".into(),
            bundle: "{}".into(),
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
#[tokio::test]
async fn config_backup_reports_unresolved_references() {
    let target = test_db("cfg-dangling").await;
    let shared: SharedState = Arc::new(target.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let payload = serde_json::json!({
        "version": 1,
        "providers": [],
        "proxies": [],
        "api_keys": [{
            "name": "scoped",
            "providers": ["ghost"],
            "models": [],
        }],
    });
    let bundle =
        crate::infra::config_bundle::seal_bundle("correct horse battery", &payload, Vec::new())
            .unwrap();
    let (status, body) = response_parts(config_import(
        axum::extract::State(app_state(&shared, engine)),
        Json(ImportInput {
            password: "correct horse battery".into(),
            bundle,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let failed = body["failed"].as_array().unwrap();
    assert!(
        failed.iter().any(|f| f.as_str().unwrap().contains("ghost")),
        "the unresolved references must be reported: {body}"
    );
    let keys: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_keys")
        .fetch_one(&target)
        .await
        .unwrap();
    assert_eq!(
        keys, 0,
        "an unresolvable scope must not become an all-provider key"
    );
}
#[tokio::test]
async fn config_backup_refuses_a_provider_with_a_missing_proxy() {
    let target = test_db("cfg-missing-proxy").await;
    let shared: SharedState = Arc::new(target.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let payload = serde_json::json!({
        "version": 1,
        "providers": [{
            "name": "p", "provider_type": "openai", "api_key": "sk-x",
            "base_url": "https://api.example.com", "proxy": "px",
        }],
        "proxies": [],
        "api_keys": [],
    });
    let bundle =
        crate::infra::config_bundle::seal_bundle("correct horse battery", &payload, Vec::new())
            .unwrap();
    let (status, body) = response_parts(config_import(
        axum::extract::State(app_state(&shared, engine)),
        Json(ImportInput {
            password: "correct horse battery".into(),
            bundle,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["failed"][0]
            .as_str()
            .unwrap()
            .contains("unknown proxy"),
        "got: {body}"
    );
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM providers")
        .fetch_one(&target)
        .await
        .unwrap();
    assert_eq!(n, 0, "the provider must not be created without its proxy");
}
#[tokio::test]
async fn config_backup_refuses_an_unknown_payload_version() {
    let pool = test_db("cfg-version").await;
    let shared: SharedState = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let payload =
        serde_json::json!({ "version": 99, "providers": [], "proxies": [], "api_keys": [] });
    let bundle =
        crate::infra::config_bundle::seal_bundle("correct horse battery", &payload, Vec::new())
            .unwrap();
    let (status, body) = response_parts(config_import(
        axum::extract::State(app_state(&shared, engine)),
        Json(ImportInput {
            password: "correct horse battery".into(),
            bundle,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unsupported config version"),
        "got: {body}"
    );
}
#[tokio::test]
async fn config_backup_routes_are_mounted() {
    let pool = test_db("cfg-routes").await;
    let shared: SharedState = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(shared.clone(), app_state(&shared, engine));
    let (status, body) = call_route(
        &app,
        "POST",
        "/config/export",
        Some(r#"{"password":"correct horse battery"}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "POST /config/export must be mounted: {body}"
    );
    assert!(
        body["bundle"]
            .as_str()
            .unwrap()
            .contains("raprouter-config")
    );
    let (status, body) = call_route(
        &app,
        "POST",
        "/config/import",
        Some(r#"{"password":"correct horse battery","bundle":"{}"}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a malformed bundle is the caller's error: {body}"
    );
    assert!(body["error"].is_object());
    assert!(body["error"]["code"].is_string());
    let (status, _) = call_route(&app, "GET", "/config/export", None).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn config_backup_carries_prompts_settings_oauth_and_overrides() {
    let target = test_db("cfg-full-scope").await;
    let shared: SharedState = Arc::new(target.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let payload = serde_json::json!({
        "version": 1,
        "proxies": [],
        "providers": [{
            "name": "full-provider",
            "provider_type": "openai",
            "api_key": "up-key",
            "base_url": "https://example.com",
            "models": [{ "model_id": "model-a", "enabled": true }]
        }],
        "api_keys": [{
            "name": "full-key",
            "is_active": true,
            "providers": ["full-provider"],
            "models": ["model-a"],
            "catalog_overrides": [{
                "provider": "full-provider",
                "model_id": "model-a",
                "alias": "alias-a",
                "system_prompt": "be terse",
                "response_footer": "key footer"
            }]
        }],
        "response_footer": "global footer",
        "gateway_settings": [{ "key": "request_timeout_secs", "value": "123" }],
        "prompt_library": [{ "name": "house-style", "content": "Write plainly", "enabled": true }],
        "oauth_connections": [{
            "provider": "codex",
            "name": "codex-main",
            "access_token": "oauth-access",
            "models": [{ "model_id": "gpt-x", "enabled": true }]
        }]
    });
    let bundle =
        crate::infra::config_bundle::seal_bundle("correct horse battery", &payload, Vec::new())
            .unwrap();
    let (status, body) = response_parts(config_import(
        axum::extract::State(app_state(&shared, engine.clone())),
        Json(ImportInput {
            password: "correct horse battery".into(),
            bundle,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let prompt: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM prompt_library WHERE name = 'house-style'")
            .fetch_one(&target)
            .await
            .unwrap();
    assert_eq!(prompt, 1);
    let setting: String =
        sqlx::query_scalar("SELECT value FROM gateway_settings WHERE key = 'request_timeout_secs'")
            .fetch_one(&target)
            .await
            .unwrap();
    assert_eq!(setting, "123");
    let oauth: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM oauth_connections WHERE provider = 'codex' AND name = 'codex-main'",
    )
    .fetch_one(&target)
    .await
    .unwrap();
    assert_eq!(oauth, 1);
    let oauth_model: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM oauth_models WHERE model_id = 'gpt-x'")
            .fetch_one(&target)
            .await
            .unwrap();
    assert_eq!(oauth_model, 1);
    let overrides: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_key_catalog_overrides")
        .fetch_one(&target)
        .await
        .unwrap();
    assert_eq!(overrides, 1);
}
