use axum::extract::{Json, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use engine::SharedState;
use engine::errors::ApiError;
use serde::Deserialize;
use serde_json::json;

use super::read::load_key_full;
async fn revoke_key_sessions(pool: &SharedState, id: &str) {
    let _ = sqlx::query("DELETE FROM dashboard_sessions WHERE key_id = ?")
        .bind(id)
        .execute(&**pool)
        .await;
}

#[derive(Debug, Deserialize)]
pub struct ApiKeyUpdateInput {
    pub name: Option<String>,
    pub is_active: Option<bool>,
    #[serde(default, deserialize_with = "clearable_i64")]
    pub daily_quota: Option<Clearable<i64>>,
    #[serde(default, deserialize_with = "clearable_string")]
    pub expires_at: Option<Clearable<String>>,
    #[serde(default, deserialize_with = "clearable_i64")]
    pub token_limit: Option<Clearable<i64>>,
    #[serde(default, deserialize_with = "clearable_i64")]
    pub rpm: Option<Clearable<i64>>,
    #[serde(default, deserialize_with = "clearable_i64")]
    pub concurrency: Option<Clearable<i64>>,
    pub providers: Option<Vec<String>>,
    pub models: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub enum Clearable<T> {
    Null,
    Value(T),
}
impl<T> Clearable<T> {
    pub fn resolve(field: Option<Clearable<T>>) -> Option<Option<T>> {
        field.map(|c| match c {
            Clearable::Null => None,
            Clearable::Value(v) => Some(v),
        })
    }
}

pub fn clearable_i64<'de, D>(d: D) -> Result<Option<Clearable<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v: serde_json::Value = serde::Deserialize::deserialize(d)?;
    if v.is_null() {
        Ok(Some(Clearable::Null))
    } else {
        v.as_i64()
            .map(|n| Some(Clearable::Value(n)))
            .ok_or_else(|| serde::de::Error::custom("expected integer or null"))
    }
}

pub fn clearable_string<'de, D>(d: D) -> Result<Option<Clearable<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v: serde_json::Value = serde::Deserialize::deserialize(d)?;
    if v.is_null() {
        Ok(Some(Clearable::Null))
    } else if let Some(s) = v.as_str() {
        Ok(Some(Clearable::Value(s.to_string())))
    } else {
        Err(serde::de::Error::custom("expected string or null"))
    }
}

