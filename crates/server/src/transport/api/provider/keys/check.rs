use axum::extract::{Json, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use engine::SharedState;
use engine::errors::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::key_usage_summary;
fn evaluate_key_status(
    is_active: bool,
    expires_at: Option<String>,
    daily_quota: Option<i64>,
    token_limit: Option<i64>,
    requests_today: i64,
    tokens_used: i64,
) -> (&'static str, String, i64, Option<i64>) {
    let expired_at = expires_at.as_ref().and_then(|exp| {
        chrono::NaiveDateTime::parse_from_str(exp, "%Y-%m-%d %H:%M:%S")
            .or_else(|_| chrono::NaiveDateTime::parse_from_str(exp, "%Y-%m-%dT%H:%M:%S"))
            .or_else(|_| {
                chrono::NaiveDate::parse_from_str(exp, "%Y-%m-%d")
                    .map(|d| d.and_hms_opt(23, 59, 59).unwrap_or_default())
            })
            .ok()
            .filter(|ts| engine::domain::time::wib_passed(*ts))
    });
    let (status, reason) = if !is_active {
        (
            "disabled",
            "Switched off. The gateway rejects this key with 401.".to_string(),
        )
    } else if let Some(exp) = expired_at {
        (
            "expired",
            format!("Expired at {exp}; the gateway rejects this key with 401."),
        )
    } else if let Some(limit) = daily_quota {
        if requests_today >= limit {
            (
                "quota_exceeded",
                format!(
                    "Daily quota reached: {requests_today}/{limit} requests since WIB midnight."
                ),
            )
        } else {
            (
                "ok",
                format!("{requests_today}/{limit} requests used today."),
            )
        }
    } else if let Some(limit) = token_limit {
        if tokens_used >= limit {
            (
                "token_limit_exceeded",
                format!("Lifetime token budget reached: {tokens_used}/{limit} tokens."),
            )
        } else {
            ("ok", format!("{tokens_used}/{limit} tokens used."))
        }
    } else {
        (
            "ok",
            "Active, no expiry, no quota. The gateway accepts this key.".to_string(),
        )
    };
    (status, reason, requests_today, daily_quota)
}

#[derive(Debug, Serialize)]
pub struct KeyCheckReport {
    pub id: String,
    pub name: String,
    pub status: &'static str,
    pub reason: String,
    pub requests_today: i64,
    pub daily_quota: Option<i64>,
    pub tokens_used: i64,
    pub token_limit: Option<i64>,
    pub last_used_at: Option<String>,
}

pub async fn check_api_key(
    State(pool): State<SharedState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl IntoResponse {
    type KeyRow = (String, bool, Option<i64>, Option<String>, Option<i64>);
    let row = sqlx::query_as::<_, KeyRow>(
        "SELECT name, is_active, daily_quota, expires_at, token_limit FROM api_keys WHERE id = ?",
    )
    .bind(&id)
    .fetch_optional(&*pool)
    .await;
    let (name, is_active, daily_quota, expires_at, token_limit) = match row {
        Ok(Some(r)) => r,
        Ok(None) => {
            return ApiError::not_found("key_not_found", format!("no secret key with id {id}"))
                .into_response();
        }
        Err(e) => return crate::transport::api::internal_error("keys", e),
    };
    let requests_today: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM usage_logs WHERE key_id = ? AND {}",
        engine::domain::time::wib_today_clause("timestamp")
    )))
    .bind(&id)
    .fetch_one(&*pool)
    .await
    .unwrap_or(0);
    let tokens_used: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(prompt_tokens + completion_tokens), 0) FROM usage_logs WHERE key_id = ?",
    ).bind(&id).fetch_one(&*pool).await.unwrap_or(0);
    let last_used_at: Option<String> =
        sqlx::query_scalar("SELECT MAX(timestamp) FROM usage_logs WHERE key_id = ?")
            .bind(&id)
            .fetch_one(&*pool)
            .await
            .unwrap_or(None);
    let (status, reason, requests_today_actual, daily_quota_actual) = evaluate_key_status(
        is_active,
        expires_at,
        daily_quota,
        token_limit,
        requests_today,
        tokens_used,
    );
    let report = KeyCheckReport {
        id,
        name,
        status,
        reason,
        requests_today: requests_today_actual,
        daily_quota: daily_quota_actual,
        tokens_used,
        token_limit,
        last_used_at,
    };
    (StatusCode::OK, Json(json!({ "data": report }))).into_response()
}

#[derive(Deserialize)]
pub struct KeyCheckBody {
    api_key: String,
}

