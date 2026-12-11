use super::refresh_routing;
use axum::{
    extract::{Json, Path, State},
    http::StatusCode,
    response::IntoResponse,
};
use engine::SharedState;
use providers::proxy::AppState;
use serde::{Deserialize, Serialize};
use serde_json::json;
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ProxyRow {
    pub id: String,
    pub name: String,
    pub url: String,
    pub is_active: bool,
    pub created_at: String,
    pub kind: String,
    pub provider_count: i64,
    pub is_valid: Option<bool>,
    pub validated_at: Option<String>,
    pub exit_ip: Option<String>,
    pub exit_country: Option<String>,
    pub latency_ms: Option<i64>,
    pub error_message: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct ProxyInput {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    pub is_active: Option<bool>,
    pub kind: Option<String>,
    #[serde(default)]
    pub relay_token: Option<String>,
}
fn parse_proxy_input(
    name: &str,
    url: &str,
    kind: Option<&str>,
) -> (String, String, Option<String>) {
    let name = name.trim().to_string();
    let url = url.trim().to_string();
    if name.is_empty() && url.is_empty() {
        return (String::new(), String::new(), kind.map(|k| k.to_string()));
    }
    let mut url = if url.is_empty() { name.clone() } else { url };
    const PROTOS: [&str; 5] = ["http", "https", "socks4", "socks5", "socks5h"];
    let proto = url.split(':').next().unwrap_or("").to_ascii_lowercase();
    if !url.contains("://") && !PROTOS.contains(&proto.as_str()) {
        url = format!("http://{url}");
    }
    let derived = name.is_empty() || name == url || (name.contains(':') && url.ends_with(&name));
    let label = if derived {
        let after_scheme = match url.split_once("://") {
            Some((_, rest)) => rest,
            None => match proto.as_str() {
                p if PROTOS.contains(&p) && url.starts_with(&format!("{p}:")) => {
                    &url[proto.len() + 1..]
                }
                _ => &url,
            },
        };
        let authority = after_scheme
            .split(['/', '?', '#'])
            .next()
            .unwrap_or(after_scheme);
        let host = authority.rsplit('@').next().unwrap_or(authority);
        if host.is_empty() {
            url.clone()
        } else {
            host.to_string()
        }
    } else {
        name
    };
    (label, url, kind.map(|k| k.to_string()))
}
impl ProxyInput {
    fn split(self) -> (String, String, Option<String>) {
        parse_proxy_input(&self.name, &self.url, self.kind.as_deref())
    }
}
#[derive(Debug, Deserialize)]
pub struct ProxyUpdate {
    pub name: Option<String>,
    pub url: Option<String>,
    pub is_active: Option<bool>,
    #[serde(default)]
    pub relay_token: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct AssignInput {
    pub provider_ids: Vec<String>,
    pub proxy_id: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct BulkDeleteInput {
    #[serde(default)]
    pub ids: Vec<String>,
    pub all: Option<bool>,
}
fn normalize_proxy_url(raw: &str, require_https: bool) -> Result<String, String> {
    let url = raw.trim();
    if url.is_empty() {
        return Err("url is required".into());
    }
    let canonical = if url.contains("://") {
        url.to_string()
    } else {
        let parts: Vec<&str> = url.split(':').collect();
        let proto = parts.first().copied().unwrap_or("").to_lowercase();
        let known_protos = ["http", "https", "socks4", "socks5", "socks5h"];
        if !known_protos.contains(&proto.as_str()) || parts.len() < 3 {
            return Err(
                "url must be 'scheme://host:port' or 'scheme:host:port[:user:pass]'".into(),
            );
        }
        match parts.len() {
            3 => format!("{}://{}:{}", proto, parts[1], parts[2]),
            5 => format!(
                "{}://{}:{}@{}:{}",
                proto, parts[3], parts[4], parts[1], parts[2]
            ),
            _ => {
                return Err(format!(
                    "url '{}' has an unexpected number of ':'-separated fields",
                    url
                ));
            }
        }
    };
    let lower = canonical.to_lowercase();
    let known = [
        "http://",
        "https://",
        "socks4://",
        "socks5://",
        "socks5h://",
    ];
    if !known.iter().any(|s| lower.starts_with(s)) {
        return Err(
            "url must start with http://, https://, socks4://, socks5:// or socks5h://".into(),
        );
    }
    if require_https && !lower.starts_with("https://") {
        return Err("a relay url must start with https://".into());
    }
    let rest = canonical.split("://").nth(1).unwrap_or("");
    let host_part = rest.split('@').next_back().unwrap_or(rest);
    let host = host_part.split(['/', '?', '#']).next().unwrap_or("");
    let host = host
        .split(':')
        .next()
        .unwrap_or("")
        .trim_matches(|c| c == '[' || c == ']');
    if host.is_empty() {
        return Err(format!("url '{}' has no host", canonical));
    }
    if let Some(port_str) = host_part
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .split(':')
        .nth(1)
        && !port_str.is_empty()
        && !port_str.chars().all(|c| c.is_ascii_digit())
    {
        return Err(format!("url '{}' has an invalid port", canonical));
    }
    Ok(canonical)
}
pub fn validate_proxy_url(raw: &str) -> Result<String, String> {
    normalize_proxy_url(raw, false)
}
pub fn validate_proxy_kind(raw: Option<&str>) -> Result<&'static str, String> {
    match raw.map(str::trim).unwrap_or("forward") {
        "" | "forward" => Ok("forward"),
        "vercel" => Ok("vercel"),
        "cloudflare" => Ok("cloudflare"),
        "deno" => Ok("deno"),
        other => Err(format!(
            "unknown proxy kind '{other}' (expected forward, vercel, cloudflare or deno)"
        )),
    }
}
pub fn validate_relay_url(raw: &str) -> Result<String, String> {
    normalize_proxy_url(raw, true).map(|u| u.trim_end_matches('/').to_string())
}
pub async fn list_proxies(State(state): State<AppState>) -> impl IntoResponse {
    let pool = state.pool.clone();
    let rows = sqlx::query_as::<_, ProxyRow>(
        "SELECT p.id, p.name, p.url, p.is_active, p.created_at, p.kind, \
                (SELECT COUNT(*) FROM providers pr WHERE pr.proxy_id = p.id) AS provider_count, \
                p.is_valid, p.validated_at, p.exit_ip, p.exit_country, p.latency_ms, p.error_message \
         FROM proxies p ORDER BY CASE WHEN p.is_valid = 1 THEN 0 ELSE 1 END, p.id",
    )
    .fetch_all(&*pool)
    .await
    .unwrap_or_default();
    let count = rows.len();
    Json(json!({
        "data": rows,
        "meta": { "count": count }
    }))
}
pub async fn create_proxy(
    State(state): State<AppState>,
    Json(input): Json<ProxyInput>,
) -> impl IntoResponse {
    let is_active = input.is_active.unwrap_or(true);
    let relay_token = input.relay_token.clone();
    let (name, raw_url, kind) = input.split();
    if name.is_empty() || raw_url.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("proxy_name_url_required", "name and url are required"),
        )
            .into_response();
    }
    let kind = match validate_proxy_kind(kind.as_deref()) {
        Ok(k) => k,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("proxy_invalid", e),
            )
                .into_response();
        }
    };
    let url = if kind == "forward" {
        validate_proxy_url(&raw_url)
    } else {
        validate_relay_url(&raw_url)
    };
    let url = match url {
        Ok(u) => u,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("proxy_invalid", e),
            )
                .into_response();
        }
    };
    let relay_token = match prepare_relay_token(kind, relay_token.as_deref()) {
        Ok(token) => token,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("proxy_relay_token_required", e),
            )
                .into_response();
        }
    };
    let result =
        insert_proxy_row(&state, &name, &url, kind, is_active, relay_token.as_deref()).await;
    match result {
        Ok(id) => {
            engine::domain::events::publish_board("proxies");
            (StatusCode::CREATED, Json(json!({ "id": id }))).into_response()
        }
        Err(e) => {
            if e.to_string().contains("UNIQUE") {
                (
                    StatusCode::CONFLICT,
                    engine::errors::body(
                        "proxy_name_taken",
                        "a proxy with this name already exists",
                    ),
                )
                    .into_response()
            } else {
                crate::transport::api::internal_error("proxies", e)
            }
        }
    }
}
async fn insert_proxy_row(
    state: &AppState,
    name: &str,
    url: &str,
    kind: &str,
    is_active: bool,
    relay_token: Option<&str>,
) -> anyhow::Result<String> {
    let sealed_token = relay_token
        .map(|token| crypto::secrets::seal_in("proxies.relay_token_sealed", token))
        .transpose()
        .map_err(|_| anyhow::anyhow!("relay token encryption unavailable"))?;
    let id = engine::domain::ids::new_id();
    sqlx::query(
        "INSERT INTO proxies (id, name, url, kind, is_active, created_at, relay_token_sealed) VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(name)
    .bind(url)
    .bind(kind)
    .bind(is_active)
    .bind(engine::domain::time::now_wib())
    .bind(sealed_token)
    .execute(&*state.pool)
    .await?;
    refresh_routing(state, "proxy create").await;
    Ok(id)
}
pub async fn create_proxy_row(
    state: &AppState,
    name: &str,
    url: &str,
    kind: &str,
    relay_token: &str,
) -> anyhow::Result<String> {
    let token = prepare_relay_token(kind, Some(relay_token)).map_err(|e| anyhow::anyhow!("{e}"))?;
    insert_proxy_row(state, name, url, kind, true, token.as_deref()).await
}
fn prepare_relay_token(kind: &str, token: Option<&str>) -> Result<Option<String>, String> {
    if kind == "forward" {
        return Ok(None);
    }
    let token = token
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| "a relay shared token is required".to_string())?;
    Ok(Some(token.to_string()))
}
pub async fn update_proxy(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<ProxyUpdate>,
) -> impl IntoResponse {
    let pool = state.pool.clone();
    let kind = sqlx::query_scalar::<_, String>("SELECT kind FROM proxies WHERE id = ?")
        .bind(&id)
        .fetch_optional(&*pool)
        .await
        .ok()
        .flatten();
    let kind = match kind {
        Some(k) => k,
        None => {
            return (
                StatusCode::NOT_FOUND,
                engine::errors::body("proxy_not_found", "proxy not found"),
            )
                .into_response();
        }
    };
    let mut sets: Vec<String> = Vec::new();
    let mut bind_name: Option<String> = None;
    let mut bind_url: Option<String> = None;
    let mut bind_active: Option<bool> = None;
    let mut bind_relay_token: Option<String> = None;
    if let Some(token) = input.relay_token.as_deref() {
        if kind != "forward" && token.trim().is_empty() {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body(
                    "proxy_relay_token_required",
                    "relay shared token cannot be empty",
                ),
            )
                .into_response();
        }
        let sealed = if kind == "forward" {
            None
        } else {
            match crypto::secrets::seal_in("proxies.relay_token_sealed", token.trim()) {
                Ok(value) => Some(value),
                Err(_) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        engine::errors::body(
                            "proxy_token_unavailable",
                            "relay token encryption unavailable",
                        ),
                    )
                        .into_response();
                }
            }
        };
        sets.push("relay_token_sealed = ?".into());
        bind_relay_token = sealed;
    }
    if let Some(v) = &input.name {
        if v.trim().is_empty() {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("proxy_name_empty", "name cannot be empty"),
            )
                .into_response();
        }
        sets.push("name = ?".into());
        bind_name = Some(v.trim().to_string());
    }
    if let Some(v) = &input.url {
        let checked = if kind == "forward" {
            validate_proxy_url(v)
        } else {
            validate_relay_url(v)
        };
        match checked {
            Ok(u) => {
                sets.push("url = ?".into());
                bind_url = Some(u);
            }
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    engine::errors::body("proxy_invalid", e),
                )
                    .into_response();
            }
        }
    }
    if let Some(v) = input.is_active {
        sets.push("is_active = ?".into());
        bind_active = Some(v);
    }
    if sets.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("proxy_nothing_to_update", "no fields to update"),
        )
            .into_response();
    }
    let sql = format!("UPDATE proxies SET {} WHERE id = ?", sets.join(", "));
    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
    if input.relay_token.is_some() {
        query = query.bind(bind_relay_token);
    }
    if let Some(v) = bind_name {
        query = query.bind(v);
    }
    if let Some(v) = bind_url {
        query = query.bind(v);
    }
    if let Some(v) = bind_active {
        query = query.bind(v);
    }
    let result = query.bind(id).execute(&*pool).await;
    match result {
        Ok(r) => {
            refresh_routing(&state, "proxy update").await;
            engine::domain::events::publish_board("proxies");
            (
                StatusCode::OK,
                Json(json!({ "updated": r.rows_affected() > 0 })),
            )
                .into_response()
        }
        Err(e) => {
            if e.to_string().contains("UNIQUE") {
                (
                    StatusCode::CONFLICT,
                    engine::errors::body(
                        "proxy_name_taken",
                        "a proxy with this name already exists",
                    ),
                )
                    .into_response()
            } else {
                crate::transport::api::internal_error("proxies", e)
            }
        }
    }
}
pub async fn delete_proxy(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let pool = state.pool.clone();
    match sqlx::query("DELETE FROM proxies WHERE id = ?")
        .bind(&id)
        .execute(&*pool)
        .await
    {
        Ok(r) if r.rows_affected() > 0 => {
            let _ = sqlx::query("UPDATE providers SET proxy_id = NULL WHERE proxy_id = ?")
                .bind(id)
                .execute(&*pool)
                .await;
            refresh_routing(&state, "proxy delete").await;
            engine::domain::events::publish_board("proxies");
            (StatusCode::OK, Json(json!({ "deleted": true }))).into_response()
        }
        _ => (
            StatusCode::NOT_FOUND,
            engine::errors::body("proxy_not_found", "not found"),
        )
            .into_response(),
    }
}
pub async fn assign_providers(
    State(state): State<AppState>,
    Json(input): Json<AssignInput>,
) -> impl IntoResponse {
    let pool = state.pool.clone();
    if input.provider_ids.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("proxy_provider_ids_required", "provider_ids is required"),
        )
            .into_response();
    }
    if let Some(pid) = input.proxy_id.as_deref() {
        let exists = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM proxies WHERE id = ?")
            .bind(pid)
            .fetch_one(&*pool)
            .await
            .unwrap_or(0);
        if exists == 0 {
            return (
                StatusCode::NOT_FOUND,
                engine::errors::body("proxy_not_found", format!("proxy {} not found", pid)),
            )
                .into_response();
        }
    }
    let mut assigned: Vec<String> = Vec::new();
    let mut failed: Vec<serde_json::Value> = Vec::new();
    for pid in &input.provider_ids {
        let exists = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM providers WHERE id = ?")
            .bind(pid)
            .fetch_one(&*pool)
            .await
            .unwrap_or(0);
        if exists == 0 {
            failed.push(json!({ "provider_id": pid, "error": "provider not found" }));
            continue;
        }
        let r = sqlx::query("UPDATE providers SET proxy_id = ? WHERE id = ?")
            .bind(input.proxy_id.as_deref())
            .bind(pid)
            .execute(&*pool)
            .await;
        match r {
            Ok(_) => assigned.push(pid.clone()),
            Err(e) => failed.push(json!({ "provider_id": pid, "error": e.to_string() })),
        }
    }
    if !assigned.is_empty() {
        refresh_routing(&state, "proxy assign").await;
        engine::domain::events::publish_board("proxies");
    }
    (
        StatusCode::OK,
        Json(json!({
            "assigned": assigned,
            "failed": failed,
            "proxy_id": input.proxy_id,
        })),
    )
        .into_response()
}
pub async fn bulk_delete_proxies(
    State(state): State<AppState>,
    Json(input): Json<BulkDeleteInput>,
) -> impl IntoResponse {
    let pool = state.pool.clone();
    if input.ids.is_empty() && input.all != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("proxy_ids_required", "ids is required (or all=true)"),
        )
            .into_response();
    }
    let targets: Vec<String> = if input.all == Some(true) {
        sqlx::query_as::<_, (String,)>("SELECT id FROM proxies")
            .fetch_all(&*pool)
            .await
            .map(|rows| rows.into_iter().map(|r| r.0).collect())
            .unwrap_or_default()
    } else {
        input.ids.clone()
    };
    if targets.is_empty() {
        return (
            StatusCode::OK,
            Json(json!({ "deleted": [], "providers_released": 0 })),
        )
            .into_response();
    }
    let placeholders = targets.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let release_sql =
        format!("UPDATE providers SET proxy_id = NULL WHERE proxy_id IN ({placeholders})");
    let mut release_q = sqlx::query(sqlx::AssertSqlSafe(release_sql));
    for id in &targets {
        release_q = release_q.bind(id);
    }
    let released = release_q
        .execute(&*pool)
        .await
        .map(|r| r.rows_affected())
        .unwrap_or(0);
    let delete_sql = format!("DELETE FROM proxies WHERE id IN ({placeholders})");
    let mut delete_q = sqlx::query(sqlx::AssertSqlSafe(delete_sql));
    for id in &targets {
        delete_q = delete_q.bind(id);
    }
    match delete_q.execute(&*pool).await {
        Ok(r) => {
            if r.rows_affected() > 0 {
                refresh_routing(&state, "proxy bulk delete").await;
                engine::domain::events::publish_board("proxies");
            }
            (
                StatusCode::OK,
                Json(json!({
                    "deleted": r.rows_affected(),
                    "requested": targets.len(),
                    "providers_released": released,
                })),
            )
                .into_response()
        }
        Err(e) => crate::transport::api::internal_error("proxies", e),
    }
}
pub async fn bulk_add_proxies(
    State(state): State<AppState>,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    let entries_val = if body.is_array() {
        body.clone()
    } else if let Some(v) = body
        .get("proxies")
        .or_else(|| body.get("items"))
        .or_else(|| body.get("data"))
    {
        v.clone()
    } else {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "proxy_bulk_shape_invalid",
                "expected an array of proxies (or {proxies|items|data: [...]})",
            ),
        )
            .into_response();
    };
    let entries: Vec<ProxyInput> = match serde_json::from_value(entries_val) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("proxy_bulk_invalid", format!("invalid proxy list: {e}")),
            )
                .into_response();
        }
    };
    if entries.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("proxy_bulk_empty", "at least one proxy is required"),
        )
            .into_response();
    }
    let mut created: Vec<serde_json::Value> = Vec::new();
    let mut failed: Vec<serde_json::Value> = Vec::new();
    let mut any_created = false;
    for (idx, input) in entries.into_iter().enumerate() {
        let is_active = input.is_active.unwrap_or(true);
        let relay_token = input.relay_token.clone();
        let (name, raw_url, kind) = input.split();
        if name.is_empty() || raw_url.is_empty() {
            failed.push(json!({ "index": idx, "error": "name and url are required" }));
            continue;
        }
        let kind = match validate_proxy_kind(kind.as_deref()) {
            Ok(k) => k,
            Err(e) => {
                failed.push(json!({ "index": idx, "name": name, "error": e }));
                continue;
            }
        };
        let url = if kind == "forward" {
            validate_proxy_url(&raw_url)
        } else {
            validate_relay_url(&raw_url)
        };
        let url = match url {
            Ok(u) => u,
            Err(e) => {
                failed.push(json!({ "index": idx, "name": name, "error": e }));
                continue;
            }
        };
        let relay_token = match prepare_relay_token(kind, relay_token.as_deref()) {
            Ok(token) => token,
            Err(e) => {
                failed.push(json!({ "index": idx, "name": name, "error": e }));
                continue;
            }
        };
        match insert_proxy_row(&state, &name, &url, kind, is_active, relay_token.as_deref()).await {
            Ok(id) => {
                any_created = true;
                created.push(json!({ "index": idx, "id": id, "name": name }));
            }
            Err(e) => {
                let msg = e.to_string();
                let err = if msg.contains("UNIQUE") {
                    "a proxy with this name already exists".to_string()
                } else {
                    msg
                };
                failed.push(json!({ "index": idx, "name": name, "error": err }));
            }
        }
    }
    if any_created {
        engine::domain::events::publish_board("proxies");
    }
    (
        StatusCode::OK,
        Json(json!({
            "created": created,
            "failed": failed,
            "created_count": created.len(),
            "failed_count": failed.len(),
        })),
    )
        .into_response()
}
#[derive(Debug, Deserialize)]
pub struct AppendInput {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    pub is_active: Option<bool>,
    pub kind: Option<String>,
}
impl AppendInput {
    fn split(self) -> (String, String, Option<String>) {
        parse_proxy_input(&self.name, &self.url, self.kind.as_deref())
    }
}
pub async fn bulk_append_proxy(
    State(state): State<AppState>,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    let entries_val = if body.is_array() {
        body.clone()
    } else if let Some(v) = body
        .get("proxies")
        .or_else(|| body.get("items"))
        .or_else(|| body.get("data"))
    {
        v.clone()
    } else {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "proxy_bulk_shape_invalid",
                "expected an array of proxies (or {proxies|items|data: [...]})",
            ),
        )
            .into_response();
    };
    let entries: Vec<AppendInput> = match serde_json::from_value(entries_val) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("proxy_bulk_invalid", format!("invalid proxy list: {e}")),
            )
                .into_response();
        }
    };
    if entries.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("proxy_bulk_empty", "at least one proxy is required"),
        )
            .into_response();
    }
    let mut created: Vec<serde_json::Value> = Vec::new();
    let mut failed: Vec<serde_json::Value> = Vec::new();
    let mut any_created = false;
    for (idx, input) in entries.into_iter().enumerate() {
        let is_active = input.is_active.unwrap_or(true);
        let (name, raw_url, kind) = input.split();
        if name.is_empty() || raw_url.is_empty() {
            failed.push(json!({ "index": idx, "error": "name and url are required" }));
            continue;
        }
        let kind = match validate_proxy_kind(kind.as_deref()) {
            Ok(k) => k,
            Err(e) => {
                failed.push(json!({ "index": idx, "name": name, "error": e }));
                continue;
            }
        };
        let url = if kind == "forward" {
            validate_proxy_url(&raw_url)
        } else {
            validate_relay_url(&raw_url)
        };
        let url = match url {
            Ok(u) => u,
            Err(e) => {
                failed.push(json!({ "index": idx, "name": name, "error": e }));
                continue;
            }
        };
        any_created = true;
        match sqlx::query(
            "INSERT INTO proxies (id, name, url, is_active, kind) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(name) DO UPDATE SET url = excluded.url, is_active = excluded.is_active, kind = excluded.kind",
        )
        .bind(engine::domain::ids::new_id())
        .bind(&name)
        .bind(&url)
        .bind(is_active)
        .bind(kind)
        .execute(&*state.pool)
        .await
        {
            Ok(_) => {
                created.push(json!({ "index": idx, "name": name, "url": url }));
            }
            Err(e) => {
                failed.push(json!({ "index": idx, "name": name, "error": e.to_string() }));
            }
        }
    }
    if any_created {
        engine::domain::events::publish_board("proxies");
    }
    (
        StatusCode::OK,
        Json(json!({
            "created": created,
            "failed": failed,
            "created_count": created.len(),
            "failed_count": failed.len(),
        })),
    )
        .into_response()
}
pub async fn test_proxy(
    State(pool): State<SharedState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let row = sqlx::query_as::<_, (String, String, String, Option<String>)>(
        "SELECT name, url, kind, relay_token_sealed FROM proxies WHERE id = ?",
    )
    .bind(&id)
    .fetch_optional(&*pool)
    .await
    .ok()
    .flatten();
    let (name, url, kind, relay_token_sealed) = match row {
        Some(r) => r,
        None => {
            return (
                StatusCode::NOT_FOUND,
                engine::errors::body("proxy_not_found", "proxy not found"),
            )
                .into_response();
        }
    };
    let start = std::time::Instant::now();
    let result = if kind == "forward" {
        probe_proxy(&url).await
    } else {
        let token = match relay_token_sealed.as_deref() {
            Some(sealed) => match crypto::secrets::open_in("proxies.relay_token_sealed", sealed) {
                Ok(token) => Some(token),
                Err(_) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        engine::errors::body(
                            "proxy_token_unreadable",
                            "relay shared token unreadable",
                        ),
                    )
                        .into_response();
                }
            },
            None => None,
        };
        probe_relay(&url, token.as_deref()).await
    };
    let latency_ms = start.elapsed().as_millis() as i64;
    let (valid, status_code, message, exit_ip, exit_country) = match &result {
        Ok((ip, country)) => (
            true,
            Some(200),
            if kind == "forward" {
                format!("Proxy works: exit IP {ip}")
            } else {
                format!("Relay works: reached {ip}")
            },
            Some(ip.clone()),
            country.clone(),
        ),
        Err(e) => (false, None, truncate_err(&e.to_string()), None, None),
    };
    let write = if valid {
        sqlx::query(
            "UPDATE proxies SET is_valid = 1, validated_at = ?, exit_ip = ?, \
             exit_country = ?, latency_ms = ?, error_message = NULL WHERE id = ?",
        )
        .bind(engine::domain::time::now_wib())
        .bind(&exit_ip)
        .bind(&exit_country)
        .bind(Some(latency_ms))
        .bind(&id)
    } else {
        sqlx::query(
            "UPDATE proxies SET is_valid = 0, validated_at = ?, error_message = ? WHERE id = ?",
        )
        .bind(engine::domain::time::now_wib())
        .bind(&message)
        .bind(&id)
    };
    let _ = write.execute(&*pool).await;
    engine::domain::events::publish_board("proxies");
    (
        StatusCode::OK,
        Json(json!({
            "proxy": name,
            "valid": valid,
            "status_code": status_code,
            "message": message,
            "exit_ip": exit_ip,
            "exit_country": exit_country,
            "latency_ms": latency_ms,
        })),
    )
        .into_response()
}
fn truncate_err(msg: &str) -> String {
    msg.chars().take(300).collect()
}
const ECHO_ENDPOINTS: [&str; 3] = [
    "https://ip-api.com/json/?fields=query,countryCode",
    "https://api.ipify.org?format=json",
    "https://ifconfig.co/json",
];
async fn probe_proxy(proxy_url: &str) -> anyhow::Result<(String, Option<String>)> {
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(proxy_url)?)
        .timeout(std::time::Duration::from_secs(PROBE_TIMEOUT_SECS))
        .build()?;
    let mut tasks = Vec::new();
    for endpoint in ECHO_ENDPOINTS {
        let client = client.clone();
        tasks.push(tokio::spawn(async move {
            let resp = client.get(endpoint).send().await?;
            if !resp.status().is_success() {
                anyhow::bail!("{}: HTTP {}", endpoint, resp.status().as_u16());
            }
            let body = resp.text().await?;
            let v: serde_json::Value = serde_json::from_str(&body)
                .map_err(|e| anyhow::anyhow!("{endpoint}: bad json: {e}"))?;
            let ip = v["query"]
                .as_str()
                .or(v["ip"].as_str())
                .map(|s| s.to_string());
            match ip {
                Some(ip) => Ok((ip, v["countryCode"].as_str().map(|c| c.to_string()))),
                None => anyhow::bail!("{endpoint}: no ip field in response"),
            }
        }));
    }
    let mut last_err: Option<String> = None;
    for task in tasks {
        match task.await {
            Ok(Ok(found)) => return Ok(found),
            Ok(Err(e)) => last_err = Some(shorten(&e.to_string())),
            Err(e) => last_err = Some(format!("task join failed: {e}")),
        }
    }
    anyhow::bail!(last_err.unwrap_or_else(|| "all echo endpoints failed".into()))
}
const PROBE_TIMEOUT_SECS: u64 = 10;
async fn probe_relay(
    relay_url: &str,
    relay_token: Option<&str>,
) -> anyhow::Result<(String, Option<String>)> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(PROBE_TIMEOUT_SECS))
        .build()?;
    let mut tasks = Vec::new();
    let relay_token = relay_token.map(str::to_string);
    for endpoint in ECHO_ENDPOINTS {
        let client = client.clone();
        let relay_url = relay_url.to_string();
        let relay_token = relay_token.clone();
        tasks.push(tokio::spawn(async move {
            let url =
                reqwest::Url::parse(endpoint).map_err(|e| anyhow::anyhow!("{endpoint}: {e}"))?;
            let host = url
                .host_str()
                .ok_or_else(|| anyhow::anyhow!("{endpoint}: no host"))?;
            let target = match url.port() {
                Some(port) => format!("{}://{}:{}", url.scheme(), host, port),
                None => format!("{}://{}", url.scheme(), host),
            };
            let path = match url.query() {
                Some(q) => format!("{}?{}", url.path(), q),
                None => url.path().to_string(),
            };
            let mut req = client
                .get(&relay_url)
                .header("x-relay-target", target)
                .header("x-relay-path", path);
            if let Some(token) = relay_token {
                req = req.header("x-relay-token", token);
            }
            let resp = req.send().await?;
            if !resp.status().is_success() {
                anyhow::bail!("relay answered HTTP {}", resp.status().as_u16());
            }
            let body = resp.text().await?;
            let v: serde_json::Value = serde_json::from_str(&body)
                .map_err(|e| anyhow::anyhow!("relay returned a non-JSON body: {e}"))?;
            let ip = v["query"]
                .as_str()
                .or(v["ip"].as_str())
                .map(|s| s.to_string());
            match ip {
                Some(ip) => Ok((ip, v["countryCode"].as_str().map(|c| c.to_string()))),
                None => anyhow::bail!("relay reached the upstream but no ip field came back"),
            }
        }));
    }
    let mut last_err: Option<String> = None;
    for task in tasks {
        match task.await {
            Ok(Ok(found)) => return Ok(found),
            Ok(Err(e)) => last_err = Some(shorten(&e.to_string())),
            Err(e) => last_err = Some(format!("task join failed: {e}")),
        }
    }
    anyhow::bail!(last_err.unwrap_or_else(|| "relay probe failed".into()))
}
fn shorten(msg: &str) -> String {
    msg.chars().take(160).collect()
}
#[cfg(test)]
mod input_tests {
    use super::ProxyInput;
    fn split(name: &str, url: &str, kind: Option<&str>) -> (String, String, Option<String>) {
        ProxyInput {
            name: name.into(),
            url: url.into(),
            is_active: None,
            kind: kind.map(str::to_string),
            relay_token: None,
        }
        .split()
    }
    #[test]
    fn a_raw_address_line_becomes_url_and_authority_label() {
        assert_eq!(
            split("1.2.3.4:8080", "", None),
            ("1.2.3.4:8080".into(), "http://1.2.3.4:8080".into(), None)
        );
        assert_eq!(
            split("http://1.2.3.4:8080", "", None),
            ("1.2.3.4:8080".into(), "http://1.2.3.4:8080".into(), None)
        );
        assert_eq!(
            split("socks5:1.2.3.4:1080", "", None),
            ("1.2.3.4:1080".into(), "socks5:1.2.3.4:1080".into(), None)
        );
        assert_eq!(
            split("u:p@1.2.3.4:8080", "", None).0,
            "1.2.3.4:8080".to_string()
        );
    }
    #[test]
    fn the_documented_name_url_shape_is_untouched() {
        assert_eq!(
            split("sg-1", "http://1.2.3.4:8080", Some("forward")),
            (
                "sg-1".into(),
                "http://1.2.3.4:8080".into(),
                Some("forward".into())
            )
        );
        assert_eq!(
            split(
                "cf",
                "https://relay.example.workers.dev",
                Some("cloudflare")
            )
            .1,
            "https://relay.example.workers.dev".to_string()
        );
    }
    #[test]
    fn an_empty_row_is_still_rejected() {
        assert_eq!(split("", "", None).1, "");
    }
    #[test]
    fn the_two_documented_compact_forms_normalize() {
        assert_eq!(
            super::normalize_proxy_url("http:203.0.113.7:8080", false).unwrap(),
            "http://203.0.113.7:8080"
        );
        assert_eq!(
            super::normalize_proxy_url("socks5:203.0.113.7:1080", false).unwrap(),
            "socks5://203.0.113.7:1080"
        );
        assert_eq!(
            super::normalize_proxy_url("http:203.0.113.7:8080:alice:s3cret", false).unwrap(),
            "http://alice:s3cret@203.0.113.7:8080"
        );
        assert_eq!(
            super::normalize_proxy_url("socks5h:proxy.example:1080:bob:pw", false).unwrap(),
            "socks5h://bob:pw@proxy.example:1080"
        );
        assert_eq!(
            super::normalize_proxy_url("https://example.com:8443", false).unwrap(),
            "https://example.com:8443"
        );
    }
    #[test]
    fn a_relay_url_must_be_https_and_lose_its_trailing_slash() {
        assert_eq!(
            super::validate_relay_url("https://relay.example.workers.dev/").unwrap(),
            "https://relay.example.workers.dev"
        );
        assert!(super::validate_relay_url("http://relay.example.workers.dev").is_err());
    }
}
