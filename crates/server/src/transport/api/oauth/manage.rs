use super::registry::client_secret_for;
use super::registry::provider_registry;
use super::util::{expires_utc, now_utc, oauth_test_probe};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use engine::SharedState;
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::sync::Arc;
pub async fn disconnect_oauth(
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
    let del = sqlx::query("DELETE FROM oauth_connections WHERE provider = ?")
        .bind(&provider_id)
        .execute(&*state.pool)
        .await;
    if let Err(e) = del {
        return crate::transport::api::internal_error("oauth disconnect", e);
    }
    crate::transport::api::refresh_routing(&state, "oauth disconnect").await;
    (StatusCode::OK, Json(json!({ "connected": false }))).into_response()
}
pub async fn disconnect_oauth_connection(
    State(state): State<AppState>,
    Path((provider_id, connection_id)): Path<(String, String)>,
) -> Response {
    if provider_registry(&provider_id).is_none() {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    }
    let del = sqlx::query("DELETE FROM oauth_connections WHERE id = ? AND provider = ?")
        .bind(connection_id)
        .bind(&provider_id)
        .execute(&*state.pool)
        .await;
    match del {
        Ok(r) if r.rows_affected() > 0 => {
            crate::transport::api::refresh_routing(&state, "oauth disconnect connection").await;
            engine::domain::events::publish_board("providers");
            (StatusCode::OK, Json(json!({ "deleted": true }))).into_response()
        }
        Ok(_) => (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_connection_not_found", "connection not found"),
        )
            .into_response(),
        Err(e) => crate::transport::api::internal_error("oauth disconnect connection", e),
    }
}
pub async fn test_oauth_provider(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
) -> Response {
    let Some(p) = provider_registry(&provider_id) else {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    };
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT id, access_token FROM oauth_connections WHERE provider = ? AND is_active = 1 ORDER BY id LIMIT 1",
    )
    .bind(&provider_id)
    .fetch_optional(&*state.pool)
    .await
    .ok()
    .flatten();
    let Some((cid, _sealed)) = row else {
        return (
            StatusCode::CONFLICT,
            engine::errors::body("oauth_no_connected_account", "No connected account"),
        )
            .into_response();
    };
    let model = p
        .models
        .first()
        .map(|(m, _)| m.to_string())
        .unwrap_or_else(|| "text".to_string());
    match oauth_test_probe(
        &state.engine,
        &state.pool,
        engine::domain::ids::oauth_provider_id(&cid),
        model,
    )
    .await
    {
        Ok(ms) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "latency_ms": ms, "message": "Connected" })),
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
#[derive(Deserialize)]
pub struct OAuthActiveInput {
    pub enabled: bool,
}
pub async fn set_oauth_active(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    Json(input): Json<OAuthActiveInput>,
) -> Response {
    let Some(_p) = provider_registry(&provider_id) else {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    };
    let upd = sqlx::query("UPDATE oauth_connections SET is_active = ? WHERE provider = ?")
        .bind(input.enabled)
        .bind(&provider_id)
        .execute(&*state.pool)
        .await;
    if let Err(e) = upd {
        return crate::transport::api::internal_error("oauth set active", e);
    }
    crate::transport::api::refresh_routing(&state, "oauth set active").await;
    engine::domain::events::publish_board("providers");
    (StatusCode::OK, Json(json!({ "active": input.enabled }))).into_response()
}
pub async fn refresh_oauth(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
) -> Response {
    let Some(p) = provider_registry(&provider_id) else {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    };
    let stored: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, refresh_token FROM oauth_connections WHERE provider = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(p.id)
    .fetch_optional(&*state.pool)
    .await
    .unwrap_or(None);
    let Some((connection_id, stored_refresh)) = stored else {
        return (
            StatusCode::CONFLICT,
            engine::errors::body("oauth_not_connected", "not connected"),
        )
            .into_response();
    };
    let refresh_token =
        match crypto::secrets::open_in("oauth_connections.refresh_token", &stored_refresh) {
            Ok(v) if v.is_empty() => {
                return (
                    StatusCode::CONFLICT,
                    engine::errors::body("oauth_no_refresh_token", "no refresh token stored"),
                )
                    .into_response();
            }
            Ok(v) => v,
            Err(e) => return crate::transport::api::internal_error("oauth open refresh_token", e),
        };
    let mut form: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    form.insert("grant_type".into(), "refresh_token".into());
    form.insert("client_id".into(), p.client_id.to_string());
    form.insert("refresh_token".into(), refresh_token);
    if let Some(secret) = client_secret_for(&state.pool, &p).await {
        form.insert("client_secret".into(), secret);
    }
    let client = engine::http::http_client();
    let resp = match client.post(p.token_url).form(&form).send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("oauth refresh transport error ({}): {e}", p.id);
            return (
                StatusCode::BAD_GATEWAY,
                engine::errors::body("oauth_refresh_transport_error", "refresh transport error"),
            )
                .into_response();
        }
    };
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let tokens: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => {
            return (
                StatusCode::BAD_GATEWAY,
                engine::errors::body("oauth_refresh_invalid_response", "invalid refresh response"),
            )
                .into_response();
        }
    };
    if !status.is_success() {
        return (
            StatusCode::BAD_GATEWAY,
            engine::errors::body("oauth_refresh_rejected", "refresh rejected"),
        )
            .into_response();
    }
    let Some(access_token) = tokens.get("access_token").and_then(|v| v.as_str()) else {
        return (
            StatusCode::BAD_GATEWAY,
            engine::errors::body("oauth_no_access_token", "no access token returned"),
        )
            .into_response();
    };
    let expires_in = tokens
        .get("expires_in")
        .and_then(|v| v.as_i64())
        .unwrap_or(3600);
    let sealed_access =
        match crypto::secrets::seal_in("oauth_connections.access_token", access_token) {
            Ok(s) => s,
            Err(e) => {
                return crate::transport::api::internal_error(
                    "oauth seal refreshed access_token",
                    e,
                );
            }
        };
    let refreshed_token = tokens.get("refresh_token").and_then(|v| v.as_str());
    let sealed_refresh = match refreshed_token {
        Some(t) => match crypto::secrets::seal_in("oauth_connections.refresh_token", t) {
            Ok(s) => Some(s),
            Err(e) => {
                return crate::transport::api::internal_error(
                    "oauth seal refreshed refresh_token",
                    e,
                );
            }
        },
        None => None,
    };
    let upd = sqlx::query(
        "UPDATE oauth_connections SET access_token = ?, expires_at = ?, refreshed_at = ?, refresh_token = COALESCE(?, refresh_token) WHERE id = ?",
    )
    .bind(&sealed_access)
    .bind(expires_utc(expires_in))
    .bind(now_utc())
    .bind(sealed_refresh)
    .bind(connection_id)
    .execute(&*state.pool)
    .await;
    if let Err(e) = upd {
        return crate::transport::api::internal_error("oauth refresh update", e);
    }
    crate::transport::api::refresh_routing(&state, "oauth refresh").await;
    Json(json!({ "refreshed": true, "provider": p.id })).into_response()
}
#[derive(Deserialize)]
pub struct OAuthSecretInput {
    pub secret: String,
}
pub async fn get_oauth_secret(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
) -> Response {
    if provider_registry(&provider_id).is_none() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    }
    let key = format!("oauth_client_secret.{provider_id}");
    let configured =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM gateway_settings WHERE key = ?")
            .bind(&key)
            .fetch_one(&*state.pool)
            .await
            .unwrap_or(0)
            > 0;
    Json(json!({ "configured": configured })).into_response()
}
pub async fn set_oauth_secret(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    Json(input): Json<OAuthSecretInput>,
) -> Response {
    if provider_registry(&provider_id).is_none() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    }
    let key = format!("oauth_client_secret.{provider_id}");
    let secret = input.secret.trim();
    if secret.is_empty() {
        match sqlx::query("DELETE FROM gateway_settings WHERE key = ?")
            .bind(&key)
            .execute(&*state.pool)
            .await
        {
            Ok(_) => Json(json!({ "configured": false })).into_response(),
            Err(e) => crate::transport::api::internal_error("oauth clear secret", e),
        }
    } else {
        let sealed = match crypto::secrets::seal_in(&key, secret) {
            Ok(s) => s,
            Err(e) => return crate::transport::api::internal_error("oauth seal secret", e),
        };
        match sqlx::query(
            "INSERT INTO gateway_settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(&key)
        .bind(&sealed)
        .execute(&*state.pool)
        .await
        {
            Ok(_) => Json(json!({ "configured": true })).into_response(),
            Err(e) => crate::transport::api::internal_error("oauth store secret", e),
        }
    }
}
const STALE_PENDING_SECS: u64 = 10 * 60;
pub async fn purge_stale_pending(pool: &SharedState) {
    let _ = sqlx::query(
        "DELETE FROM oauth_pending WHERE status = 'pending' \
         AND created_at < datetime('now', ?)",
    )
    .bind(format!("-{STALE_PENDING_SECS} seconds"))
    .execute(&**pool)
    .await;
}
pub fn spawn_oauth_sweep(pool: SqlitePool) {
    let shared: SharedState = Arc::new(pool);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
        loop {
            interval.tick().await;
            purge_stale_pending(&shared).await;
        }
    });
}
