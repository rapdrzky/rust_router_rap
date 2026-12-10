use axum::extract::{Json, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use engine::SharedState;
use engine::errors::ApiError;
use serde::Deserialize;
use serde_json::json;

use super::read_key_defaults;
#[derive(Debug, Deserialize)]
pub struct ApiKeyInput {
    pub name: String,
    #[serde(default, deserialize_with = "double_option_i64")]
    pub daily_quota: Option<Option<i64>>,
    pub expires_at: Option<String>,
    #[serde(default, deserialize_with = "double_option_i64")]
    pub token_limit: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option_i64")]
    pub rpm: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option_i64")]
    pub concurrency: Option<Option<i64>>,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub secret_class: Option<String>,
}

fn double_option_i64<'de, D>(d: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v: serde_json::Value = serde::Deserialize::deserialize(d)?;
    if v.is_null() {
        Ok(Some(None))
    } else {
        v.as_i64()
            .map(|n| Some(Some(n)))
            .ok_or_else(|| serde::de::Error::custom("expected integer or null"))
    }
}

pub fn resolve_policy<T>(sent: Option<Option<T>>, default: Option<T>) -> Option<T> {
    match sent {
        Some(value) => value,
        None => default,
    }
}

pub async fn create_api_key_handler(
    State(pool): State<SharedState>,
    engine::PeerIp(peer): engine::PeerIp,
    Json(input): Json<ApiKeyInput>,
) -> impl IntoResponse {
    if let Some(ip) = peer
        && !engine::auth::key_creation_allowed(ip)
    {
        return ApiError::too_many_requests(
            "key_creation_throttled",
            "Too many API keys created from this address; wait a minute",
        )
        .into_response();
    }
    if input.name.trim().is_empty() {
        return ApiError::bad_request("key_name_required", "name is required").into_response();
    }
    let defaults = read_key_defaults(&pool).await;
    let daily_quota = resolve_policy(input.daily_quota, defaults.daily_quota);
    let token_limit = resolve_policy(input.token_limit, defaults.token_limit);
    let rpm = resolve_policy(input.rpm, defaults.rpm);
    let concurrency = resolve_policy(input.concurrency, defaults.concurrency);
    let class = match input.secret_class.as_deref() {
        None | Some("live") => "live",
        Some("bansos") => "bansos",
        Some(other) => {
            return ApiError::bad_request(
                "key_secret_class_unknown",
                format!("unknown secret_class '{other}'"),
            )
            .into_response();
        }
    };
    match engine::auth::create_api_key(
        &pool,
        engine::auth::NewApiKey {
            name: input.name.trim(),
            class,
            daily_quota,
            expires_at: input.expires_at.clone(),
            token_limit,
            rpm,
            concurrency,
            providers: &input.providers,
            models: &input.models,
        },
    )
    .await
    {
        Ok((key, _hash)) => {
            engine::domain::events::publish_board("keys");
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_KEY,
                    "api_key_created",
                    store::logs::OUT_ALLOW,
                    format!("Created secret key '{}'", input.name.trim()),
                )
                .detail("name", json!(input.name.trim()))
                .detail("daily_quota", json!(daily_quota))
                .detail("token_limit", json!(token_limit))
                .detail("rpm", json!(rpm))
                .detail("concurrency", json!(concurrency))
                .detail("expires_at", json!(input.expires_at))
                .detail("providers", json!(input.providers))
                .detail("models", json!(input.models)),
            );
            engine::errors::data(
                StatusCode::CREATED,
                json!({
                    "api_key": key,
                    "name": input.name,
                    "note": "Store this key securely; it will not be shown again"
                }),
            )
        }
        Err(e) => ApiError::bad_request("key_policy_rejected", e.to_string()).into_response(),
    }
}

