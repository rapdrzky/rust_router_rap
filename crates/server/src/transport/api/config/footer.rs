use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::json;
const FOOTER_KEY: &str = "response_footer";
pub async fn get_footer(State(state): State<AppState>) -> impl IntoResponse {
    Json(json!({ FOOTER_KEY: state.engine.global_footer().await }))
}
#[derive(Debug, Deserialize)]
pub struct FooterInput {
    #[serde(default)]
    pub response_footer: Option<String>,
}
pub async fn set_footer(State(state): State<AppState>, Json(input): Json<FooterInput>) -> Response {
    let text = input
        .response_footer
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let stored = match text {
        Some(text) => {
            sqlx::query(
                "INSERT INTO gateway_settings (key, value) VALUES (?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )
            .bind(FOOTER_KEY)
            .bind(text)
            .execute(&*state.pool)
            .await
        }
        None => {
            sqlx::query("DELETE FROM gateway_settings WHERE key = ?")
                .bind(FOOTER_KEY)
                .execute(&*state.pool)
                .await
        }
    };
    if let Err(e) = stored {
        tracing::error!("Failed to store the response footer: {e}");
        return crate::transport::api::internal_error("footer update", e);
    }
    if let Err(e) = state.engine.refresh_cache().await {
        tracing::warn!("routing cache refresh failed after footer update: {e}");
    }
    (StatusCode::OK, Json(json!({ FOOTER_KEY: text }))).into_response()
}
pub async fn get_api_key_footer(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    Json(json!({ FOOTER_KEY: state.engine.api_key_footer_for(id).await }))
}
#[derive(Debug, Deserialize)]
pub struct ApiKeyFooterInput {
    #[serde(default)]
    pub response_footer: Option<String>,
}
pub async fn set_api_key_footer(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<ApiKeyFooterInput>,
) -> Response {
    let exists = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM api_keys WHERE id = ?")
        .bind(&id)
        .fetch_one(&*state.pool)
        .await
        .unwrap_or(0);
    if exists == 0 {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("key_not_found", "api key not found"),
        )
            .into_response();
    }
    let text = input
        .response_footer
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let res = match text {
        Some(text) => {
            sqlx::query("UPDATE api_keys SET response_footer = ? WHERE id = ?")
                .bind(text)
                .bind(&id)
                .execute(&*state.pool)
                .await
        }
        None => {
            sqlx::query("UPDATE api_keys SET response_footer = NULL WHERE id = ?")
                .bind(&id)
                .execute(&*state.pool)
                .await
        }
    };
    if let Err(e) = res {
        tracing::error!("Failed to store per-key response footer: {e}");
        return crate::transport::api::internal_error("footer update", e);
    }
    if let Err(e) = state.engine.refresh_cache().await {
        tracing::warn!("routing cache refresh failed after per-key footer update: {e}");
    }
    (StatusCode::OK, Json(json!({ FOOTER_KEY: text }))).into_response()
}
