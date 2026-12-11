use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use engine::SharedState;
use engine::errors::ApiError;
use serde::{Deserialize, Serialize};

/// Window for the daily series, totals, and top models. `recent` always shows
/// the ten latest requests so an old key still exposes its last activity.
#[derive(Debug, Deserialize)]
pub struct KeyUsageQuery {
    pub days: Option<i64>,
}

const DEFAULT_DAYS: i64 = 30;
const MIN_DAYS: i64 = 1;
const MAX_DAYS: i64 = 90;

pub fn clamp_days(days: Option<i64>) -> i64 {
    days.unwrap_or(DEFAULT_DAYS).clamp(MIN_DAYS, MAX_DAYS)
}

#[derive(Debug, sqlx::FromRow)]
struct KeyRecord {
    id: String,
    name: String,
    key_prefix: Option<String>,
    is_active: bool,
    expires_at: Option<String>,
    rpm: Option<i64>,
    concurrency: Option<i64>,
    daily_quota: Option<i64>,
    token_limit: Option<i64>,
    key_sealed: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct UsageKey {
    pub id: String,
    pub name: String,
    pub key_prefix: Option<String>,
    pub secret_class: String,
    pub is_active: bool,
    pub expires_at: Option<String>,
    pub rpm: Option<i64>,
    pub concurrency: Option<i64>,
    pub daily_quota: Option<i64>,
    pub token_limit: Option<i64>,
}

#[derive(Debug, Serialize, Default)]
pub struct UsageTotals {
    pub requests: i64,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cost_micro_usd: i64,
    pub errors: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct UsageDay {
    pub day: String,
    pub requests: i64,
    pub tokens: i64,
    pub cost_micro_usd: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct UsageModel {
    pub model: String,
    pub requests: i64,
    pub tokens: i64,
    pub cost_micro_usd: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct UsageRecent {
    pub timestamp: String,
    pub model: String,
    pub provider_name: String,
    pub status_code: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cost_micro_usd: i64,
    pub latency_ms: i64,
}

#[derive(Debug, Serialize)]
pub struct KeyUsageDetail {
    pub key: UsageKey,
    pub totals: UsageTotals,
    pub days: Vec<UsageDay>,
    pub top_models: Vec<UsageModel>,
    pub recent: Vec<UsageRecent>,
}

/// Detail and usage for one API key, read-only. The key record carries no
/// secret bytes; `secret_class` is resolved from the stored prefix, falling
/// back to the sealed secret only for keys created before prefix classes.
pub async fn key_usage(
    State(state): State<engine::SharedState>,
    Path(id): Path<String>,
    Query(q): Query<KeyUsageQuery>,
) -> axum::response::Response {
    match load_key_usage(&state, &id, clamp_days(q.days)).await {
        Ok(detail) => engine::errors::data(StatusCode::OK, detail),
        Err(err) => err.into_response(),
    }
}

async fn load_key_usage(
    state: &SharedState,
    id: &str,
    days: i64,
) -> Result<KeyUsageDetail, ApiError> {
    let record = sqlx::query_as::<_, KeyRecord>(
        "SELECT id, name, key_prefix, is_active, expires_at, rpm, concurrency, \
         daily_quota, token_limit, key_sealed FROM api_keys WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&**state)
    .await?
    .ok_or_else(|| ApiError::not_found("key_not_found", format!("no secret key with id {id}")))?;

    // `usage_daily` outlives raw rows, so it drives the series and totals.
    // The cutoff includes today, so days = 30 means today plus the 29 before.
    let since = format!("-{} days", days - 1);

    let (requests, tokens_in, tokens_out, cost_micro_usd) =
        sqlx::query_as::<_, (i64, i64, i64, i64)>(
            "SELECT COALESCE(SUM(requests), 0), COALESCE(SUM(prompt_tokens), 0), \
         COALESCE(SUM(completion_tokens), 0), COALESCE(SUM(cost_micro_usd), 0) \
         FROM usage_daily WHERE key_id = ? AND day >= date(datetime('now', '+7 hours'), ?)",
        )
        .bind(id)
        .bind(&since)
        .fetch_one(&**state)
        .await?;

    let errors: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM usage_logs WHERE key_id = ? \
         AND timestamp >= datetime('now', '+7 hours', 'start of day', ?) \
         AND COALESCE(status_code, 0) >= 400",
    )
    .bind(id)
    .bind(&since)
    .fetch_one(&**state)
    .await?;

    let days_rows = sqlx::query_as::<_, UsageDay>(
        "SELECT day, COALESCE(SUM(requests), 0) AS requests, \
         COALESCE(SUM(prompt_tokens + completion_tokens), 0) AS tokens, \
         COALESCE(SUM(cost_micro_usd), 0) AS cost_micro_usd \
         FROM usage_daily WHERE key_id = ? AND day >= date(datetime('now', '+7 hours'), ?) \
         GROUP BY day ORDER BY day",
    )
    .bind(id)
    .bind(&since)
    .fetch_all(&**state)
    .await?;

    let top_models = sqlx::query_as::<_, UsageModel>(
        "SELECT model, COALESCE(SUM(requests), 0) AS requests, \
         COALESCE(SUM(prompt_tokens + completion_tokens), 0) AS tokens, \
         COALESCE(SUM(cost_micro_usd), 0) AS cost_micro_usd \
         FROM usage_daily WHERE key_id = ? AND day >= date(datetime('now', '+7 hours'), ?) \
         GROUP BY model ORDER BY SUM(requests) DESC, SUM(prompt_tokens + completion_tokens) DESC \
         LIMIT 5",
    )
    .bind(id)
    .bind(&since)
    .fetch_all(&**state)
    .await?;

    let recent = sqlx::query_as::<_, UsageRecent>(
        "SELECT COALESCE(timestamp, '') AS timestamp, COALESCE(model_requested, '') AS model, \
         COALESCE(provider_name, '') AS provider_name, COALESCE(status_code, 0) AS status_code, \
         COALESCE(prompt_tokens, 0) AS prompt_tokens, COALESCE(completion_tokens, 0) AS completion_tokens, \
         COALESCE(cost_micro_usd, 0) AS cost_micro_usd, COALESCE(latency_ms, 0) AS latency_ms \
         FROM usage_logs WHERE key_id = ? ORDER BY timestamp DESC, id DESC LIMIT 10",
    )
    .bind(id)
    .fetch_all(&**state)
    .await?;

    Ok(KeyUsageDetail {
        key: UsageKey {
            id: record.id,
            name: record.name,
            secret_class: resolve_secret_class(record.key_prefix.as_deref(), record.key_sealed),
            key_prefix: record.key_prefix,
            is_active: record.is_active,
            expires_at: record.expires_at,
            rpm: record.rpm,
            concurrency: record.concurrency,
            daily_quota: record.daily_quota,
            token_limit: record.token_limit,
        },
        totals: UsageTotals {
            requests,
            tokens_in,
            tokens_out,
            cost_micro_usd,
            errors,
        },
        days: days_rows,
        top_models,
        recent,
    })
}

fn resolve_secret_class(prefix: Option<&str>, sealed: Option<String>) -> String {
    if let Some(class) = engine::auth::class_from_prefix(prefix) {
        return class.to_string();
    }
    match sealed.and_then(|s| crypto::secrets::open_in("api_keys.key_sealed", &s).ok()) {
        Some(secret) if engine::auth::secret_is_bansos(&secret) => "bansos".to_string(),
        _ => "live".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::common::test_db;
    use axum::body::to_bytes;
    use axum::response::IntoResponse;
    use serde_json::Value;
    use std::future::Future;
    use std::sync::Arc;

    async fn response_parts(
        response: impl Future<Output = impl IntoResponse>,
    ) -> (StatusCode, Value) {
        let resp = response.await.into_response();
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, body)
    }

    fn query(days: Option<i64>) -> Query<KeyUsageQuery> {
        Query(KeyUsageQuery { days })
    }

    #[tokio::test]
    async fn key_usage_reports_totals_days_and_recent() {
        let pool: SharedState = Arc::new(test_db("key-usage-detail").await);
        let (_, hash) = engine::auth::create_api_key(
            &pool,
            engine::auth::NewApiKey {
                name: "usage-key",
                class: "live",
                daily_quota: Some(50),
                expires_at: None,
                token_limit: None,
                rpm: Some(10),
                concurrency: Some(2),
                providers: &[],
                models: &[],
            },
        )
        .await
        .unwrap();
        let id: String = sqlx::query_scalar("SELECT id FROM api_keys WHERE key_hash = ?")
            .bind(&hash)
            .fetch_one(&*pool)
            .await
            .unwrap();

        sqlx::query(
            "INSERT INTO usage_daily (day, key_id, provider_name, model, requests, prompt_tokens, completion_tokens, cost_micro_usd) \
             VALUES (date(datetime('now', '+7 hours'), '-1 day'), ?, 'prov', 'model-a', 3, 100, 50, 700), \
                    (date(datetime('now', '+7 hours')), ?, 'prov', 'model-b', 2, 40, 30, 300)",
        )
        .bind(&id)
        .bind(&id)
        .execute(&*pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO usage_logs (id, timestamp, model_requested, provider_name, prompt_tokens, completion_tokens, status_code, latency_ms, key_id, cost_micro_usd) \
             VALUES ('u-old', datetime('now', '+7 hours', '-1 day'), 'model-a', 'prov', 100, 50, 200, 40, ?, 700), \
                    ('u-new', datetime('now', '+7 hours'), 'model-b', 'prov', 40, 30, 500, 90, ?, 300)",
        )
        .bind(&id)
        .bind(&id)
        .execute(&*pool)
        .await
        .unwrap();

        let (status, body) = response_parts(key_usage(
            State(pool.clone()),
            Path(id.clone()),
            query(Some(7)),
        ))
        .await;

        assert_eq!(status, StatusCode::OK);
        let data = &body["data"];
        assert_eq!(data["key"]["id"], id);
        assert_eq!(data["key"]["name"], "usage-key");
        assert_eq!(data["key"]["secret_class"], "live");
        assert_eq!(data["key"]["rpm"], 10);
        assert_eq!(data["key"]["daily_quota"], 50);
        assert!(
            data["key"].get("key_sealed").is_none(),
            "secrets never leave the server"
        );

        assert_eq!(data["totals"]["requests"], 5);
        assert_eq!(data["totals"]["tokens_in"], 140);
        assert_eq!(data["totals"]["tokens_out"], 80);
        assert_eq!(data["totals"]["cost_micro_usd"], 1000);
        assert_eq!(data["totals"]["errors"], 1);

        let days = data["days"].as_array().unwrap();
        assert_eq!(days.len(), 2, "one row per active day, oldest first");
        assert_eq!(days[0]["requests"], 3);
        assert_eq!(days[0]["tokens"], 150);
        assert_eq!(days[1]["requests"], 2);

        let models = data["top_models"].as_array().unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0]["model"], "model-a");

        let recent = data["recent"].as_array().unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0]["status_code"], 500);
        assert_eq!(recent[0]["model"], "model-b");
        assert_eq!(recent[1]["model"], "model-a");
    }

    #[tokio::test]
    async fn key_usage_returns_not_found_for_unknown_key() {
        let pool: SharedState = Arc::new(test_db("key-usage-missing").await);
        let (status, body) =
            response_parts(key_usage(State(pool), Path("missing".into()), query(None))).await;

        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"]["code"], "key_not_found");
    }

    #[test]
    fn days_are_clamped_to_the_supported_window() {
        assert_eq!(clamp_days(None), 30);
        assert_eq!(clamp_days(Some(0)), 1);
        assert_eq!(clamp_days(Some(365)), 90);
        assert_eq!(clamp_days(Some(7)), 7);
    }
}
