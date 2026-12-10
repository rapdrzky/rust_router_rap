use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};
use engine::SharedState;
use engine::http::http_client;
use serde::{Deserialize, Serialize};
use serde_json::json;
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ProviderModelRow {
    pub id: String,
    pub provider_id: String,
    pub model_id: String,
    pub display_name: Option<String>,
    pub is_valid: Option<bool>,
    pub latency_ms: Option<i64>,
    pub error_message: Option<String>,
    pub tested_at: Option<String>,
    pub fetched_at: Option<String>,
    pub alias: Option<String>,
    pub system_prompt: Option<String>,
    pub response_footer: Option<String>,
    pub clone_of: Option<String>,
    pub modality: Option<String>,
    pub enabled: bool,
    pub context_length: Option<i64>,
}
async fn fetch_models_via_transport(
    endpoint: &str,
    api_key: &str,
    anthropic: bool,
    egress: Option<&engine::egress::EgressProxy>,
    timeout_secs: u64,
) -> Result<Vec<(String, Option<String>, Option<i64>)>, String> {
    let client = providers::providers::client(
        providers::providers::ClientBound::Total(timeout_secs),
        egress,
    )
    .map_err(|e| e.to_string())?;
    let (send_url, relay_headers): (String, Vec<(&'static str, String)>) = match egress {
        Some(eg) => match providers::providers::relay_request_for(eg, endpoint) {
            Some((u, h)) => (u, h),
            None => (endpoint.to_string(), Vec::new()),
        },
        None => (endpoint.to_string(), Vec::new()),
    };
    let mut req = client
        .get(&send_url)
        .timeout(std::time::Duration::from_secs(timeout_secs));
    if anthropic {
        req = req
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01");
    } else {
        req = req.header("authorization", format!("Bearer {api_key}"));
    }
    for (name, value) in relay_headers {
        req = req.header(name, value);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("Upstream returned {}", resp.status()));
    }
    let body: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    let arr = body
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| "Not a /models response: no data array; check the base URL".to_string())?;
    Ok(arr
        .iter()
        .filter_map(|m| {
            let mid = m.get("id").and_then(|v| v.as_str())?.to_string();
            let name = m
                .get("display_name")
                .or_else(|| m.get("name"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let ctx_len = m
                .get("context_window")
                .or_else(|| m.get("context_length"))
                .or_else(|| m.get("max_context_length"))
                .or_else(|| m.get("max_tokens"))
                .and_then(|v| v.as_u64().map(|v| v as i64));
            Some((mid, name, ctx_len))
        })
        .collect())
}
#[derive(Debug, Deserialize)]
pub struct PreflightModelsInput {
    pub base_url: Option<String>,
    pub api_key: Option<String>,
}
const PREFLIGHT_TIMEOUT_SECS: u64 = 30;
async fn probe_model_endpoint(
    ptype: &str,
    api_key: &str,
    base_url: Option<&str>,
    model_id: &str,
) -> (bool, u16, String) {
    match ptype {
        "anthropic" => {
            let url = base_url
                .map(engine::upstream::canonical_base_url)
                .unwrap_or_else(|| "https://api.anthropic.com/v1".to_string());
            let endpoint = format!("{}/messages", url);
            let body = serde_json::json!({
                "model": model_id,
                "max_tokens": 5,
                "messages": [{"role": "user", "content": "hi"}]
            });
            let client = http_client();
            match client
                .post(&endpoint)
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01")
                .header("content-type", "application/json")
                .json(&body)
                .timeout(std::time::Duration::from_secs(20))
                .send()
                .await
            {
                Ok(r) => {
                    let sc = r.status().as_u16();
                    let txt = r.text().await.unwrap_or_default();
                    if sc == 200 {
                        (true, sc, "Model works".to_string())
                    } else if sc == 404 {
                        (
                            false,
                            sc,
                            "Model not available on this provider".to_string(),
                        )
                    } else if sc == 401 || sc == 403 {
                        (false, sc, "Access denied for this model".to_string())
                    } else {
                        let msg = serde_json::from_str::<serde_json::Value>(&txt)
                            .ok()
                            .and_then(|v| v["error"]["message"].as_str().map(|s| s.to_string()))
                            .unwrap_or_else(|| txt.chars().take(150).collect());
                        (false, sc, msg)
                    }
                }
                Err(e) => (false, 0, e.to_string()),
            }
        }
        "mock" => (true, 200, "Mock model: always valid".to_string()),
        _ => {
            let url = base_url
                .map(engine::upstream::canonical_base_url)
                .unwrap_or_else(|| "https://api.openai.com/v1".to_string());
            let endpoint = format!("{}/chat/completions", url);
            let body = serde_json::json!({
                "model": model_id,
                "messages": [{"role": "user", "content": "hi"}],
                "max_tokens": 5
            });
            let client = http_client();
            match client
                .post(&endpoint)
                .header("authorization", format!("Bearer {}", api_key))
                .header("content-type", "application/json")
                .json(&body)
                .timeout(std::time::Duration::from_secs(20))
                .send()
                .await
            {
                Ok(r) => {
                    let sc = r.status().as_u16();
                    let txt = r.text().await.unwrap_or_default();
                    if sc == 200 {
                        (true, sc, "Model works".to_string())
                    } else if sc == 404 || sc == 400 {
                        let msg = serde_json::from_str::<serde_json::Value>(&txt)
                            .ok()
                            .and_then(|v| v["error"]["message"].as_str().map(|s| s.to_string()))
                            .unwrap_or_else(|| txt.chars().take(150).collect());
                        (false, sc, msg)
                    } else if sc == 401 {
                        (false, sc, "Invalid API key".to_string())
                    } else {
                        let msg = serde_json::from_str::<serde_json::Value>(&txt)
                            .ok()
                            .and_then(|v| v["error"]["message"].as_str().map(|s| s.to_string()))
                            .unwrap_or_else(|| txt.chars().take(150).collect());
                        (false, sc, msg)
                    }
                }
                Err(e) => (false, 0, e.to_string()),
            }
        }
    }
}
pub async fn preflight_list_models(Json(input): Json<PreflightModelsInput>) -> impl IntoResponse {
    let base_url = match input
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(u) => match engine::upstream::validate_upstream_url_for_fetch(u).await {
            Ok(c) => Some(c),
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    engine::errors::body("models_invalid", e),
                )
                    .into_response();
            }
        },
        None => None,
    };
    let api_key = input.api_key.unwrap_or_default();
    let anthropic =
        crate::transport::api::validation::detect_anthropic(base_url.as_deref(), &api_key);
    let wire_type = if anthropic { "anthropic" } else { "openai" };
    let url = base_url
        .as_deref()
        .map(engine::upstream::canonical_base_url)
        .unwrap_or_else(|| {
            if anthropic {
                "https://api.anthropic.com/v1".to_string()
            } else {
                "https://api.openai.com/v1".to_string()
            }
        });
    match fetch_models_via_transport(
        &format!("{url}/models"),
        &api_key,
        anthropic,
        None,
        PREFLIGHT_TIMEOUT_SECS,
    )
    .await
    {
        Ok(list) => {
            let models: Vec<_> = list
                .into_iter()
                .map(|(id, display_name, context_window)| {
                    json!({ "id": id, "display_name": display_name, "context_window": context_window })
                })
                .collect();
            (
                StatusCode::OK,
                Json(json!({
                    "models": models,
                    "count": models.len(),
                    "type": wire_type
                })),
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::OK,
            Json(json!({ "error": e, "models": [], "count": 0, "type": wire_type })),
        )
            .into_response(),
    }
}
pub async fn preflight_test_model(
    axum::extract::Path(model_id): axum::extract::Path<String>,
    Json(input): Json<PreflightModelsInput>,
) -> impl IntoResponse {
    let base_url = match input
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(u) => match engine::upstream::validate_upstream_url_for_fetch(u).await {
            Ok(c) => Some(c),
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    engine::errors::body("models_invalid", e),
                )
                    .into_response();
            }
        },
        None => None,
    };
    let api_key = input.api_key.unwrap_or_default();
    let ptype =
        if crate::transport::api::validation::detect_anthropic(base_url.as_deref(), &api_key) {
            "anthropic"
        } else {
            "openai"
        };
    let start = std::time::Instant::now();
    let (valid, status_code, message) =
        probe_model_endpoint(ptype, &api_key, base_url.as_deref(), &model_id).await;
    let latency = start.elapsed().as_millis() as i64;
    (
        StatusCode::OK,
        Json(json!({
            "model": model_id,
            "valid": valid,
            "status_code": status_code,
            "message": message,
            "latency_ms": latency
        })),
    )
        .into_response()
}
pub async fn fetch_provider_models(
    State(pool): State<SharedState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl IntoResponse {
    let prow = sqlx::query_as::<_, (
        String, String, String, String, Option<String>, Option<String>, Option<i64>,
    )>(
        "SELECT id, name, type, api_key, base_url, proxy_id, timeout_secs FROM providers WHERE id = ?",
    )
    .bind(&id)
    .fetch_optional(&*pool)
    .await
    .ok()
    .flatten();
    let (_pid, pname, ptype, api_key, base_url, proxy_id, timeout_secs) = match prow {
        Some(r) => r,
        None => {
            return (
                StatusCode::NOT_FOUND,
                engine::errors::body("models_provider_not_found", "provider not found"),
            )
                .into_response();
        }
    };
    let api_key = match crypto::secrets::open_in("providers.api_key", &api_key) {
        Ok(k) => k,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                engine::errors::body("models_key_unreadable", format!("api_key unreadable: {e}")),
            )
                .into_response();
        }
    };
    let api_key = if api_key.is_empty() {
        let fallback = sqlx::query_as::<_, (String,)>(
            "SELECT api_key FROM provider_api_keys WHERE provider_id = ? \
             ORDER BY last_used_at IS NOT NULL, last_used_at, id LIMIT 1",
        )
        .bind(&id)
        .fetch_optional(&*pool)
        .await
        .ok()
        .flatten();
        match fallback {
            Some((sealed,)) => {
                match crypto::secrets::open_in("provider_api_keys.api_key", &sealed) {
                    Ok(k) => k,
                    Err(e) => {
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            engine::errors::body(
                                "models_key_unreadable",
                                format!("rotation key unreadable: {e}"),
                            ),
                        )
                            .into_response();
                    }
                }
            }
            None => String::new(),
        }
    } else {
        api_key
    };
    let base_url = match base_url.as_deref() {
        Some(u) => match engine::upstream::validate_upstream_url_for_fetch(u).await {
            Ok(c) => Some(c),
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    engine::errors::body("models_invalid", e),
                )
                    .into_response();
            }
        },
        None => None,
    };
    let egress: Option<engine::egress::EgressProxy> = match proxy_id {
        Some(pid) => {
            let proxy = sqlx::query_as::<_, (String, String, Option<String>)>(
                "SELECT url, kind, relay_token_sealed FROM proxies WHERE id = ?",
            )
            .bind(&pid)
            .fetch_optional(&*pool)
            .await;
            match proxy {
                Ok(Some((url, kind, sealed))) => {
                    let kind = engine::egress::ProxyKind::parse(&kind);
                    let relay_token = match sealed
                        .as_deref()
                        .map(|s| crypto::secrets::open_in("proxies.relay_token_sealed", s))
                        .transpose()
                    {
                        Ok(token) => token,
                        Err(_) => {
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                engine::errors::body(
                                    "proxy_token_unreadable",
                                    "relay token unreadable",
                                ),
                            )
                                .into_response();
                        }
                    };
                    Some(engine::egress::EgressProxy {
                        id: pid,
                        name: String::new(),
                        url,
                        kind,
                        relay_token: kind.is_relay().then_some(relay_token).flatten(),
                    })
                }
                Ok(None) => None,
                Err(_) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        engine::errors::body("proxy_unavailable", "egress proxy unavailable"),
                    )
                        .into_response();
                }
            }
        }
        None => None,
    };
    let fetch_timeout = timeout_secs
        .filter(|t| *t > 0)
        .map(|t| t.clamp(10, 300) as u64)
        .unwrap_or(30);
    let ptype = if matches!(ptype.as_str(), "anthropic" | "antigravity") {
        ptype
    } else if crate::transport::api::validation::detect_anthropic(base_url.as_deref(), &api_key) {
        "anthropic".to_string()
    } else if crate::transport::api::validation::detect_antigravity(base_url.as_deref()) {
        "antigravity".to_string()
    } else {
        ptype
    };
    let fetched: Vec<(String, Option<String>, Option<i64>)> = match ptype.as_str() {
        "anthropic" => {
            let url = base_url
                .as_deref()
                .map(engine::upstream::canonical_base_url)
                .unwrap_or_else(|| "https://api.anthropic.com/v1".to_string());
            match fetch_models_via_transport(
                &format!("{url}/models"),
                &api_key,
                true,
                egress.as_ref(),
                fetch_timeout,
            )
            .await
            {
                Ok(list) => list,
                Err(e) => {
                    return (
                        StatusCode::OK,
                        Json(json!({
                            "provider": pname,
                            "error": e,
                            "models": []
                        })),
                    )
                        .into_response();
                }
            }
        }
        _ => {
            let url = base_url
                .as_deref()
                .map(engine::upstream::canonical_base_url)
                .unwrap_or_else(|| "https://api.openai.com/v1".to_string());
            match fetch_models_via_transport(
                &format!("{url}/models"),
                &api_key,
                false,
                egress.as_ref(),
                fetch_timeout,
            )
            .await
            {
                Ok(list) => list,
                Err(e) => {
                    return (
                        StatusCode::OK,
                        Json(json!({
                            "provider": pname,
                            "error": e,
                            "models": []
                        })),
                    )
                        .into_response();
                }
            }
        }
    };
    if fetched.is_empty() {
        return (
            StatusCode::OK,
            Json(json!({
                "provider": pname,
                "count": 0,
                "models": [],
                "message": "No models found from upstream"
            })),
        )
            .into_response();
    }
    for (mid, display, ctx_len) in &fetched {
        let _ = sqlx::query(
            "INSERT INTO provider_models (id, provider_id, model_id, display_name, context_length) VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT(provider_id, model_id) DO UPDATE SET display_name = excluded.display_name, \
                context_length = excluded.context_length, fetched_at = CURRENT_TIMESTAMP \
             WHERE provider_models.clone_of IS NULL"
        ).bind(engine::domain::ids::new_id()).bind(&id).bind(mid).bind(display).bind(*ctx_len).execute(&*pool).await;
    }
    {
        let ids: Vec<&str> = fetched.iter().map(|(m, _, _)| m.as_str()).collect();
        let placeholders = std::iter::repeat_n("?", ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "DELETE FROM provider_models WHERE provider_id = ? AND model_id NOT IN ({placeholders}) \
             AND source = 'fetch' AND alias IS NULL AND system_prompt IS NULL AND \
             response_footer IS NULL AND modality IS NULL AND enabled = 1 AND clone_of IS NULL"
        );
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&id);
        for mid in ids {
            q = q.bind(mid);
        }
        let _ = q.execute(&*pool).await;
    }
    let count =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM provider_models WHERE provider_id = ?")
            .bind(&id)
            .fetch_one(&*pool)
            .await
            .unwrap_or(0);
    (
        StatusCode::OK,
        Json(json!({
            "provider": pname,
            "count": count,
            "message": format!("Fetched {} models from {}", count, pname)
        })),
    )
        .into_response()
}
pub async fn list_provider_models(
    State(pool): State<SharedState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl IntoResponse {
    let rows = sqlx::query_as::<_, ProviderModelRow>(
        "SELECT id, provider_id, model_id, display_name, is_valid, latency_ms, error_message, \
                tested_at, fetched_at, alias, system_prompt, response_footer, clone_of, modality, enabled, \
                context_length \
         FROM provider_models WHERE provider_id = ? ORDER BY model_id",
    )
    .bind(&id)
    .fetch_all(&*pool)
    .await
    .unwrap_or_default();
    Json(json!({ "data": rows }))
}
#[derive(Debug, Deserialize)]
pub struct BulkModelAction {
    pub action: String,
}
pub async fn bulk_provider_models(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(body): Json<BulkModelAction>,
) -> impl IntoResponse {
    let (kind, set_clause, where_extra) = match body.action.as_str() {
        "enable_all" => ("update", "1", "1=1"),
        "disable_all" => ("update", "0", "1=1"),
        "enable_failed" => ("update", "1", "is_valid = 0"),
        "disable_failed" => ("update", "0", "is_valid = 0"),
        "enable_untested" => ("update", "1", "is_valid IS NULL"),
        "disable_untested" => ("update", "0", "is_valid IS NULL"),
        "delete_all" => ("delete", "", "1=1"),
        "delete_failed" => ("delete", "", "is_valid = 0"),
        "delete_untested" => ("delete", "", "is_valid IS NULL"),
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body(
                    "models_bulk_action_invalid",
                    "action must be enable_all, disable_all, enable_failed, disable_failed, enable_untested, disable_untested, delete_all, delete_failed, or delete_untested",
                ),
            )
                .into_response();
        }
    };
    let sql = if kind == "delete" {
        format!("DELETE FROM provider_models WHERE provider_id = ? AND {where_extra}")
    } else {
        format!(
            "UPDATE provider_models SET enabled = {set_clause} WHERE provider_id = ? AND {where_extra}"
        )
    };
    if kind == "delete" {
        let source_sql = format!(
            "SELECT model_id FROM provider_models \
             WHERE provider_id = ? AND clone_of IS NULL AND {where_extra}"
        );
        let sources = sqlx::query_as::<_, (String,)>(sqlx::AssertSqlSafe(source_sql))
            .bind(&id)
            .fetch_all(&*state.pool)
            .await;
        let sources = match sources {
            Ok(rows) => rows,
            Err(e) => return crate::transport::api::internal_error("models", e),
        };
        for (mid,) in sources {
            if let Err(e) =
                crate::transport::api::delete_clone_children(&state.pool, &id, &mid).await
            {
                return crate::transport::api::internal_error("models", e);
            }
        }
    }
    match sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&id)
        .execute(&*state.pool)
        .await
    {
        Ok(r) => {
            if r.rows_affected() > 0 {
                if let Err(e) = state.engine.refresh_cache().await {
                    tracing::warn!("routing cache refresh failed after bulk model action: {e}");
                }
                engine::domain::events::publish_board("models");
            }
            (
                StatusCode::OK,
                Json(json!({ "updated": r.rows_affected() })),
            )
                .into_response()
        }
        Err(e) => crate::transport::api::internal_error("models", e),
    }
}
pub async fn test_provider_model(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path((provider_id, model_id)): axum::extract::Path<(String, String)>,
) -> impl IntoResponse {
    let pool = state.pool.clone();
    let prow = sqlx::query_as::<_, (String, String, String, String, Option<String>)>(
        "SELECT id, name, type, api_key, base_url FROM providers WHERE id = ?",
    )
    .bind(&provider_id)
    .fetch_optional(&*pool)
    .await
    .ok()
    .flatten();
    let (_pid, pname, ptype, api_key, base_url) = match prow {
        Some(r) => r,
        None => {
            return (
                StatusCode::NOT_FOUND,
                engine::errors::body("models_provider_not_found", "provider not found"),
            )
                .into_response();
        }
    };
    let api_key = match crypto::secrets::open_in("providers.api_key", &api_key) {
        Ok(k) => k,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                engine::errors::body("models_key_unreadable", format!("api_key unreadable: {e}")),
            )
                .into_response();
        }
    };
    let api_key = if api_key.is_empty() {
        let fallback = sqlx::query_as::<_, (String,)>(
            "SELECT api_key FROM provider_api_keys WHERE provider_id = ? \
             ORDER BY last_used_at IS NOT NULL, last_used_at, id LIMIT 1",
        )
        .bind(&provider_id)
        .fetch_optional(&*pool)
        .await
        .ok()
        .flatten();
        match fallback {
            Some((sealed,)) => {
                match crypto::secrets::open_in("provider_api_keys.api_key", &sealed) {
                    Ok(k) => k,
                    Err(e) => {
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            engine::errors::body(
                                "models_key_unreadable",
                                format!("rotation key unreadable: {e}"),
                            ),
                        )
                            .into_response();
                    }
                }
            }
            None => String::new(),
        }
    } else {
        api_key
    };
    let base_url = match base_url.as_deref() {
        Some(u) => match engine::upstream::validate_upstream_url_for_fetch(u).await {
            Ok(c) => Some(c),
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    engine::errors::body("models_invalid", e),
                )
                    .into_response();
            }
        },
        None => None,
    };
    let mrow = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT id, clone_of FROM provider_models WHERE provider_id = ? AND model_id = ?",
    )
    .bind(&provider_id)
    .bind(&model_id)
    .fetch_optional(&*pool)
    .await
    .ok()
    .flatten();
    let (mid, probe_model) = match mrow {
        Some((mid, clone_of)) => {
            let probe = clone_of
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| model_id.clone());
            (mid, probe)
        }
        None => {
            return (
                StatusCode::NOT_FOUND,
                engine::errors::body(
                    "models_model_not_found",
                    "model not found for this provider",
                ),
            )
                .into_response();
        }
    };
    let start = std::time::Instant::now();
    let (valid, status_code, message) =
        probe_model_endpoint(&ptype, &api_key, base_url.as_deref(), &probe_model).await;
    let latency = start.elapsed().as_millis() as i64;
    let auto_disable = !valid && matches!(status_code, 400 | 403 | 404);
    let _ = sqlx::query(
        "UPDATE provider_models SET is_valid = ?, latency_ms = ?, error_message = ?, tested_at = ?, \
         enabled = CASE WHEN ? THEN 0 ELSE enabled END WHERE id = ?",
    )
    .bind(valid).bind(latency).bind(&message).bind(engine::domain::time::now_wib())
    .bind(auto_disable).bind(mid).execute(&*pool).await;
    if auto_disable {
        tracing::info!("Model '{model_id}' (provider {pname}) auto-disabled after test: {message}");
        if let Err(e) = state.engine.refresh_cache().await {
            tracing::warn!("routing cache refresh failed after auto-disable: {e}");
        }
    }
    engine::domain::events::publish_board("models");
    (
        StatusCode::OK,
        Json(json!({
            "provider": pname,
            "model": model_id,
            "probe_model": probe_model,
            "valid": valid,
            "status_code": status_code,
            "message": message,
            "latency_ms": latency,
            "auto_disabled": auto_disable
        })),
    )
        .into_response()
}