pub async fn delete_api_key(
    State(pool): State<SharedState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl IntoResponse {
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM api_keys WHERE id = ?")
        .bind(&id)
        .fetch_optional(&*pool)
        .await
        .ok()
        .flatten();
    let result = sqlx::query(
        "DELETE FROM api_keys WHERE id = ?; DELETE FROM response_cache WHERE key_id = ?;",
    )
    .bind(&id)
    .bind(&id)
    .execute(&*pool)
    .await;
    if matches!(&result, Ok(r) if r.rows_affected() > 0) {
        let _ = sqlx::query("DELETE FROM dashboard_sessions WHERE key_id = ?")
            .bind(&id)
            .execute(&*pool)
            .await;
        engine::auth::invalidate().await;
        engine::domain::events::publish_board("keys");
    }
    match result {
        Ok(r) if r.rows_affected() > 0 => {
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_KEY,
                    "api_key_deleted",
                    store::logs::OUT_ALLOW,
                    format!(
                        "Deleted secret key '{}'",
                        name.as_deref().unwrap_or("(unknown)")
                    ),
                )
                .key(name.as_deref().unwrap_or("(unknown)"))
                .detail("key_id", json!(id))
                .detail("name", json!(name)),
            );
            engine::errors::data(StatusCode::OK, json!({ "id": id, "deleted": true }))
        }
        _ => ApiError::not_found("key_not_found", format!("no secret key with id {id}"))
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub struct BulkKeyAction {
    pub action: String,
}

pub async fn bulk_api_keys(
    State(pool): State<SharedState>,
    Json(input): Json<BulkKeyAction>,
) -> Response {
    let action = input.action.as_str();
    let (updated, deleted) = match action {
        "enable_all" | "disable_all" => {
            let active = action == "enable_all";
            match sqlx::query("UPDATE api_keys SET is_active = ?")
                .bind(active)
                .execute(&*pool)
                .await
            {
                Ok(r) => {
                    if !active {
                        let _ =
                            sqlx::query("DELETE FROM dashboard_sessions WHERE key_id IS NOT NULL")
                                .execute(&*pool)
                                .await;
                    }
                    (r.rows_affected(), 0)
                }
                Err(e) => {
                    tracing::error!("bulk api key update failed: {e}");
                    return ApiError::internal("bulk key update failed").into_response();
                }
            }
        }
        "delete_expired" | "delete_unused" | "delete_all" => {
            let now = engine::domain::time::now_wib();
            let (cache_sql, key_sql, bind_cutoff) = match action {
                "delete_expired" => (
                    "DELETE FROM response_cache WHERE key_id IN (SELECT id FROM api_keys \
                     WHERE expires_at IS NOT NULL AND expires_at <> '' AND expires_at <= ?)",
                    "DELETE FROM api_keys \
                     WHERE expires_at IS NOT NULL AND expires_at <> '' AND expires_at <= ?",
                    true,
                ),
                "delete_unused" => (
                    "DELETE FROM response_cache WHERE key_id IN (SELECT id FROM api_keys \
                     WHERE last_used_at IS NULL)",
                    "DELETE FROM api_keys WHERE last_used_at IS NULL",
                    false,
                ),
                _ => ("DELETE FROM response_cache", "DELETE FROM api_keys", false),
            };
            let mut cache_query = sqlx::query(cache_sql);
            let mut key_query = sqlx::query(key_sql);
            if bind_cutoff {
                cache_query = cache_query.bind(&now);
                key_query = key_query.bind(&now);
            }
            if let Err(e) = cache_query.execute(&*pool).await {
                tracing::error!("bulk key cache delete failed: {e}");
                return ApiError::internal("bulk key delete failed").into_response();
            }
            let deleted = match key_query.execute(&*pool).await {
                Ok(r) => r.rows_affected(),
                Err(e) => {
                    tracing::error!("bulk key delete failed: {e}");
                    return ApiError::internal("bulk key delete failed").into_response();
                }
            };
            let _ = sqlx::query(
                "DELETE FROM dashboard_sessions WHERE key_id IS NOT NULL \
                 AND key_id NOT IN (SELECT id FROM api_keys)",
            )
            .execute(&*pool)
            .await;
            (0, deleted)
        }
        _ => {
            return ApiError::bad_request(
                "key_bulk_action_unknown",
                format!("unknown bulk action '{action}'"),
            )
            .into_response();
        }
    };
    engine::auth::invalidate().await;
    engine::domain::events::publish_board("keys");
    store::logs::audit(
        store::logs::SecurityEvent::new(
            store::logs::SEV_NOTICE,
            store::logs::CAT_KEY,
            "api_key_bulk_action",
            store::logs::OUT_ALLOW,
            format!("Bulk key action: {action}"),
        )
        .detail("action", json!(action))
        .detail("updated", json!(updated))
        .detail("deleted", json!(deleted)),
    );
    let mut payload = json!({ "action": action });
    if action.starts_with("delete") {
        payload["deleted"] = json!(deleted);
    } else {
        payload["updated"] = json!(updated);
    }
    engine::errors::data(StatusCode::OK, payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test]
    fn resolve_policy_distinguishes_absent_from_explicit_null() {
        assert_eq!(
            resolve_policy::<i64>(None, Some(5)),
            Some(5),
            "absent inherits"
        );
        assert_eq!(
            resolve_policy::<i64>(Some(None), Some(5)),
            None,
            "explicit null is unlimited"
        );
        assert_eq!(
            resolve_policy::<i64>(Some(Some(9)), Some(5)),
            Some(9),
            "an explicit value wins"
        );
        assert_eq!(
            resolve_policy::<i64>(None, None),
            None,
            "nothing to inherit"
        );
    }
    #[test]
    fn double_option_reads_three_states() {
        #[derive(serde::Deserialize)]
        struct Body {
            #[serde(default, deserialize_with = "double_option_i64")]
            quota: Option<Option<i64>>,
        }
        let absent: Body = serde_json::from_str("{}").unwrap();
        assert_eq!(
            absent.quota, None,
            "an absent field must not inherit silently"
        );
        let null: Body = serde_json::from_str(r#"{"quota":null}"#).unwrap();
        assert_eq!(null.quota, Some(None), "an explicit null means unlimited");
        let value: Body = serde_json::from_str(r#"{"quota":7}"#).unwrap();
        assert_eq!(value.quota, Some(Some(7)), "a number is that limit");
    }

    #[tokio::test]
    async fn bulk_actions_toggle_and_delete_keys() {
        let pool: SharedState = Arc::new(crate::tests::common::test_db("keys-bulk").await);
        for n in 0..2 {
            engine::auth::create_api_key(
                &pool,
                engine::auth::NewApiKey {
                    name: &format!("bulk{n}"),
                    class: "live",
                    daily_quota: None,
                    expires_at: None,
                    token_limit: None,
                    rpm: None,
                    concurrency: None,
                    providers: &[],
                    models: &[],
                },
            )
            .await
            .unwrap();
        }
        let res = bulk_api_keys(
            State(pool.clone()),
            Json(BulkKeyAction {
                action: "disable_all".into(),
            }),
        )
        .await;
        assert_eq!(res.status(), StatusCode::OK);
        let disabled: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_keys WHERE is_active = 0")
            .fetch_one(&*pool)
            .await
            .unwrap();
        assert_eq!(disabled, 2, "disable_all switches every key off");
        bulk_api_keys(
            State(pool.clone()),
            Json(BulkKeyAction {
                action: "enable_all".into(),
            }),
        )
        .await;
        let enabled: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_keys WHERE is_active = 1")
            .fetch_one(&*pool)
            .await
            .unwrap();
        assert_eq!(enabled, 2, "enable_all switches every key on");
        bulk_api_keys(
            State(pool.clone()),
            Json(BulkKeyAction {
                action: "delete_unused".into(),
            }),
        )
        .await;
        let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_keys")
            .fetch_one(&*pool)
            .await
            .unwrap();
        assert_eq!(remaining, 0, "delete_unused removes keys with no usage");
        let res = bulk_api_keys(
            State(pool),
            Json(BulkKeyAction {
                action: "explode".into(),
            }),
        )
        .await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }
}