pub async fn keycheck_dashboard(State(pool): State<SharedState>, req: Request) -> Response {
    if !crate::transport::api::is_json_request(&req) {
        return ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content_type_required",
            "Send Content-Type: application/json",
        )
        .into_response();
    }
    let peer = engine::auth::effective_peer_ip(&req);
    if !engine::auth::keycheck_attempts_left(peer) {
        return ApiError::too_many_requests(
            "keycheck_throttled",
            "Too many key-check attempts from this address; wait a few minutes",
        )
        .into_response();
    }
    let body = match axum::body::to_bytes(req.into_body(), 4 * 1024).await {
        Ok(b) => b,
        Err(_) => {
            return ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "keycheck_body_too_large",
                "request body too large",
            )
            .into_response();
        }
    };
    let parsed: KeyCheckBody = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(_) => {
            return ApiError::bad_request("keycheck_body_invalid", "Send {\"api_key\": \"…\"}")
                .into_response();
        }
    };
    let key = parsed.api_key.trim();
    if key.is_empty() {
        return ApiError::bad_request("keycheck_key_required", "api_key is required")
            .into_response();
    }
    let hash = engine::auth::hash_key(key);
    type KeyRow = (
        String,
        String,
        bool,
        String,
        Option<i64>,
        Option<String>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<String>,
    );
    let row = sqlx::query_as::<_, KeyRow>(
        "SELECT id, name, is_active, created_at, daily_quota, expires_at, token_limit, \
         rpm, concurrency, key_prefix FROM api_keys WHERE key_hash = ?",
    )
    .bind(&hash)
    .fetch_optional(&*pool)
    .await;
    let Some((
        id,
        name,
        is_active,
        created_at,
        daily_quota,
        expires_at,
        token_limit,
        rpm,
        concurrency,
        key_prefix,
    )) = (match row {
        Ok(r) => r,
        Err(e) => return crate::transport::api::internal_error("keycheck", e),
    })
    else {
        engine::auth::note_keycheck_failure(peer);
        return ApiError::not_found("keycheck_key_not_found", "no key matches that secret")
            .into_response();
    };
    let providers: Vec<String> =
        sqlx::query_scalar("SELECT provider_id FROM api_key_providers WHERE key_id = ?")
            .bind(&id)
            .fetch_all(&*pool)
            .await
            .unwrap_or_default();
    let models: Vec<String> =
        sqlx::query_scalar("SELECT model_id FROM api_key_models WHERE key_id = ?")
            .bind(&id)
            .fetch_all(&*pool)
            .await
            .unwrap_or_default();
    let class = match engine::auth::class_from_prefix(key_prefix.as_deref()) {
        Some("bansos") => "bansos",
        _ => "normal",
    };
    // These counters must match admission exactly: cache hits are logged but
    // do not consume the daily request quota or the lifetime token budget.
    let requests_today = engine::auth::count_requests_today(&pool, id.clone()).await;
    let tokens_used = engine::auth::token_total_used(&pool, id.clone()).await;
    let (status, reason, requests_today_actual, daily_quota_actual) = evaluate_key_status(
        is_active,
        expires_at.clone(),
        daily_quota,
        token_limit,
        requests_today,
        tokens_used,
    );
    let lifetime = key_usage_summary(&pool, id.clone()).await;
    let usage = json!({
        "requests": lifetime.requests,
        "input_tokens": lifetime.input_tokens,
        "output_tokens": lifetime.output_tokens,
        "cached_tokens": lifetime.cached_tokens,
        "last_used": lifetime.last_used,
        "failed": lifetime.failed,
        "avg_latency_ms": lifetime.avg_latency_ms,
    });
    let provider_names: Vec<String> = if providers.is_empty() {
        Vec::new()
    } else {
        let mut q = String::from("SELECT name FROM providers WHERE id IN (");
        for (i, _) in providers.iter().enumerate() {
            if i > 0 {
                q.push(',');
            }
            q.push('?');
        }
        q.push(')');
        let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(q));
        for pid in &providers {
            query = query.bind(pid);
        }
        query.fetch_all(&*pool).await.unwrap_or_default()
    };
    let series: Vec<serde_json::Value> = sqlx::query_as::<_, (String, i64, i64, i64)>(
        "SELECT substr(timestamp, 1, 10) AS day, COUNT(*), \
         COALESCE(SUM(prompt_tokens + completion_tokens), 0), \
         COALESCE(SUM(cached_tokens), 0) \
         FROM usage_logs WHERE key_id = ? GROUP BY day ORDER BY day DESC LIMIT 14",
    )
    .bind(&id)
    .fetch_all(&*pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .rev()
    .map(|(day, requests, tokens, cached)| {
        json!({ "day": day, "requests": requests, "tokens": tokens, "cached": cached })
    })
    .collect();
    let recent: Vec<serde_json::Value> =
        sqlx::query_as::<_, (String, String, String, i64, i64, i64, i64, i64)>(
            "SELECT timestamp, model_requested, provider_name, prompt_tokens, completion_tokens, \
         cached_tokens, latency_ms, status_code \
         FROM usage_logs WHERE key_id = ? ORDER BY timestamp DESC, id DESC LIMIT 15",
        )
        .bind(&id)
        .fetch_all(&*pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(ts, model, provider, pt, ct, cached, lat, status)| {
            json!({
                "timestamp": ts, "model": model, "provider": provider,
                "prompt_tokens": pt, "completion_tokens": ct, "cached_tokens": cached,
                "latency_ms": lat, "status_code": status,
            })
        })
        .collect();
    (
        StatusCode::OK,
        Json(json!({
            "data": {
                "id": id,
                "name": name,
                "class": class,
                "status": status,
                "reason": reason,
                "created_at": created_at,
                "expires_at": expires_at,
                "is_active": is_active,
                "policy": {
                    "daily_quota": daily_quota_actual,
                    "requests_today": requests_today_actual,
                    "token_limit": token_limit,
                    "tokens_used": tokens_used,
                    "rpm": rpm,
                    "concurrency": concurrency,
                    "providers": provider_names,
                    "scoped_providers": providers,
                    "models": models,
                },
                "usage": usage,
                "series": series,
                "recent": recent,
            }
        })),
    )
        .into_response()
}
