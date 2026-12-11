use super::registry::provider_registry;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
#[expect(clippy::type_complexity)]
pub async fn list_oauth_providers(State(state): State<AppState>) -> impl IntoResponse {
    let rows: Vec<(i64, String, Option<String>, bool, String, Option<String>)> = sqlx::query_as(
        "SELECT id, provider, email, is_active, created_at, refreshed_at \
             FROM oauth_connections ORDER BY id",
    )
    .fetch_all(&*state.pool)
    .await
    .unwrap_or_default();
    let mut by_provider: HashMap<String, Vec<Value>> = HashMap::new();
    for (cid, provider, email, active, created_at, refreshed_at) in rows {
        let entry = json!({
            "id": cid,
            "email": email,
            "active": active,
            "created_at": created_at,
            "refreshed_at": refreshed_at,
        });
        by_provider.entry(provider).or_default().push(entry);
    }
    let mut providers: Vec<Value> = Vec::new();
    for id in ["antigravity", "codex"] {
        let p = provider_registry(id).expect("registry entry");
        let conns = by_provider.remove(id).unwrap_or_default();
        let connected = !conns.is_empty();
        providers.push(json!({
            "id": p.id,
            "name": p.name,
            "flow": "authorization_code_pkce",
            "connected": connected,
            "account_count": conns.len(),
            "connection": conns.last().cloned(),
            "connections": conns,
        }));
    }
    Json(json!({ "providers": providers }))
}
pub async fn list_oauth_models(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
) -> Response {
    if provider_registry(&provider_id).is_none() {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    }
    let rows = sqlx::query_as::<_, (String, Option<String>, bool)>(
        "SELECT DISTINCT m.model_id, m.display_name, m.enabled \
         FROM oauth_models m \
         JOIN oauth_connections o ON o.id = m.connection_id \
         WHERE o.provider = ? AND o.is_active = 1 \
         ORDER BY m.model_id",
    )
    .bind(&provider_id)
    .fetch_all(&*state.pool)
    .await
    .unwrap_or_default();
    let data: Vec<Value> = rows
        .iter()
        .map(|(mid, name, enabled)| {
            json!({ "model_id": mid, "display_name": name, "enabled": enabled })
        })
        .collect();
    (StatusCode::OK, Json(json!({ "data": data }))).into_response()
}
#[derive(Deserialize)]
pub struct OAuthModelEnabledInput {
    pub enabled: bool,
}
pub async fn set_oauth_model_enabled(
    State(state): State<AppState>,
    Path((provider_id, model_id)): Path<(String, String)>,
    Json(input): Json<OAuthModelEnabledInput>,
) -> Response {
    if provider_registry(&provider_id).is_none() {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    }
    let upd = sqlx::query(
        "UPDATE oauth_models SET enabled = ? \
         WHERE connection_id IN (SELECT id FROM oauth_connections WHERE provider = ?) AND model_id = ?",
    )
    .bind(input.enabled)
    .bind(&provider_id)
    .bind(&model_id)
    .execute(&*state.pool)
    .await;
    if let Err(e) = upd {
        return crate::transport::api::internal_error("oauth model enable", e);
    }
    crate::transport::api::refresh_routing(&state, "oauth model enable").await;
    engine::domain::events::publish_board("models");
    (StatusCode::OK, Json(json!({ "enabled": input.enabled }))).into_response()
}
pub async fn delete_oauth_model(
    State(state): State<AppState>,
    Path((provider_id, model_id)): Path<(String, String)>,
) -> Response {
    if provider_registry(&provider_id).is_none() {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    }
    let del = sqlx::query(
        "DELETE FROM oauth_models \
         WHERE connection_id IN (SELECT id FROM oauth_connections WHERE provider = ?) AND model_id = ?",
    )
    .bind(&provider_id)
    .bind(&model_id)
    .execute(&*state.pool)
    .await;
    if let Err(e) = del {
        return crate::transport::api::internal_error("oauth model delete", e);
    }
    crate::transport::api::refresh_routing(&state, "oauth model delete").await;
    engine::domain::events::publish_board("models");
    (StatusCode::OK, Json(json!({ "deleted": true }))).into_response()
}
#[derive(Deserialize)]
pub struct BulkOAuthModels {
    pub action: String,
}
pub async fn bulk_oauth_models(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    Json(body): Json<BulkOAuthModels>,
) -> Response {
    if provider_registry(&provider_id).is_none() {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    }
    let enabled = match body.action.as_str() {
        "enable_all" => 1i64,
        "disable_all" => 0i64,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body(
                    "oauth_bulk_action_invalid",
                    "action must be enable_all or disable_all",
                ),
            )
                .into_response();
        }
    };
    let upd = sqlx::query(
        "UPDATE oauth_models SET enabled = ? \
         WHERE connection_id IN (SELECT id FROM oauth_connections WHERE provider = ?)",
    )
    .bind(enabled)
    .bind(&provider_id)
    .execute(&*state.pool)
    .await;
    if let Err(e) = upd {
        return crate::transport::api::internal_error("oauth models bulk", e);
    }
    crate::transport::api::refresh_routing(&state, "oauth models bulk").await;
    engine::domain::events::publish_board("models");
    (StatusCode::OK, Json(json!({ "enabled": enabled == 1 }))).into_response()
}
#[derive(Deserialize)]
pub struct AddOAuthModelInput {
    pub model_id: String,
    pub display_name: Option<String>,
}
pub async fn add_oauth_model(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    Json(input): Json<AddOAuthModelInput>,
) -> Response {
    if provider_registry(&provider_id).is_none() {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    }
    let mid = input.model_id.trim().to_string();
    if mid.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("oauth_model_id_required", "model_id is required"),
        )
            .into_response();
    }
    let res = sqlx::query(
        "INSERT INTO oauth_models (id, connection_id, model_id, display_name, enabled) \
         SELECT ?, id, ?, ?, 1 FROM oauth_connections WHERE provider = ? \
         ON CONFLICT(connection_id, model_id) DO UPDATE SET \
             display_name = excluded.display_name, enabled = 1",
    )
    .bind(engine::domain::ids::new_id())
    .bind(&mid)
    .bind(&input.display_name)
    .bind(&provider_id)
    .execute(&*state.pool)
    .await;
    if let Err(e) = res {
        return crate::transport::api::internal_error("oauth model add", e);
    }
    crate::transport::api::refresh_routing(&state, "oauth model add").await;
    engine::domain::events::publish_board("models");
    (StatusCode::OK, Json(json!({ "model_id": mid }))).into_response()
}
