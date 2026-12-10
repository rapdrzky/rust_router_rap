use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::json;
pub async fn list_prompts(State(state): State<AppState>) -> impl IntoResponse {
    let rows = sqlx::query_as::<_, (String, String, String, i64)>(
        "SELECT id, name, content, enabled FROM prompt_library ORDER BY created_at, rowid",
    )
    .fetch_all(&*state.pool)
    .await;
    match rows {
        Ok(rows) => Json(json!({
            "data": rows.iter().map(|(id, name, content, enabled)| json!({
                "id": id,
                "name": name,
                "content": content,
                "enabled": *enabled == 1,
            })).collect::<Vec<_>>()
        }))
        .into_response(),
        Err(e) => crate::transport::api::internal_error("prompt library list", e),
    }
}
#[derive(Debug, Deserialize)]
pub struct PromptInput {
    pub name: Option<String>,
    pub content: Option<String>,
    pub enabled: Option<bool>,
}
pub async fn create_prompt(
    State(state): State<AppState>,
    Json(input): Json<PromptInput>,
) -> Response {
    let name = input.name.unwrap_or_default().trim().to_string();
    let content = input.content.unwrap_or_default().trim().to_string();
    if name.is_empty() || content.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "prompt_name_content_required",
                "name and content are required",
            ),
        )
            .into_response();
    }
    let enabled = if input.enabled.unwrap_or(true) { 1 } else { 0 };
    match sqlx::query_scalar::<_, String>(
        "INSERT INTO prompt_library (id, name, content, enabled) VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(engine::domain::ids::new_id())
    .bind(&name)
    .bind(&content)
    .bind(enabled)
    .fetch_one(&*state.pool)
    .await
    {
        Ok(id) => {
            if let Err(e) = state.engine.refresh_cache().await {
                tracing::warn!("routing cache refresh failed after prompt create: {e}");
            }
            (
                StatusCode::OK,
                Json(json!({
                    "id": id,
                    "name": name,
                    "content": content,
                    "enabled": enabled == 1,
                })),
            )
                .into_response()
        }
        Err(e) => crate::transport::api::internal_error("create prompt", e),
    }
}
pub async fn update_prompt(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<PromptInput>,
) -> Response {
    let row = sqlx::query_as::<_, (String, String, i64)>(
        "SELECT name, content, enabled FROM prompt_library WHERE id = ?",
    )
    .bind(&id)
    .fetch_optional(&*state.pool)
    .await
    .ok()
    .flatten();
    let Some((old_name, old_content, old_enabled)) = row else {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("prompt_not_found", "not found"),
        )
            .into_response();
    };
    let name = input
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(old_name);
    let content = input
        .content
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(old_content);
    let enabled = input
        .enabled
        .map(|b| if b { 1 } else { 0 })
        .unwrap_or(old_enabled);
    let res = sqlx::query(
        "UPDATE prompt_library SET name = ?, content = ?, enabled = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
    )
    .bind(&name)
    .bind(&content)
    .bind(enabled)
    .bind(&id)
    .execute(&*state.pool)
    .await;
    match res {
        Ok(_) => {
            if let Err(e) = state.engine.refresh_cache().await {
                tracing::warn!("routing cache refresh failed after prompt update: {e}");
            }
            (
                StatusCode::OK,
                Json(json!({
                    "id": id,
                    "name": name,
                    "content": content,
                    "enabled": enabled == 1,
                })),
            )
                .into_response()
        }
        Err(e) => crate::transport::api::internal_error("update prompt", e),
    }
}
pub async fn delete_prompt(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match sqlx::query("DELETE FROM prompt_library WHERE id = ?")
        .bind(&id)
        .execute(&*state.pool)
        .await
    {
        Ok(r) if r.rows_affected() > 0 => {
            if let Err(e) = state.engine.refresh_cache().await {
                tracing::warn!("routing cache refresh failed after prompt delete: {e}");
            }
            (StatusCode::OK, Json(json!({ "deleted": true }))).into_response()
        }
        Ok(_) => (
            StatusCode::NOT_FOUND,
            engine::errors::body("prompt_not_found", "not found"),
        )
            .into_response(),
        Err(e) => crate::transport::api::internal_error("delete prompt", e),
    }
}
