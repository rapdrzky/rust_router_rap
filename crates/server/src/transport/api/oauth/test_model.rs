use super::registry::provider_registry;
pub(super) use super::util::oauth_test_probe;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use providers::proxy::AppState;
use serde_json::json;
pub async fn test_oauth_model(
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
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT id FROM oauth_connections WHERE provider = ? AND is_active = 1 ORDER BY id LIMIT 1",
    )
    .bind(&provider_id)
    .fetch_optional(&*state.pool)
    .await
    .ok()
    .flatten();
    let Some((cid,)) = row else {
        return (
            StatusCode::CONFLICT,
            engine::errors::body("oauth_no_connected_account", "No connected account"),
        )
            .into_response();
    };
    match oauth_test_probe(
        &state.engine,
        &state.pool,
        engine::domain::ids::oauth_provider_id(&cid),
        model_id,
    )
    .await
    {
        Ok(ms) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "latency_ms": ms, "message": "OK" })),
        )
            .into_response(),
        Err(e) => {
            tracing::warn!("oauth probe failed: {e}");
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "ok": false,
                    "error": {
                        "code": "oauth_test_failed",
                        "message": "oauth test failed",
                    },
                })),
            )
                .into_response()
        }
    }
}
