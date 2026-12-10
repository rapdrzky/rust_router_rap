use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::json;

/// Runtime-tunable limits with their effective value and provenance
/// (`env`, `setting`, or `default`).
pub async fn list_limits(State(state): State<AppState>) -> Response {
    let limits = store::gateway_settings::effective_all(&state.pool).await;
    Json(json!({ "data": limits })).into_response()
}

#[derive(Debug, Deserialize)]
pub struct LimitUpdate {
    pub key: String,
    /// `null` (or omitted) clears the stored override.
    pub value: Option<i64>,
}

pub async fn update_limit(
    State(state): State<AppState>,
    Json(body): Json<LimitUpdate>,
) -> Response {
    let result = match body.value {
        Some(value) => store::gateway_settings::set(&state.pool, &body.key, value).await,
        None => store::gateway_settings::clear(&state.pool, &body.key).await,
    };
    match result {
        Ok(effective) => Json(json!({ "data": effective })).into_response(),
        Err(message) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": {
                    "message": message,
                    "type": "invalid_request_error",
                    "code": "invalid_setting",
                }
            })),
        )
            .into_response(),
    }
}