pub async fn update_api_key(
    State(pool): State<SharedState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(input): Json<ApiKeyUpdateInput>,
) -> impl IntoResponse {
    if let Some(name) = &input.name
        && name.trim().is_empty()
    {
        return ApiError::bad_request("key_name_empty", "name cannot be empty").into_response();
    }
    let nothing = input.name.is_none()
        && input.is_active.is_none()
        && input.daily_quota.is_none()
        && input.expires_at.is_none()
        && input.token_limit.is_none()
        && input.rpm.is_none()
        && input.concurrency.is_none()
        && input.providers.is_none()
        && input.models.is_none();
    if nothing {
        return ApiError::bad_request("key_nothing_to_update", "nothing to update").into_response();
    }
    let mut changed: Vec<&str> = Vec::new();
    if input.name.is_some() {
        changed.push("name");
    }
    if input.is_active.is_some() {
        changed.push("is_active");
    }
    if input.daily_quota.is_some() {
        changed.push("daily_quota");
    }
    if input.expires_at.is_some() {
        changed.push("expires_at");
    }
    if input.token_limit.is_some() {
        changed.push("token_limit");
    }
    if input.rpm.is_some() {
        changed.push("rpm");
    }
    if input.concurrency.is_some() {
        changed.push("concurrency");
    }
    if input.providers.is_some() {
        changed.push("providers");
    }
    if input.models.is_some() {
        changed.push("models");
    }
    let exists = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM api_keys WHERE id = ?")
        .bind(&id)
        .fetch_one(&*pool)
        .await
        .unwrap_or(0);
    if exists == 0 {
        return ApiError::not_found("key_not_found", format!("no secret key with id {id}"))
            .into_response();
    }
    if input.providers.is_none()
        && input.models.is_none()
        && input.name.is_none()
        && let Some(active) = input.is_active
    {
        if let Err(e) = sqlx::query("UPDATE api_keys SET is_active = ? WHERE id = ?")
            .bind(active)
            .bind(&id)
            .execute(&*pool)
            .await
        {
            return crate::transport::api::internal_error("keys", e);
        }
        if !active {
            revoke_key_sessions(&pool, &id).await;
        }
        engine::auth::invalidate().await;
        engine::domain::events::publish_board("keys");
        store::logs::audit(
            store::logs::SecurityEvent::new(
                store::logs::SEV_NOTICE,
                store::logs::CAT_KEY,
                if active {
                    "api_key_enabled"
                } else {
                    "api_key_disabled"
                },
                store::logs::OUT_ALLOW,
                format!(
                    "{} secret key #{}",
                    if active { "Enabled" } else { "Disabled" },
                    id
                ),
            )
            .key(format!("key #{}", id))
            .detail("is_active", json!(active)),
        );
        return match load_key_full(&pool, id.clone()).await {
            Some(full) => engine::errors::data(
                StatusCode::OK,
                json!({ "id": id, "updated": true, "key": full }),
            ),
            None => ApiError::internal("key disappeared after update").into_response(),
        };
    }
    if let Some(Clearable::Value(exp)) = &input.expires_at
        && let Err(e) = engine::auth::validate_expires_at(exp)
    {
        return ApiError::bad_request("key_expiry_invalid", e).into_response();
    }
    let mutator: Result<(), sqlx::Error> = async {
        if let Some(name) = &input.name {
            sqlx::query("UPDATE api_keys SET name = ? WHERE id = ?")
                .bind(name.trim())
                .bind(&id)
                .execute(&*pool)
                .await?;
        }
        if let Some(active) = input.is_active {
            sqlx::query("UPDATE api_keys SET is_active = ? WHERE id = ?")
                .bind(active)
                .bind(&id)
                .execute(&*pool)
                .await?;
            if !active {
                revoke_key_sessions(&pool, &id).await;
            }
        }
        if let Some(quota) = Clearable::resolve(input.daily_quota) {
            sqlx::query("UPDATE api_keys SET daily_quota = ? WHERE id = ?")
                .bind(quota)
                .bind(&id)
                .execute(&*pool)
                .await?;
        }
        if let Some(exp) = Clearable::resolve(input.expires_at) {
            sqlx::query("UPDATE api_keys SET expires_at = ? WHERE id = ?")
                .bind(exp)
                .bind(&id)
                .execute(&*pool)
                .await?;
        }
        if let Some(tl) = Clearable::resolve(input.token_limit) {
            sqlx::query("UPDATE api_keys SET token_limit = ? WHERE id = ?")
                .bind(tl)
                .bind(&id)
                .execute(&*pool)
                .await?;
        }
        if let Some(rpm) = Clearable::resolve(input.rpm) {
            sqlx::query("UPDATE api_keys SET rpm = ? WHERE id = ?")
                .bind(rpm)
                .bind(&id)
                .execute(&*pool)
                .await?;
        }
        if let Some(cc) = Clearable::resolve(input.concurrency) {
            sqlx::query("UPDATE api_keys SET concurrency = ? WHERE id = ?")
                .bind(cc)
                .bind(&id)
                .execute(&*pool)
                .await?;
        }
        if let Some(provs) = &input.providers {
            sqlx::query("DELETE FROM api_key_providers WHERE key_id = ?")
                .bind(&id)
                .execute(&*pool)
                .await?;
            for pid in provs {
                sqlx::query(
                    "INSERT OR IGNORE INTO api_key_providers (key_id, provider_id) VALUES (?, ?)",
                )
                .bind(&id)
                .bind(pid)
                .execute(&*pool)
                .await?;
            }
        }
        if let Some(models) = &input.models {
            sqlx::query("DELETE FROM api_key_models WHERE key_id = ?")
                .bind(&id)
                .execute(&*pool)
                .await?;
            for m in models {
                sqlx::query(
                    "INSERT OR IGNORE INTO api_key_models (key_id, model_id) VALUES (?, ?)",
                )
                .bind(&id)
                .bind(m)
                .execute(&*pool)
                .await?;
            }
        }
        Ok(())
    }
    .await;
    if let Err(e) = mutator {
        tracing::error!("api key update failed for id {id}: {e}");
        return ApiError::internal("update failed").into_response();
    }
    engine::auth::invalidate().await;
    engine::domain::events::publish_board("keys");
    store::logs::audit(
        store::logs::SecurityEvent::new(
            store::logs::SEV_NOTICE,
            store::logs::CAT_KEY,
            "api_key_updated",
            store::logs::OUT_ALLOW,
            format!(
                "Updated secret key #{} ({})",
                id,
                if changed.is_empty() {
                    "no fields".to_string()
                } else {
                    changed.join(", ")
                }
            ),
        )
        .key(input.name.clone().unwrap_or_else(|| format!("key #{}", id)))
        .detail("fields", json!(changed)),
    );
    match load_key_full(&pool, id.clone()).await {
        Some(full) => engine::errors::data(
            StatusCode::OK,
            json!({ "id": id, "updated": true, "key": full }),
        ),
        None => ApiError::internal("key disappeared after update").into_response(),
    }
}
