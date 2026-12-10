use axum::{
    body::Body,
    extract::{Json, Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
fn session_token_from_headers(headers: &HeaderMap) -> Option<String> {
    let prefix = format!("{}=", engine::auth::DASHBOARD_COOKIE);
    headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| {
            c.split(';').find_map(|part| {
                let part = part.trim();
                part.strip_prefix(&prefix).map(|s| s.to_string())
            })
        })
}
async fn session_key_id(state: &AppState, headers: &HeaderMap) -> Option<String> {
    let token = session_token_from_headers(headers)?;
    match engine::auth::session_scope(&state.pool, &token).await {
        Ok(Some((role, Some(kid)))) if role == "user" => Some(kid),
        _ => None,
    }
}
fn forbidden() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({ "error": { "code": engine::codes::USER_FORBIDDEN, "message": "This surface is user-only" } })),
    )
        .into_response()
}
fn norm(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
async fn key_provider_scope(pool: &sqlx::SqlitePool, key_id: String) -> Vec<String> {
    sqlx::query_scalar("SELECT provider_id FROM api_key_providers WHERE key_id = ?")
        .bind(&key_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
}
async fn key_model_scope(pool: &sqlx::SqlitePool, key_id: String) -> Vec<String> {
    sqlx::query_scalar("SELECT model_id FROM api_key_models WHERE key_id = ?")
        .bind(&key_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
}
fn in_scope(providers: &[String], models: &[String], pid: &str, mid: &str) -> bool {
    if !providers.is_empty() && !providers.iter().any(|p| p.as_str() == pid) {
        return false;
    }
    if !models.is_empty() && !models.iter().any(|m| m == mid) {
        return false;
    }
    true
}
pub async fn get_user_catalog(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(key_id) = session_key_id(&state, &headers).await else {
        return forbidden();
    };
    let providers = key_provider_scope(&state.pool, key_id.clone()).await;
    let models = key_model_scope(&state.pool, key_id.clone()).await;
    #[allow(clippy::type_complexity)]
    let overrides: std::collections::HashMap<
        (String, String),
        (Option<String>, Option<String>, Option<String>),
    > = sqlx::query_as::<
        _,
        (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
        ),
    >(
        "SELECT provider_id, model_id, alias, system_prompt, response_footer \
             FROM api_key_catalog_overrides WHERE key_id = ?",
    )
    .bind(&key_id)
    .fetch_all(&*state.pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|(pid, mid, a, s, f)| ((pid, mid), (a, s, f)))
    .collect();
    let sql = r#"
        SELECT p.id, p.name, m.model_id, m.alias, m.system_prompt, m.response_footer, m.clone_of
        FROM provider_models m
        JOIN providers p ON p.id = m.provider_id
        WHERE m.enabled = 1 AND p.is_active = 1
    "#;
    let rows = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ),
    >(sql)
    .fetch_all(&*state.pool)
    .await
    .unwrap_or_default();
    let data: Vec<serde_json::Value> = rows
        .into_iter()
        .filter(|(pid, _, mid, _, _, _, clone_of)| {
            in_scope(&providers, &models, pid, mid)
                || clone_of
                    .as_deref()
                    .is_some_and(|src| in_scope(&providers, &models, pid, src))
        })
        .map(|(pid, pname, mid, g_alias, g_prompt, g_footer, clone_of)| {
            let (o_alias, o_prompt, o_footer) = overrides
                .get(&(pid.clone(), mid.clone()))
                .cloned()
                .unwrap_or((None, None, None));
            let overridden = o_alias.is_some() || o_prompt.is_some() || o_footer.is_some();
            let alias = o_alias.or(g_alias);
            let system_prompt = o_prompt.or(g_prompt);
            let response_footer = o_footer.or(g_footer);
            json!({
                "provider_id": pid,
                "provider_name": pname,
                "model_id": mid,
                "alias": alias,
                "system_prompt": system_prompt,
                "response_footer": response_footer,
                "clone_of": clone_of,
                "overridden": overridden,
            })
        })
        .collect();
    Json(json!({ "data": data, "count": data.len() })).into_response()
}
#[derive(Debug, Deserialize)]
pub struct UserCatalogEdit {
    pub model_id: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub response_footer: Option<String>,
}
pub async fn update_user_provider_model(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    headers: HeaderMap,
    Json(edit): Json<UserCatalogEdit>,
) -> Response {
    let Some(key_id) = session_key_id(&state, &headers).await else {
        return forbidden();
    };
    let providers = key_provider_scope(&state.pool, key_id.clone()).await;
    let models = key_model_scope(&state.pool, key_id.clone()).await;
    if !in_scope(&providers, &models, &provider_id, &edit.model_id) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": { "code": engine::codes::USER_FORBIDDEN, "message": "Model outside this key's scope" } })),
        )
            .into_response();
    }
    let alias = norm(edit.alias);
    let system_prompt = norm(edit.system_prompt);
    let response_footer = norm(edit.response_footer);
    let res = sqlx::query(
        "INSERT INTO api_key_catalog_overrides \
           (id, key_id, provider_id, model_id, alias, system_prompt, response_footer, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP) \
         ON CONFLICT(key_id, provider_id, model_id) DO UPDATE SET \
           alias = excluded.alias, \
           system_prompt = excluded.system_prompt, \
           response_footer = excluded.response_footer, \
           updated_at = CURRENT_TIMESTAMP",
    )
    .bind(engine::domain::ids::new_id())
    .bind(&key_id)
    .bind(&provider_id)
    .bind(&edit.model_id)
    .bind(&alias)
    .bind(&system_prompt)
    .bind(&response_footer)
    .execute(&*state.pool)
    .await;
    match res {
        Ok(_) => {
            let _ = state.engine.refresh_cache().await;
            Json(json!({ "data": { "ok": true } })).into_response()
        }
        Err(e) => crate::transport::api::internal_error("user_catalog", e),
    }
}
pub async fn get_user_usage(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(key_id) = session_key_id(&state, &headers).await else {
        return forbidden();
    };
    let pool = &*state.pool;
    type KeyRow = (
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
        "SELECT name, is_active, created_at, daily_quota, expires_at, token_limit, rpm, concurrency, key_prefix \
         FROM api_keys WHERE id = ?",
    )
    .bind(&key_id)
    .fetch_optional(pool)
    .await;
    let Some((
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
        Err(e) => return crate::transport::api::internal_error("user_usage", e),
    })
    else {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("key_not_found", "key not found"),
        )
            .into_response();
    };
    let class = match engine::auth::class_from_prefix(key_prefix.as_deref()) {
        Some("bansos") => "bansos",
        _ => "normal",
    };
    let requests_today: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM usage_logs WHERE key_id = ? AND {}",
        engine::domain::time::wib_today_clause("timestamp")
    )))
    .bind(&key_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    let tokens_used: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(prompt_tokens + completion_tokens), 0) FROM usage_logs WHERE key_id = ?",
    )
    .bind(&key_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    let status = if !is_active {
        "inactive"
    } else if let Some(exp) = &expires_at {
        if exp.as_str() <= engine::auth::now_utc_text().as_str() {
            "expired"
        } else {
            "active"
        }
    } else {
        "active"
    };
    let providers = key_provider_scope(pool, key_id.clone()).await;
    let models = key_model_scope(pool, key_id.clone()).await;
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
        query.fetch_all(pool).await.unwrap_or_default()
    };
    let recent: Vec<serde_json::Value> =
        sqlx::query_as::<_, (String, String, String, i64, i64, i64, i64, i64)>(
            "SELECT timestamp, model_requested, provider_name, prompt_tokens, completion_tokens, \
         cached_tokens, latency_ms, status_code \
         FROM usage_logs WHERE key_id = ? ORDER BY timestamp DESC, id DESC LIMIT 15",
        )
        .bind(&key_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(ts, model, provider, pt, ct, cached, lat, status_code)| {
            json!({
                "timestamp": ts, "model": model, "provider": provider,
                "prompt_tokens": pt, "completion_tokens": ct, "cached_tokens": cached,
                "latency_ms": lat, "status_code": status_code,
            })
        })
        .collect();
    let series: Vec<serde_json::Value> = sqlx::query_as::<_, (String, i64, i64, i64)>(
        "SELECT substr(timestamp, 1, 10) AS day, COUNT(*), \
         COALESCE(SUM(prompt_tokens + completion_tokens), 0), \
         COALESCE(SUM(cached_tokens), 0) \
         FROM usage_logs WHERE key_id = ? GROUP BY day ORDER BY day DESC LIMIT 14",
    )
    .bind(&key_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .rev()
    .map(|(day, requests, tokens, cached)| {
        json!({ "day": day, "requests": requests, "tokens": tokens, "cached": cached })
    })
    .collect();
    let by_model: Vec<serde_json::Value> =
        sqlx::query_as::<_, (String, String, i64, i64, i64, i64)>(
            "SELECT model_requested, provider_name, COUNT(*), \
         COALESCE(SUM(prompt_tokens + completion_tokens), 0), \
         COALESCE(SUM(cached_tokens), 0), \
         COALESCE(CAST(ROUND(AVG(latency_ms)) AS INTEGER), 0) \
         FROM usage_logs WHERE key_id = ? \
         GROUP BY model_requested, provider_name \
         ORDER BY COUNT(*) DESC LIMIT 20",
        )
        .bind(&key_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(model, provider, requests, tokens, cached, latency)| {
            json!({
                "model": model, "provider": provider,
                "requests": requests, "tokens": tokens,
                "cached_tokens": cached, "avg_latency_ms": latency,
            })
        })
        .collect();
    let lifetime =
        crate::transport::api::provider::keys::key_usage_summary(&state.pool, key_id.clone()).await;
    Json(json!({
        "data": {
            "id": key_id,
            "name": name,
            "class": class,
            "status": status,
            "created_at": created_at,
            "expires_at": expires_at,
            "is_active": is_active,
            "policy": {
                "daily_quota": daily_quota,
                "requests_today": requests_today,
                "token_limit": token_limit,
                "tokens_used": tokens_used,
                "rpm": rpm,
                "concurrency": concurrency,
                "providers": provider_names,
                "models": models,
            },
            "usage": {
                "requests": lifetime.requests,
                "input_tokens": lifetime.input_tokens,
                "output_tokens": lifetime.output_tokens,
                "cached_tokens": lifetime.cached_tokens,
                "last_used": lifetime.last_used,
                "failed": lifetime.failed,
                "avg_latency_ms": lifetime.avg_latency_ms,
            },
            "recent": recent,
            "series": series,
            "by_model": by_model,
        }
    }))
    .into_response()
}
pub async fn stream_user_usages(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(key_id) = session_key_id(&state, &headers).await else {
        return forbidden();
    };
    let pool = state.pool.clone();
    let mut usage_rx = engine::domain::events::subscribe();
    let mut active_rx = engine::domain::events::subscribe_active();
    let stream = async_stream::stream! {
        {
            let rows = sqlx::query_as::<_, (String, String, String, String, i64, i64, i64, i64, i64, Option<String>, i64, Option<String>)>(
                "SELECT id, timestamp, model_requested, model_actual, prompt_tokens, completion_tokens, \
                        cached_tokens, latency_ms, status_code, error_message, is_stream, connection \
                 FROM usage_logs WHERE key_id = ? ORDER BY timestamp DESC, id DESC LIMIT 50",
            )
            .bind(&key_id)
            .fetch_all(&*pool)
            .await
            .unwrap_or_default();
            if !rows.is_empty() {
                use serde_json::Value;
                let arr: Vec<Value> = rows
                    .into_iter()
                    .map(|(id, ts, mreq, mact, pt, ct, cached, lat, status, err, is_stream, conn)| {
                        json!({
                            "id": id, "timestamp": ts,
                            "model_requested": mreq, "model_actual": mact,
                            "prompt_tokens": pt, "completion_tokens": ct,
                            "cached_tokens": cached, "latency_ms": lat,
                            "status_code": status, "error_message": err,
                            "is_stream": is_stream, "connection": conn,
                        })
                    })
                    .collect();
                yield Ok::<_, std::convert::Infallible>(format!(
                    "event: usage\ndata: {}\n\n",
                    serde_json::to_string(&json!({ "initial": arr })).unwrap()
                ));
            }
        }
        {
            let active = state.active_requests.read().await;
            let mine: Vec<providers::proxy::ActiveRequest> = active
                .iter()
                .filter(|a| a.key_id.as_ref() == Some(&key_id))
                .cloned()
                .collect();
            yield Ok(format!(
                "event: active\ndata: {}\n\n",
                serde_json::to_string(&json!({ "data": mine })).unwrap()
            ));
        }
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                ev = usage_rx.recv() => {
                    if let Ok(e) = ev
                        && e.key_id.as_deref() == Some(key_id.as_str()) {
                            yield Ok(format!("event: usage\ndata: {}\n\n", serde_json::to_string(&e).unwrap()));
                        }
                }
                ev = active_rx.recv() => {
                    if ev.is_ok() {
                        let active = state.active_requests.read().await;
                        let mine: Vec<providers::proxy::ActiveRequest> = active
                            .iter()
                            .filter(|a| a.key_id.as_ref() == Some(&key_id))
                            .cloned()
                            .collect();
                        yield Ok(format!(
                            "event: active\ndata: {}\n\n",
                            serde_json::to_string(&json!({ "data": mine })).unwrap()
                        ));
                    }
                }
                _ = tick.tick() => {
                    let active = state.active_requests.read().await;
                    let mine: Vec<providers::proxy::ActiveRequest> = active
                        .iter()
                        .filter(|a| a.key_id.as_ref() == Some(&key_id))
                        .cloned()
                        .collect();
                    yield Ok(format!(
                        "event: active\ndata: {}\n\n",
                        serde_json::to_string(&json!({ "data": mine })).unwrap()
                    ));
                }
            }
        }
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::CONNECTION, "keep-alive")
        .header("X-Accel-Buffering", "no")
        .body(Body::from_stream(stream))
        .unwrap()
}
