use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use engine::SharedState;
use engine::auth::expiry_passed;
use engine::errors::ApiError;
use serde::Deserialize;
use serde_json::json;

use super::read::load_key_full;

#[derive(Debug, Deserialize)]
pub struct BansosPublicInput {
    pub bansos_public: bool,
}

/// Puts one bansos key on the public `/bansos` page, or takes it off. The
/// page hands the secret to everyone who asks, so only a key that can still
/// serve requests qualifies.
pub async fn set_bansos_public(
    State(pool): State<SharedState>,
    Path(id): Path<String>,
    axum::Json(input): axum::Json<BansosPublicInput>,
) -> impl IntoResponse {
    let Some(full) = load_key_full(&pool, id.clone()).await else {
        return ApiError::not_found("key_not_found", format!("no secret key with id {id}"))
            .into_response();
    };
    let published = engine::auth::published_bansos_key_id(&pool).await;
    if !input.bansos_public && published.as_deref() != Some(id.as_str()) {
        // Withdrawing a key that is not on the page must leave the slot alone.
        return engine::errors::data(
            StatusCode::OK,
            json!({ "id": id, "updated": false, "key": full }),
        )
        .into_response();
    }
    if input.bansos_public {
        if full.secret_class != "bansos" {
            return ApiError::bad_request(
                "key_not_bansos",
                "only a bansos key can be shown on the bansos page",
            )
            .into_response();
        }
        if !full.key.is_active || full.key.expires_at.as_deref().is_some_and(expiry_passed) {
            return ApiError::bad_request(
                "key_not_active",
                "enable an unexpired key before showing it on the bansos page",
            )
            .into_response();
        }
        if !super::read::secret_recoverable(&pool, &id).await {
            return ApiError::new(
                StatusCode::CONFLICT,
                "key_secret_unrecoverable",
                "this key was created before reveal support; its secret cannot be shown",
            )
            .into_response();
        }
    }
    let target = input.bansos_public.then_some(id.as_str());
    if let Err(e) = engine::auth::set_published_bansos_key(&pool, target).await {
        return crate::transport::api::internal_error("bansos public key", e);
    }
    engine::domain::events::publish_board("keys");
    store::logs::audit(
        store::logs::SecurityEvent::new(
            store::logs::SEV_NOTICE,
            store::logs::CAT_KEY,
            if input.bansos_public {
                "api_key_bansos_published"
            } else {
                "api_key_bansos_unpublished"
            },
            store::logs::OUT_ALLOW,
            format!(
                "{} bansos key '{}' {} the public bansos page",
                if input.bansos_public { "Put" } else { "Took" },
                full.key.name,
                if input.bansos_public { "on" } else { "off" }
            ),
        )
        .key(full.key.name.clone())
        .detail("key_id", json!(id)),
    );
    match load_key_full(&pool, id).await {
        Some(full) => engine::errors::data(
            StatusCode::OK,
            json!({ "id": full.key.id, "updated": true, "key": full }),
        ),
        None => ApiError::internal("key disappeared after update").into_response(),
    }
}
