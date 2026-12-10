use super::common::*;
use crate::transport::api::{ExportInput, ImportInput, config_export, config_import};
use axum::extract::Json;
use axum::http::StatusCode;
use engine::SharedState;
use providers::router::RoutingEngine;
use std::sync::Arc;
#[tokio::test]
async fn test_catalog_reset_route_surface() {
    let pool = test_db("catalog-reset-routes").await;
    sqlx::query("INSERT INTO providers (id, name, type, api_key, priority_weight) VALUES (1, 'p', 'mock', 'k', 1)")
        .execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, alias, system_prompt, is_valid) \
         VALUES (1, 'a', 'aa', 'be terse', 1), (1, 'b', 'bb', NULL, 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(
        shared.clone(),
        app_state(&shared, engine.clone()),
    );
    assert!(
        engine.resolve("p/aa").await.is_ok(),
        "the alias must route under its provider"
    );
    let (status, body) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1/reset",
        Some(r#"{"model_id":"a","alias":true}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "PUT /catalog/provider/:id/reset must be mounted: {body}"
    );
    assert_eq!(body["updated"], 1);
    let row: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT alias, system_prompt FROM provider_models WHERE provider_id = 1 AND model_id = 'a'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.0, None, "the alias must be cleared");
    assert_eq!(
        row.1.as_deref(),
        Some("be terse"),
        "resetting the name must not drop the prompt"
    );
    assert!(
        engine.map_model("1".to_string(), "p/aa").await.is_none(),
        "the cleared alias must leave the model map"
    );
    assert_eq!(
        engine.map_model("1".to_string(), "p/a").await.as_deref(),
        Some("a"),
        "the real id still maps"
    );
    let (status, _) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1/reset",
        Some(r#"{"model_id":"b","system_prompt":true}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let alias: Option<String> = sqlx::query_scalar(
        "SELECT alias FROM provider_models WHERE provider_id = 1 AND model_id = 'b'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        alias.as_deref(),
        Some("bb"),
        "resetting the prompt must not drop the alias"
    );
    let (status, body) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1/reset",
        Some(r#"{"alias":true,"system_prompt":true}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["updated"], 2, "every row of the catalog is in scope");
    let remaining: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM provider_models WHERE provider_id = 1 AND (alias IS NOT NULL OR system_prompt IS NOT NULL)",
    ).fetch_one(&pool).await.unwrap();
    assert_eq!(remaining, 0, "a catalog-wide reset must clear every row");
    let (status, _) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1/reset",
        Some(r#"{"model_id":"nope","alias":true}"#),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = call_route(&app, "PUT", "/catalog/provider/1/reset", Some("{}")).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a reset with no field selected is a no-op: {body}"
    );
    assert_error(&body);
}
#[tokio::test]
async fn catalog_edit_saves_response_footer_and_listings_show_it() {
    let pool = test_db("catalog-footer-edit").await;
    sqlx::query("INSERT INTO providers (id, name, type, api_key, priority_weight) VALUES (1, 'p', 'mock', 'k', 1)")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO provider_models (provider_id, model_id) VALUES (1, 'a'), (1, 'b')")
        .execute(&pool)
        .await
        .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(
        shared.clone(),
        app_state(&shared, engine.clone()),
    );
    let (status, body) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1",
        Some(r#"{"model_id":"a","alias":"aa","system_prompt":"be terse","response_footer":"  served by Rap Router  "}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "PUT /catalog/provider/:id must accept response_footer: {body}"
    );
    assert_eq!(body["response_footer"], "served by Rap Router");
    let stored: (Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT alias, system_prompt, response_footer FROM provider_models \
         WHERE provider_id = 1 AND model_id = 'a'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored.2.as_deref(), Some("served by Rap Router"));
    let (status, body) = call_route(&app, "GET", "/providers/1/models/list", None).await;
    assert_eq!(status, StatusCode::OK);
    let rows = body["data"].as_array().unwrap();
    let row_a = rows.iter().find(|r| r["model_id"] == "a").unwrap();
    assert_eq!(row_a["response_footer"], "served by Rap Router");
    assert_eq!(row_a["alias"], "aa");
    let row_b = rows.iter().find(|r| r["model_id"] == "b").unwrap();
    assert!(row_b["response_footer"].is_null(), "row b has none");
    let (status, body) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1",
        Some(r#"{"model_id":"a","alias":"aa","response_footer":""}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["response_footer"].is_null(),
        "a blank footer clears the row: {body}"
    );
    let cleared: Option<String> =
        sqlx::query_scalar("SELECT response_footer FROM provider_models WHERE model_id = 'a'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(cleared, None);
}
#[tokio::test]
async fn catalog_reset_clears_response_footer_per_row_and_bulk() {
    let pool = test_db("catalog-footer-reset").await;
    sqlx::query("INSERT INTO providers (id, name, type, api_key, priority_weight) VALUES (1, 'p', 'mock', 'k', 1)")
        .execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, alias, system_prompt, response_footer) \
         VALUES (1, 'a', 'aa', NULL, 'fa'), \
                (1, 'b', NULL, NULL, 'fb'), \
                (1, 'c', 'cc', 'rule', NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(
        shared.clone(),
        app_state(&shared, engine.clone()),
    );
    let (status, body) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1/reset",
        Some(r#"{"response_footer":true}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "PUT /catalog/provider/:id/reset must accept the flag: {body}"
    );
    assert_eq!(body["updated"], 2, "only rows carrying a footer count");
    assert_eq!(body["response_footer"], true);
    let footers_left: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM provider_models WHERE provider_id = 1 AND response_footer IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(footers_left, 0);
    let kept: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT alias, system_prompt FROM provider_models WHERE provider_id = 1 AND model_id = 'c'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept.0.as_deref(), Some("cc"));
    assert_eq!(kept.1.as_deref(), Some("rule"));
    sqlx::query("UPDATE provider_models SET response_footer = 'fc' WHERE model_id = 'c'")
        .execute(&pool)
        .await
        .unwrap();
    let (status, body) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1/reset",
        Some(r#"{"model_id":"c","response_footer":true}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["updated"], 1);
    let row_c: (Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT alias, system_prompt, response_footer FROM provider_models WHERE model_id = 'c'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row_c.2, None, "the footer is cleared");
    assert_eq!(row_c.0.as_deref(), Some("cc"), "the alias stays");
    let (status, body) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1/reset",
        Some(r#"{"alias":true,"response_footer":true}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["updated"], 2, "rows a (alias) and c (alias)");
    let leftovers: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM provider_models WHERE provider_id = 1 \
         AND (alias IS NOT NULL OR response_footer IS NOT NULL)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(leftovers, 0);
    let (status, body) = call_route(&app, "PUT", "/catalog/provider/1/reset", Some("{}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        error_text(&body).contains("response_footer"),
        "the refusal must name the field: {body}"
    );
}
#[tokio::test]
async fn clone_model_gets_its_own_name_prompt_and_route() {
    let pool = test_db("catalog-clone").await;
    sqlx::query("INSERT INTO providers (id, name, type, api_key, priority_weight) VALUES (1, 'p', 'mock', 'k', 1)")
        .execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, display_name, system_prompt, is_valid) \
         VALUES (1, 'gpt-4o', 'GPT-4o', 'ORIGINAL RULE', 1), (1, 'taken', NULL, NULL, 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE provider_models SET alias = 'taken' WHERE model_id = 'taken'")
        .execute(&pool)
        .await
        .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(
        shared.clone(),
        app_state(&shared, engine.clone()),
    );
    let (status, body) = call_route(
        &app,
        "POST",
        "/catalog/provider/1/clone",
        Some(r#"{"source_model_id":"gpt-4o","name":"gpt-4o-support","system_prompt":"SUPPORT RULE"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "clone must be created: {body}");
    assert_eq!(body["model_id"], "gpt-4o-support");
    assert_eq!(body["clone_of"], "gpt-4o");
    let row: (Option<String>, Option<String>, String) = sqlx::query_as(
        "SELECT clone_of, system_prompt, source FROM provider_models WHERE model_id = 'gpt-4o-support'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.0.as_deref(), Some("gpt-4o"));
    assert_eq!(row.1.as_deref(), Some("SUPPORT RULE"));
    assert_eq!(row.2, "clone");
    assert_eq!(
        engine
            .map_model("1".to_string(), "gpt-4o-support")
            .await
            .as_deref(),
        Some("gpt-4o"),
        "the clone name must route to the source upstream id"
    );
    assert_eq!(
        engine
            .system_prompt_for("1".to_string(), "gpt-4o-support")
            .await
            .as_deref(),
        Some("SUPPORT RULE"),
        "the clone must carry its own prompt"
    );
    assert_eq!(
        engine
            .system_prompt_for("1".to_string(), "gpt-4o")
            .await
            .as_deref(),
        Some("ORIGINAL RULE"),
        "the source prompt must stay untouched"
    );
    let catalog = engine.catalog_snapshot().await;
    assert!(
        catalog
            .iter()
            .any(|e| e.model_id == "gpt-4o-support" && e.clone_of.as_deref() == Some("gpt-4o")),
        "the catalog must list the clone: {catalog:?}"
    );
    let (status, body) = call_route(&app, "GET", "/providers/1/models/list", None).await;
    assert_eq!(status, StatusCode::OK);
    let rows = body["data"].as_array().unwrap();
    let cloned = rows
        .iter()
        .find(|r| r["model_id"] == "gpt-4o-support")
        .unwrap();
    assert_eq!(cloned["clone_of"], "gpt-4o");
    assert_eq!(cloned["system_prompt"], "SUPPORT RULE");
    let (status, body) = call_route(
        &app,
        "POST",
        "/catalog/provider/1/clone",
        Some(r#"{"source_model_id":"gpt-4o","name":"taken"}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a used name must be refused: {body}"
    );
    assert_error(&body);
    let (status, body) = call_route(
        &app,
        "POST",
        "/catalog/provider/1/clone",
        Some(r#"{"source_model_id":"gpt-4o","name":"gpt-4o-support","system_prompt":"SECOND"}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a duplicate clone must be refused: {body}"
    );
    let (status, body) = call_route(
        &app,
        "POST",
        "/catalog/provider/1/clone",
        Some(r#"{"source_model_id":"gpt-4o-support","name":"copy-of-clone"}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "cloning a clone must be refused: {body}"
    );
    let (status, body) = call_route(
        &app,
        "POST",
        "/catalog/provider/1/clone",
        Some(r#"{"source_model_id":"missing","name":"x"}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "an unknown source must be refused: {body}"
    );
    let (status, body) = call_route(&app, "DELETE", "/catalog/provider/1/model/gpt-4o", None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "deleting the source must succeed: {body}"
    );
    let left: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM provider_models WHERE provider_id = 1 AND model_id IN ('gpt-4o', 'gpt-4o-support')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0, "deleting a source must cascade to its clones");
}
#[tokio::test]
async fn config_backup_carries_response_footer() {
    let source = test_db("cfg-footer-src").await;
    seed_source(&source).await;
    sqlx::query("UPDATE provider_models SET response_footer = 'row footer' WHERE model_id = 'claude-sonnet-4'")
        .execute(&source)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, clone_of, system_prompt, enabled) \
         VALUES (1, 'sonnet-clone', 'claude-sonnet-4', 'clone rule', 1)",
    )
    .execute(&source)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO gateway_settings (key, value) VALUES ('response_footer', 'global footer')",
    )
    .execute(&source)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(source);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (status, body) = response_parts(config_export(
        axum::extract::State(app_state(&shared, engine)),
        Json(ExportInput {
            password: "correct horse battery".into(),
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let bundle = body["bundle"].as_str().unwrap().to_string();
    let (payload, _) =
        crate::infra::config_bundle::open_bundle("correct horse battery", &bundle).unwrap();
    assert_eq!(payload["response_footer"], "global footer");
    assert_eq!(
        payload["providers"][0]["models"][0]["response_footer"],
        "row footer"
    );
    let target = test_db("cfg-footer-dst").await;
    let target_shared: SharedState = Arc::new(target.clone());
    let target_engine = Arc::new(RoutingEngine::new(target_shared.clone()));
    target_engine.refresh_cache().await.unwrap();
    let (status, body) = response_parts(config_import(
        axum::extract::State(app_state(&target_shared, target_engine.clone())),
        Json(ImportInput {
            password: "correct horse battery".into(),
            bundle,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let restored: Option<String> =
        sqlx::query_scalar("SELECT value FROM gateway_settings WHERE key = 'response_footer'")
            .fetch_one(&target)
            .await
            .unwrap();
    assert_eq!(restored.as_deref(), Some("global footer"));
    let row: Option<String> = sqlx::query_scalar(
        "SELECT response_footer FROM provider_models WHERE model_id = 'claude-sonnet-4'",
    )
    .fetch_one(&target)
    .await
    .unwrap();
    assert_eq!(row.as_deref(), Some("row footer"));
    let clone: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT clone_of, system_prompt FROM provider_models WHERE model_id = 'sonnet-clone'",
    )
    .fetch_one(&target)
    .await
    .unwrap();
    assert_eq!(
        clone.0.as_deref(),
        Some("claude-sonnet-4"),
        "a clone's source must survive export/import"
    );
    assert_eq!(clone.1.as_deref(), Some("clone rule"));
    let blank = serde_json::json!({
        "version": 1,
        "providers": [], "proxies": [], "api_keys": [],
        "response_footer": "",
    });
    let blank_bundle =
        crate::infra::config_bundle::seal_bundle("correct horse battery", &blank, Vec::new())
            .unwrap();
    let (status, body) = response_parts(config_import(
        axum::extract::State(app_state(&target_shared, target_engine)),
        Json(ImportInput {
            password: "correct horse battery".into(),
            bundle: blank_bundle,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gone: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM gateway_settings WHERE key = 'response_footer'")
            .fetch_one(&target)
            .await
            .unwrap();
    assert_eq!(gone, 0, "a blank global footer must delete the row");
}
