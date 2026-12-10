use super::Clearable;
use super::errors::ApiError;
use super::keys::{clearable_i64, clearable_string};
use super::refresh_routing;
use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};
use engine::SharedState;
use engine::upstream::{
    HeaderPair, parse_custom_headers, serialize_custom_headers, validate_and_canonicalize_base_url,
    validate_custom_headers,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
#[derive(Debug, Serialize, Deserialize)]
pub struct ProviderInput {
    pub name: String,
    pub provider_type: String,
    pub api_key: String,
    pub base_url: Option<String>,
    pub priority_weight: Option<i64>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub response_footer: Option<String>,
    #[serde(default)]
    pub rpm: Option<i64>,
    #[serde(default)]
    pub timeout_secs: Option<i64>,
    #[serde(default)]
    pub custom_headers: Option<Vec<HeaderPair>>,
}
#[derive(Debug, sqlx::FromRow)]
pub struct ProviderRow {
    pub id: String,
    pub name: String,
    pub provider_type: String,
    #[sqlx(default)]
    pub api_key: String,
    pub base_url: Option<String>,
    pub priority_weight: i64,
    pub is_active: bool,
    pub is_valid: Option<bool>,
    pub validated_at: Option<String>,
    pub created_at: String,
    pub proxy_id: Option<String>,
    pub system_prompt: Option<String>,
    pub response_footer: Option<String>,
    pub rpm: Option<i64>,
    pub timeout_secs: Option<i64>,
    pub custom_headers: Option<String>,
}
pub fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let head = chars.iter().take(10).collect::<String>();
    format!("{head}******")
}
fn mask_sealed(ctx: &str, sealed: &str) -> String {
    match crypto::secrets::open_in(ctx, sealed) {
        Ok(k) if k.is_empty() => String::new(),
        Ok(k) => mask_key(&k),
        Err(_) => "unreadable".to_string(),
    }
}
pub async fn list_providers(State(pool): State<SharedState>) -> impl IntoResponse {
    let rows = sqlx::query_as::<_, ProviderRow>(
        "SELECT id, name, type as provider_type, api_key, base_url, priority_weight, is_active, is_valid, validated_at, created_at, proxy_id, system_prompt, response_footer, rpm, timeout_secs, custom_headers FROM providers ORDER BY id"
    ).fetch_all(&*pool).await.unwrap_or_default();
    let mut key_rows: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
    if !rows.is_empty() {
        let all_keys = sqlx::query_as::<_, (String, String, String, Option<String>, Option<i64>, i64)>(
            "SELECT provider_id, id, api_key, label, last_used_at, is_active FROM provider_api_keys \
             ORDER BY provider_id, last_used_at IS NOT NULL, last_used_at, id",
        )
        .fetch_all(&*pool)
        .await
        .unwrap_or_default();
        for (pid, id, key, label, last_used, is_active) in all_keys {
            key_rows.entry(pid).or_default().push(json!({
                "id": id,
                "api_key_masked": mask_sealed("provider_api_keys.api_key", &key),
                "label": label,
                "last_used_at": last_used,
                "is_active": is_active == 1,
                "is_primary": false,
            }));
        }
    }
    let data: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|r| {
            let headers = parse_custom_headers(r.custom_headers.as_deref());
            let primary_masked = mask_sealed("providers.api_key", &r.api_key);
            let mut keys: Vec<serde_json::Value> = Vec::new();
            if !primary_masked.is_empty() {
                keys.push(json!({
                    "id": serde_json::Value::Null,
                    "api_key_masked": primary_masked,
                    "label": "primary",
                    "last_used_at": serde_json::Value::Null,
                    "is_primary": true,
                }));
            }
            keys.extend(key_rows.remove(&r.id).unwrap_or_default());
            json!({
                "id": r.id,
                "name": r.name,
                "provider_type": r.provider_type,
                "base_url": r.base_url,
                "priority_weight": r.priority_weight,
                "is_active": r.is_active,
                "is_valid": r.is_valid,
                "validated_at": r.validated_at,
                "created_at": r.created_at,
                "proxy_id": r.proxy_id,
                "system_prompt": r.system_prompt,
                "response_footer": r.response_footer,
                "rpm": r.rpm,
                "timeout_secs": r.timeout_secs,
                "custom_headers": headers
                    .into_iter()
                    .map(|(name, value)| json!({ "name": name, "value": value }))
                    .collect::<Vec<_>>(),
                "api_keys": keys,
            })
        })
        .collect();
    let count = data.len();
    Json(json!({
        "data": data,
        "meta": { "count": count }
    }))
}
pub async fn provider_breaker_status(
    State(state): State<providers::proxy::AppState>,
) -> impl IntoResponse {
    let rows = state.engine.breaker_status_for_all().await;
    let map: HashMap<String, serde_json::Value> = rows
        .into_iter()
        .map(|(id, state_str, remain)| {
            (id, json!({ "state": state_str, "remaining_secs": remain }))
        })
        .collect();
    Json(json!({ "data": map, "meta": { "count": map.len() } }))
}
pub async fn delete_provider(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl IntoResponse {
    let stored_type =
        match sqlx::query_scalar::<_, String>("SELECT type FROM providers WHERE id = ?")
            .bind(&id)
            .fetch_optional(&*state.pool)
            .await
        {
            Ok(Some(t)) => t,
            Ok(None) => {
                return ApiError::not_found("provider_not_found", "no provider with that id")
                    .into_response();
            }
            Err(e) => return crate::transport::api::internal_error("providers", e),
        };
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM providers WHERE id = ?")
        .bind(&id)
        .fetch_optional(&*state.pool)
        .await
        .ok()
        .flatten();
    let result = sqlx::query("DELETE FROM providers WHERE id = ?")
        .bind(&id)
        .execute(&*state.pool)
        .await;
    match result {
        Ok(r) if r.rows_affected() > 0 => {
            refresh_routing(&state, "provider delete").await;
            engine::domain::events::publish_board("providers");
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_PROVIDER,
                    "provider_deleted",
                    store::logs::OUT_ALLOW,
                    format!(
                        "Deleted provider '{}'",
                        name.as_deref().unwrap_or("(unknown)")
                    ),
                )
                .detail("provider_id", json!(id))
                .detail("name", json!(name))
                .detail("provider_type", json!(stored_type)),
            );
            (StatusCode::OK, Json(json!({ "deleted": true }))).into_response()
        }
        _ => ApiError::not_found("provider_not_found", "no provider with that id").into_response(),
    }
}
pub async fn export_providers(State(pool): State<SharedState>) -> impl IntoResponse {
    let rows = sqlx::query_as::<_, ProviderRow>(
        "SELECT id, name, type as provider_type, base_url, priority_weight, is_active, is_valid, validated_at, created_at, proxy_id, system_prompt, response_footer, rpm, timeout_secs, custom_headers FROM providers ORDER BY id"
    ).fetch_all(&*pool).await.unwrap_or_default();
    let data: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|r| {
            let headers: Vec<serde_json::Value> = parse_custom_headers(r.custom_headers.as_deref())
                .into_iter()
                .map(|(name, value)| json!({ "name": name, "value": value }))
                .collect();
            json!({
                "name": r.name,
                "provider_type": r.provider_type,
                "base_url": r.base_url,
                "priority_weight": r.priority_weight,
                "is_active": r.is_active,
                "system_prompt": r.system_prompt,
                "response_footer": r.response_footer,
                "rpm": r.rpm,
                "timeout_secs": r.timeout_secs,
                "custom_headers": headers,
            })
        })
        .collect();
    Json(json!({ "version": 1, "data": data }))
}
pub async fn import_providers(
    State(state): State<providers::proxy::AppState>,
    Json(payload): Json<serde_json::Value>,
) -> impl IntoResponse {
    let pool = state.pool.clone();
    let entries = payload["data"].as_array().cloned().unwrap_or_default();
    if entries.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("provider_import_empty", "no providers in payload"),
        )
            .into_response();
    }
    let mut created = 0i64;
    let mut skipped: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    for e in entries {
        let name = e["name"].as_str().unwrap_or("").trim().to_string();
        if name.is_empty() {
            failed.push("(missing name)".to_string());
            continue;
        }
        let exists = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM providers WHERE name = ?")
            .bind(&name)
            .fetch_one(&*pool)
            .await
            .unwrap_or(0);
        if exists > 0 {
            skipped.push(name);
            continue;
        }
        let api_key = "";
        let sealed_key = match crypto::secrets::seal_in("providers.api_key", api_key) {
            Ok(k) => k,
            Err(err) => {
                failed.push(format!("{name}: seal failed ({err})"));
                continue;
            }
        };
        let ptype = resolved_type(
            e["provider_type"].as_str().unwrap_or("auto"),
            "",
            e["base_url"].as_str(),
        );
        let base_url = match e["base_url"].as_str() {
            Some(u) if !u.trim().is_empty() => match validate_and_canonicalize_base_url(u) {
                Ok(c) => Some(c),
                Err(err) => {
                    failed.push(format!("{name}: {err}"));
                    continue;
                }
            },
            _ => None,
        };
        let headers_json = e["custom_headers"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|h| {
                        Some(HeaderPair {
                            name: h["name"].as_str()?.to_string(),
                            value: h["value"].as_str().unwrap_or("").to_string(),
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .and_then(|pairs| validate_custom_headers(&pairs).ok())
            .and_then(|clean| serialize_custom_headers(&clean));
        let res = sqlx::query(
            "INSERT INTO providers (id, name, type, api_key, base_url, priority_weight, created_at, system_prompt, response_footer, rpm, timeout_secs, custom_headers) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        )
        .bind(engine::domain::ids::new_id())
        .bind(&name)
        .bind(&ptype)
        .bind(&sealed_key)
        .bind(&base_url)
        .bind(e["priority_weight"].as_i64().unwrap_or(1))
        .bind(engine::domain::time::now_wib())
        .bind(e["system_prompt"].as_str().filter(|s| !s.trim().is_empty()))
        .bind(e["response_footer"].as_str().filter(|s| !s.trim().is_empty()))
        .bind(e["rpm"].as_i64())
        .bind(e["timeout_secs"].as_i64())
        .bind(&headers_json)
        .execute(&*pool)
        .await;
        match res {
            Ok(_) => created += 1,
            Err(err) => failed.push(format!("{name}: {err}")),
        }
    }
    if created > 0 {
        refresh_routing(&state, "provider import").await;
        engine::domain::events::publish_board("providers");
    }
    (
        StatusCode::OK,
        Json(json!({
            "created": created,
            "skipped": skipped,
            "failed": failed,
        })),
    )
        .into_response()
}
enum Bind {
    Text(String),
    Int(i64),
    Bool(bool),
    Null,
}
#[derive(Debug, Deserialize)]
pub struct ProviderUpdate {
    pub name: Option<String>,
    pub provider_type: Option<String>,
    pub api_key: Option<String>,
    #[serde(default, deserialize_with = "clearable_string")]
    pub base_url: Option<Clearable<String>>,
    pub priority_weight: Option<i64>,
    pub is_active: Option<bool>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub response_footer: Option<String>,
    #[serde(default, deserialize_with = "clearable_i64")]
    pub rpm: Option<Clearable<i64>>,
    #[serde(default, deserialize_with = "clearable_i64")]
    pub timeout_secs: Option<Clearable<i64>>,
    #[serde(default)]
    pub custom_headers: Option<Vec<HeaderPair>>,
}
pub async fn update_provider(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(input): Json<ProviderUpdate>,
) -> impl IntoResponse {
    let pool = state.pool.clone();
    let _stored_type =
        match sqlx::query_scalar::<_, String>("SELECT type FROM providers WHERE id = ?")
            .bind(&id)
            .fetch_optional(&*pool)
            .await
        {
            Ok(Some(t)) => t,
            Ok(None) => {
                return (
                    StatusCode::NOT_FOUND,
                    engine::errors::body("provider_not_found", "provider not found"),
                )
                    .into_response();
            }
            Err(e) => return crate::transport::api::internal_error("providers", e),
        };
    let mut sets: Vec<(&'static str, Bind)> = Vec::new();
    if let Some(v) = &input.name {
        sets.push(("name = ?", Bind::Text(v.clone())));
    }
    if let Some(v) = &input.provider_type {
        let resolved = resolved_type(
            v,
            input.api_key.as_deref().unwrap_or(""),
            Clearable::resolve(input.base_url.clone())
                .flatten()
                .as_deref(),
        );
        sets.push(("type = ?", Bind::Text(resolved)));
    }
    if let Some(v) = &input.api_key {
        match crypto::secrets::seal_in("providers.api_key", v) {
            Ok(sealed) => sets.push(("api_key = ?", Bind::Text(sealed))),
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    engine::errors::body(
                        "provider_seal_failed",
                        format!("failed to seal api_key: {e}"),
                    ),
                )
                    .into_response();
            }
        }
    }
    if let Some(v) = Clearable::resolve(input.base_url.clone()) {
        match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(u) => match validate_and_canonicalize_base_url(u) {
                Ok(c) => sets.push(("base_url = ?", Bind::Text(c))),
                Err(e) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        engine::errors::body("provider_invalid", e),
                    )
                        .into_response();
                }
            },
            None => sets.push(("base_url = ?", Bind::Null)),
        }
    }
    if let Some(v) = input.priority_weight {
        sets.push(("priority_weight = ?", Bind::Int(v)));
    }
    if let Some(v) = input.is_active {
        sets.push(("is_active = ?", Bind::Bool(v)));
    }
    if let Some(v) = &input.system_prompt {
        let trimmed = v.trim();
        sets.push(("system_prompt = ?", Bind::Text(trimmed.to_string())));
    }
    if let Some(v) = &input.response_footer {
        let trimmed = v.trim();
        sets.push((
            "response_footer = ?",
            if trimmed.is_empty() {
                Bind::Null
            } else {
                Bind::Text(trimmed.to_string())
            },
        ));
    }
    if let Some(v) = Clearable::resolve(input.rpm) {
        if let Some(n) = v {
            if n < 0 {
                return (
                    StatusCode::BAD_REQUEST,
                    engine::errors::body("provider_rpm_negative", "rpm cannot be negative"),
                )
                    .into_response();
            }
            sets.push(("rpm = ?", Bind::Int(n)));
        } else {
            sets.push(("rpm = ?", Bind::Null));
        }
    }
    if let Some(v) = Clearable::resolve(input.timeout_secs) {
        if let Some(n) = v {
            if n < 0 {
                return (
                    StatusCode::BAD_REQUEST,
                    engine::errors::body(
                        "provider_timeout_negative",
                        "timeout_secs cannot be negative",
                    ),
                )
                    .into_response();
            }
            sets.push(("timeout_secs = ?", Bind::Int(n)));
        } else {
            sets.push(("timeout_secs = ?", Bind::Null));
        }
    }
    if let Some(v) = &input.custom_headers {
        match validate_custom_headers(v) {
            Ok(clean) => match serialize_custom_headers(&clean) {
                Some(json) => sets.push(("custom_headers = ?", Bind::Text(json))),
                None => sets.push(("custom_headers = ?", Bind::Null)),
            },
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    engine::errors::body("provider_invalid", e),
                )
                    .into_response();
            }
        }
    }
    if sets.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("provider_nothing_to_update", "no fields to update"),
        )
            .into_response();
    }
    let clauses: Vec<&str> = sets.iter().map(|(c, _)| *c).collect();
    let sql = format!("UPDATE providers SET {} WHERE id = ?", clauses.join(", "));
    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
    for (_, bind) in sets {
        query = match bind {
            Bind::Text(v) => query.bind(v),
            Bind::Int(v) => query.bind(v),
            Bind::Bool(v) => query.bind(v),
            Bind::Null => query.bind(Option::<String>::None),
        };
    }
    let result = query.bind(&id).execute(&*pool).await;
    match result {
        Ok(r) => {
            refresh_routing(&state, "provider update").await;
            engine::domain::events::publish_board("providers");
            (
                StatusCode::OK,
                Json(json!({ "updated": r.rows_affected() > 0 })),
            )
                .into_response()
        }
        Err(e) => crate::transport::api::internal_error("providers", e),
    }
}
pub fn resolved_type(requested: &str, api_key: &str, base_url: Option<&str>) -> String {
    let requested = requested.trim().to_lowercase();
    if !requested.is_empty() && requested != "auto" {
        return requested;
    }
    if crate::transport::api::validation::detect_anthropic(base_url, api_key) {
        "anthropic".into()
    } else if crate::transport::api::validation::detect_antigravity(base_url) {
        "antigravity".into()
    } else {
        "openai".into()
    }
}
pub async fn create_provider_handler(
    State(state): State<providers::proxy::AppState>,
    Json(input): Json<ProviderInput>,
) -> impl IntoResponse {
    let pool = state.pool.clone();
    let name = input.name.trim().to_string();
    let api_key = input.api_key.trim().to_string();
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("provider_name_required", "name is required"),
        )
            .into_response();
    }
    let base_url = match input
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        Some(u) => match validate_and_canonicalize_base_url(u) {
            Ok(c) => Some(c),
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    engine::errors::body("provider_invalid", e),
                )
                    .into_response();
            }
        },
        None => None,
    };
    let sealed_key = match crypto::secrets::seal_in("providers.api_key", &api_key) {
        Ok(k) => k,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                engine::errors::body(
                    "provider_seal_failed",
                    format!("failed to seal api_key: {e}"),
                ),
            )
                .into_response();
        }
    };
    let headers_json = match &input.custom_headers {
        Some(pairs) => match validate_custom_headers(pairs) {
            Ok(clean) => serialize_custom_headers(&clean),
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    engine::errors::body("provider_invalid", e),
                )
                    .into_response();
            }
        },
        None => None,
    };
    let prompt = input
        .system_prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let footer = input
        .response_footer
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let result = sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, base_url, priority_weight, created_at, system_prompt, response_footer, rpm, timeout_secs, custom_headers) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
    )
    .bind(engine::domain::ids::new_id())
    .bind(&name)
    .bind(resolved_type(&input.provider_type, &api_key, base_url.as_deref()))
    .bind(&sealed_key)
    .bind(&base_url)
    .bind(input.priority_weight.unwrap_or(1))
    .bind(engine::domain::time::now_wib())
    .bind(&prompt)
    .bind(&footer)
    .bind(input.rpm)
    .bind(input.timeout_secs)
    .bind(&headers_json)
    .execute(&*pool)
    .await;
    match result {
        Ok(r) => {
            refresh_routing(&state, "provider create").await;
            engine::domain::events::publish_board("providers");
            (StatusCode::CREATED, Json(json!({ "id": r.last_insert_rowid(), "api_key_masked": mask_key(&api_key), "base_url": base_url }))).into_response()
        }
        Err(e) if e.to_string().contains("UNIQUE") => (
            StatusCode::CONFLICT,
            engine::errors::body(
                "provider_name_taken",
                format!("a provider named '{name}' already exists"),
            ),
        )
            .into_response(),
        Err(e) => crate::transport::api::internal_error("providers", e),
    }
}
pub async fn add_provider_key(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(input): Json<RotationKeyInput>,
) -> impl IntoResponse {
    let mut keys: Vec<String> = Vec::new();
    if !input.keys.is_empty() {
        for k in &input.keys {
            let t = k.trim().to_string();
            if !t.is_empty() {
                keys.push(t);
            }
        }
    } else {
        let t = input.api_key.trim().to_string();
        if !t.is_empty() {
            keys.push(t);
        }
    }
    if keys.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("provider_api_key_required", "api_key is required"),
        )
            .into_response();
    }
    let exists = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM providers WHERE id = ?")
        .bind(&id)
        .fetch_one(&*state.pool)
        .await
        .unwrap_or(0);
    if exists == 0 {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("provider_not_found", "provider not found"),
        )
            .into_response();
    }
    let label = input
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut added = 0i64;
    let mut masks: Vec<String> = Vec::new();
    for key in &keys {
        let sealed = match crypto::secrets::seal_in("provider_api_keys.api_key", key) {
            Ok(s) => s,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    engine::errors::body(
                        "provider_seal_failed",
                        format!("failed to seal api_key: {e}"),
                    ),
                )
                    .into_response();
            }
        };
        let res = sqlx::query(
            "INSERT OR IGNORE INTO provider_api_keys (id, provider_id, api_key, label) VALUES (?, ?, ?, ?)",
        )
        .bind(engine::domain::ids::new_id())
        .bind(&id)
        .bind(&sealed)
        .bind(label)
        .execute(&*state.pool)
        .await;
        match res {
            Ok(r) => {
                added += r.rows_affected() as i64;
                masks.push(mask_key(key));
            }
            Err(e) => return crate::transport::api::internal_error("providers", e),
        }
    }
    refresh_routing(&state, "provider key add").await;
    engine::domain::events::publish_board("providers");
    store::logs::audit(
        store::logs::SecurityEvent::new(
            store::logs::SEV_NOTICE,
            store::logs::CAT_PROVIDER,
            "provider_key_added",
            store::logs::OUT_ALLOW,
            format!("Added {added} rotation key(s) to provider #{id}"),
        )
        .detail("provider_id", json!(id))
        .detail("count", json!(added))
        .detail("api_key_masked", json!(masks)),
    );
    (
        StatusCode::CREATED,
        Json(json!({
            "added": added,
            "keys": masks,
            "api_key_masked": masks.first().cloned(),
        })),
    )
        .into_response()
}
pub async fn delete_provider_key(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path((id, key_id)): axum::extract::Path<(String, String)>,
) -> impl IntoResponse {
    let res = sqlx::query("DELETE FROM provider_api_keys WHERE id = ? AND provider_id = ?")
        .bind(&key_id)
        .bind(&id)
        .execute(&*state.pool)
        .await;
    match res {
        Ok(r) if r.rows_affected() > 0 => {
            refresh_routing(&state, "provider key delete").await;
            engine::domain::events::publish_board("providers");
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_PROVIDER,
                    "provider_key_deleted",
                    store::logs::OUT_ALLOW,
                    format!("Deleted rotation key #{key_id} from provider #{id}"),
                )
                .detail("provider_id", json!(id))
                .detail("key_id", json!(key_id)),
            );
            (StatusCode::OK, Json(json!({ "deleted": true }))).into_response()
        }
        Ok(_) => (
            StatusCode::NOT_FOUND,
            engine::errors::body("provider_key_not_found", "key not found"),
        )
            .into_response(),
        Err(e) => crate::transport::api::internal_error("providers", e),
    }
}
#[derive(Debug, Deserialize)]
pub struct UpdateRotationKeyInput {
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub is_active: Option<bool>,
}
pub async fn update_provider_key(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path((id, key_id)): axum::extract::Path<(String, String)>,
    Json(input): Json<UpdateRotationKeyInput>,
) -> impl IntoResponse {
    let mut sealed_new: Option<String> = None;
    if let Some(k) = &input.api_key {
        let k = k.trim();
        if k.is_empty() {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("provider_api_key_empty", "api_key cannot be empty"),
            )
                .into_response();
        }
        match crypto::secrets::seal_in("provider_api_keys.api_key", k) {
            Ok(s) => sealed_new = Some(s),
            Err(e) => return crate::transport::api::internal_error("providers", e),
        }
    }
    let mut sets: Vec<String> = Vec::new();
    if sealed_new.is_some() {
        sets.push("api_key = ?".to_string());
        sets.push("last_used_at = NULL".to_string());
    }
    if input.is_active.is_some() {
        sets.push("is_active = ?".to_string());
    }
    if sets.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("provider_nothing_to_update", "nothing to update"),
        )
            .into_response();
    }
    let sql = format!(
        "UPDATE provider_api_keys SET {} WHERE id = ? AND provider_id = ?",
        sets.join(", ")
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    if let Some(s) = &sealed_new {
        q = q.bind(s);
    }
    if let Some(a) = input.is_active {
        q = q.bind(i64::from(a));
    }
    let res = q.bind(&key_id).bind(&id).execute(&*state.pool).await;
    match res {
        Ok(r) if r.rows_affected() > 0 => {
            refresh_routing(&state, "provider key update").await;
            engine::domain::events::publish_board("providers");
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_PROVIDER,
                    "provider_key_updated",
                    store::logs::OUT_ALLOW,
                    format!("Updated rotation key #{key_id} on provider #{id}"),
                )
                .detail("provider_id", json!(id))
                .detail("key_id", json!(key_id)),
            );
            (StatusCode::OK, Json(json!({ "updated": true }))).into_response()
        }
        Ok(_) => (
            StatusCode::NOT_FOUND,
            engine::errors::body("provider_key_not_found", "key not found"),
        )
            .into_response(),
        Err(e) => crate::transport::api::internal_error("providers", e),
    }
}
#[derive(Debug, Deserialize)]
pub struct PrimaryKeyInput {
    pub api_key: String,
}
pub async fn update_provider_primary_key(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(input): Json<PrimaryKeyInput>,
) -> impl IntoResponse {
    let key = input.api_key.trim();
    if key.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("provider_api_key_empty", "api_key cannot be empty"),
        )
            .into_response();
    }
    let sealed = match crypto::secrets::seal_in("providers.api_key", key) {
        Ok(s) => s,
        Err(e) => return crate::transport::api::internal_error("providers", e),
    };
    let res = sqlx::query("UPDATE providers SET api_key = ? WHERE id = ?")
        .bind(&sealed)
        .bind(&id)
        .execute(&*state.pool)
        .await;
    match res {
        Ok(r) if r.rows_affected() > 0 => {
            refresh_routing(&state, "provider primary key update").await;
            engine::domain::events::publish_board("providers");
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_PROVIDER,
                    "provider_primary_key_updated",
                    store::logs::OUT_ALLOW,
                    format!("Replaced the primary key of provider #{id}"),
                )
                .detail("provider_id", json!(id))
                .detail("api_key_masked", json!(mask_key(key))),
            );
            (
                StatusCode::OK,
                Json(json!({ "updated": true, "api_key_masked": mask_key(key) })),
            )
                .into_response()
        }
        Ok(_) => (
            StatusCode::NOT_FOUND,
            engine::errors::body("provider_not_found", "provider not found"),
        )
            .into_response(),
        Err(e) => crate::transport::api::internal_error("providers", e),
    }
}
pub async fn clear_provider_primary_key(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl IntoResponse {
    let res = sqlx::query("UPDATE providers SET api_key = '' WHERE id = ?")
        .bind(&id)
        .execute(&*state.pool)
        .await;
    match res {
        Ok(r) if r.rows_affected() > 0 => {
            refresh_routing(&state, "provider primary key cleared").await;
            engine::domain::events::publish_board("providers");
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_PROVIDER,
                    "provider_primary_key_cleared",
                    store::logs::OUT_ALLOW,
                    format!("Cleared the primary key of provider #{id}"),
                )
                .detail("provider_id", json!(id)),
            );
            (StatusCode::OK, Json(json!({ "updated": true }))).into_response()
        }
        Ok(_) => (
            StatusCode::NOT_FOUND,
            engine::errors::body("provider_not_found", "provider not found"),
        )
            .into_response(),
        Err(e) => crate::transport::api::internal_error("providers", e),
    }
}
#[derive(Debug, Deserialize)]
pub struct RotationKeyInput {
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub keys: Vec<String>,
    #[serde(default)]
    pub label: Option<String>,
}
