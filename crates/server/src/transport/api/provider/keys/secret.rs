use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use engine::SharedState;
use engine::errors::ApiError;
use serde_json::json;
pub async fn reveal_api_key(
    State(pool): State<SharedState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl IntoResponse {
    let sealed: Option<Option<String>> = match sqlx::query_as::<_, (Option<String>,)>(
        "SELECT key_sealed FROM api_keys WHERE id = ?",
    )
    .bind(&id)
    .fetch_optional(&*pool)
    .await
    {
        Ok(r) => r.map(|(s,)| s),
        Err(e) => return crate::transport::api::internal_error("keys", e),
    };
    let sealed = match sealed {
        None => {
            return ApiError::not_found("key_not_found", format!("no secret key with id {id}"))
                .into_response();
        }
        Some(None) => {
            return ApiError::new(
                StatusCode::CONFLICT,
                "key_secret_unrecoverable",
                "this key was created before reveal support; its secret cannot be recovered",
            )
            .into_response();
        }
        Some(Some(s)) => s,
    };
    match crypto::secrets::open_in("api_keys.key_sealed", &sealed) {
        Ok(key) => engine::errors::data(StatusCode::OK, json!({ "api_key": key })),
        Err(e) => {
            // The cause names the AES failure; the operator only needs the
            // conclusion, so it goes to the log instead of the toast.
            tracing::error!("keys: secret unreadable (id={id}): {e}");
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "key_secret_unreadable",
                "the stored secret cannot be decrypted; the master key may have changed",
            )
            .into_response()
        }
    }
}

pub async fn regenerate_api_key(
    State(pool): State<SharedState>,
    engine::PeerIp(peer): engine::PeerIp,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl IntoResponse {
    if let Some(ip) = peer
        && !engine::auth::key_creation_allowed(ip)
    {
        return ApiError::too_many_requests(
            "key_creation_throttled",
            "Too many key rotations from this address; wait a minute",
        )
        .into_response();
    }
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM api_keys WHERE id = ?")
        .bind(&id)
        .fetch_optional(&*pool)
        .await
        .unwrap_or(None);
    let Some(name) = name else {
        return ApiError::not_found("key_not_found", format!("no secret key with id {id}"))
            .into_response();
    };
    match engine::auth::rotate_api_key(&pool, id.clone()).await {
        Ok(Some(key)) => {
            engine::domain::events::publish_board("keys");
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_KEY,
                    "api_key_secret_rotated",
                    store::logs::OUT_ALLOW,
                    format!("Minted a new secret for key '{name}'"),
                )
                .detail("key_id", json!(id))
                .detail("name", json!(name)),
            );
            engine::errors::data(
                StatusCode::OK,
                json!({
                    "api_key": key,
                    "note": "The previous secret no longer authenticates"
                }),
            )
        }
        Ok(None) => ApiError::not_found("key_not_found", format!("no secret key with id {id}"))
            .into_response(),
        Err(e) => crate::transport::api::internal_error("regenerate api key", e),
    }
}
