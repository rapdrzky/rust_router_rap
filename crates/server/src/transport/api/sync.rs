//! Synchronization Database: push this node's configuration (providers,
//! provider API keys, models, OAuth connections, user API keys, gateway
//! settings, prompt library) to other raprouter nodes.
//!
//! Direction is one-way, primary -> secondary. The primary builds a compact
//! JSON bundle of configuration tables; each target receives it on its
//! `POST /api/sync/apply` endpoint and merges it into its local database
//! without touching runtime tables (usage_logs, response_cache, sessions,
//! playground, breaker state, proxies).
//!
//! Security model:
//!   * Both nodes must use the SAME sync token (env RAPROUTER_SYNC_TOKEN or
//!     gateway setting "sync_token").
//!   * Both nodes must use the SAME master key, because provider/API-key
//!     secrets travel as their locally sealed blobs.
//!   * The apply endpoint is self-proving (Bearer token, constant-time
//!     comparison) and rate-limited per IP.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use engine::SharedState;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;

pub const SYNC_FORMAT: &str = "raprouter-sync";
pub const SYNC_VERSION: u32 = 1;
pub const MAX_SYNC_BODY_BYTES: usize = 8 * 1024 * 1024;
pub const SYNC_TOKEN_SETTING: &str = "sync_token";
pub const SYNC_TOKEN_ENV: &str = "RAPROUTER_SYNC_TOKEN";
const MAX_TARGET_NAME_LEN: usize = 120;
const MAX_TARGET_URL_LEN: usize = 2048;
const MIN_TOKEN_LEN: usize = 12;
const SYNC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
const MAX_ERROR_STORE_LEN: usize = 500;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Upsert,
    Ignore,
    Replace,
}

struct TableSpec {
    name: &'static str,
    cols: &'static [&'static str],
    mode: Mode,
}

impl TableSpec {
    fn sql_cols(&self) -> String {
        self.cols
            .iter()
            .map(|c| format!("CAST({c} AS TEXT)"))
            .collect::<Vec<_>>()
            .join(", ")
    }
    fn cols_csv(&self) -> String {
        self.cols.join(", ")
    }
}

const TABLES: &[TableSpec] = &[
    TableSpec {
        name: "providers",
        cols: &[
            "id",
            "name",
            "type",
            "api_key",
            "base_url",
            "priority_weight",
            "is_active",
            "is_valid",
            "validated_at",
            "proxy_id",
            "proxy_pool_id",
            "system_prompt",
            "rpm",
            "timeout_secs",
            "custom_headers",
            "response_footer",
            "created_at",
        ],
        mode: Mode::Upsert,
    },
    TableSpec {
        name: "provider_api_keys",
        cols: &[
            "id",
            "provider_id",
            "api_key",
            "label",
            "last_used_at",
            "is_active",
        ],
        mode: Mode::Upsert,
    },
    TableSpec {
        name: "provider_models",
        cols: &[
            "id",
            "provider_id",
            "model_id",
            "display_name",
            "is_valid",
            "latency_ms",
            "error_message",
            "tested_at",
            "fetched_at",
            "context_length",
            "max_input",
            "max_output",
            "alias",
            "clone_of",
            "upstream_echo",
            "system_prompt",
            "enabled",
            "response_footer",
            "modality",
            "source",
        ],
        mode: Mode::Upsert,
    },
    TableSpec {
        name: "oauth_connections",
        cols: &[
            "id",
            "provider",
            "name",
            "email",
            "project_id",
            "access_token",
            "refresh_token",
            "id_token",
            "expires_at",
            "tokens_json",
            "is_active",
            "created_at",
            "refreshed_at",
            "response_footer",
        ],
        mode: Mode::Upsert,
    },
    TableSpec {
        name: "oauth_models",
        cols: &[
            "id",
            "connection_id",
            "model_id",
            "display_name",
            "fetched_at",
            "is_valid",
            "latency_ms",
            "error_message",
            "tested_at",
            "alias",
            "system_prompt",
            "enabled",
            "response_footer",
            "modality",
        ],
        mode: Mode::Upsert,
    },
    TableSpec {
        name: "api_keys",
        cols: &[
            "id",
            "key_hash",
            "name",
            "is_active",
            "created_at",
            "daily_quota",
            "expires_at",
            "token_limit",
            "rpm",
            "concurrency",
            "key_prefix",
            "key_sealed",
            "response_footer",
        ],
        mode: Mode::Upsert,
    },
    TableSpec {
        name: "api_key_providers",
        cols: &["key_id", "provider_id"],
        mode: Mode::Ignore,
    },
    TableSpec {
        name: "api_key_models",
        cols: &["key_id", "model_id"],
        mode: Mode::Ignore,
    },
    TableSpec {
        name: "api_key_catalog_overrides",
        cols: &[
            "id",
            "key_id",
            "provider_id",
            "model_id",
            "alias",
            "system_prompt",
            "response_footer",
            "created_at",
            "updated_at",
        ],
        mode: Mode::Upsert,
    },
    TableSpec {
        name: "gateway_settings",
        cols: &["key", "value"],
        mode: Mode::Replace,
    },
    TableSpec {
        name: "prompt_library",
        cols: &[
            "id",
            "name",
            "content",
            "enabled",
            "created_at",
            "updated_at",
        ],
        mode: Mode::Upsert,
    },
];

fn spec(name: &str) -> Option<&'static TableSpec> {
    TABLES.iter().find(|t| t.name == name)
}

fn limit_spec(key: &str) -> Option<&'static store::gateway_settings::Limit> {
    store::gateway_settings::LIMITS
        .iter()
        .find(|l| l.key == key)
}

// ---------------------------------------------------------------- token ----

pub async fn sync_token(pool: &SharedState) -> Option<String> {
    if let Ok(t) = std::env::var(SYNC_TOKEN_ENV)
        && !t.trim().is_empty()
    {
        return Some(t.trim().to_string());
    }
    let stored: Option<String> =
        sqlx::query_scalar("SELECT value FROM gateway_settings WHERE key = ?")
            .bind(SYNC_TOKEN_SETTING)
            .fetch_optional(&**pool)
            .await
            .ok()
            .flatten();
    stored.filter(|t| !t.trim().is_empty())
}

pub async fn sync_token_source(pool: &SharedState) -> &'static str {
    if std::env::var(SYNC_TOKEN_ENV)
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        "env"
    } else if sync_token(pool).await.is_some() {
        "gateway"
    } else {
        "unset"
    }
}

// ---------------------------------------------------------------- bundle ----

async fn fetch_table(pool: &SharedState, t: &TableSpec) -> Result<Value, sqlx::Error> {
    let sql_text = format!("SELECT {} FROM {} ORDER BY 1", t.sql_cols(), t.name);
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql_text))
        .fetch_all(&**pool)
        .await?;
    let data: Vec<Vec<Option<String>>> = rows
        .iter()
        .map(|r| {
            (0..t.cols.len())
                .map(|i| r.try_get::<Option<String>, _>(i))
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<_, _>>()?;
    Ok(json!({ "cols": t.cols, "rows": data }))
}

async fn build_payload(pool: &SharedState) -> Result<Value, sqlx::Error> {
    let mut tables = serde_json::Map::new();
    for t in TABLES {
        tables.insert(t.name.to_string(), fetch_table(pool, t).await?);
    }
    Ok(json!({
        "kind": SYNC_FORMAT,
        "version": SYNC_VERSION,
        "app_version": env!("CARGO_PKG_VERSION"),
        "exported_at": engine::domain::time::now_wib(),
        "tables": tables,
    }))
}

fn validate_payload(body: &Value) -> Result<(), String> {
    if body["kind"].as_str() != Some(SYNC_FORMAT) {
        return Err("not a raprouter sync bundle".into());
    }
    if body["version"].as_u64() != Some(SYNC_VERSION as u64) {
        return Err("unsupported sync bundle version".into());
    }
    let tables = body["tables"].as_object().ok_or("bundle has no tables")?;
    for (name, t) in tables {
        let spec = spec(name).ok_or_else(|| format!("unknown table '{name}'"))?;
        let cols: Vec<&str> = t["cols"]
            .as_array()
            .ok_or_else(|| format!("table '{name}' missing cols"))?
            .iter()
            .filter_map(|c| c.as_str())
            .collect();
        if cols != spec.cols {
            return Err(format!(
                "table '{name}' column set mismatch (got {}, want {})",
                cols.len(),
                spec.cols.len()
            ));
        }
        if !t["rows"].is_array() {
            return Err(format!("table '{name}' missing rows"));
        }
    }
    Ok(())
}

async fn apply_bundle(pool: &SharedState, body: &Value) -> Result<Value, String> {
    validate_payload(body)?;
    let tables = body["tables"].as_object().unwrap();
    // Runtime-tunable limits are written through the validated setter, so an
    // out-of-range value is rejected instead of being stored and silently
    // ignored at read time. Validate everything before touching any table.
    let mut limit_rows: Vec<(&str, i64)> = Vec::new();
    if let Some(t) = tables.get("gateway_settings") {
        for row in t["rows"].as_array().unwrap() {
            let vals = row
                .as_array()
                .ok_or_else(|| "row not array in gateway_settings".to_string())?;
            let Some(key) = vals.first().and_then(Value::as_str) else {
                continue;
            };
            let Some(limit) = limit_spec(key) else {
                continue;
            };
            let raw = vals.get(1).and_then(Value::as_str).unwrap_or("");
            let value: i64 = raw.trim().parse().map_err(|_| {
                format!(
                    "setting '{key}': expected an integer between {} and {}, got '{raw}'",
                    limit.min, limit.max
                )
            })?;
            if value < limit.min || value > limit.max {
                return Err(format!(
                    "setting '{key}' must be between {} and {}, got {value}",
                    limit.min, limit.max
                ));
            }
            limit_rows.push((key, value));
        }
    }
    let mut applied_limits = 0u64;
    for (key, value) in &limit_rows {
        store::gateway_settings::set(pool, key, *value)
            .await
            .map_err(|e| format!("setting '{key}': {e}"))?;
        applied_limits += 1;
    }
    let mut tx = store::db::begin_write(pool)
        .await
        .map_err(|e| e.to_string())?;
    let mut counts = serde_json::Map::new();
    for spec in TABLES {
        let Some(t) = tables.get(spec.name) else {
            continue;
        };
        let name = spec.name;
        let rows = t["rows"].as_array().unwrap();
        let mut n = 0u64;
        match spec.mode {
            Mode::Ignore => {
                let sql = format!(
                    "INSERT OR IGNORE INTO {} ({}) VALUES ({})",
                    spec.name,
                    spec.cols_csv(),
                    vec!["?"; spec.cols.len()].join(", ")
                );
                for row in rows {
                    let vals: Vec<Option<String>> = row
                        .as_array()
                        .ok_or_else(|| format!("row not array in {name}"))?
                        .iter()
                        .map(|v| match v {
                            Value::Null => None,
                            Value::String(s) => Some(s.clone()),
                            _ => Some(v.to_string()),
                        })
                        .collect();
                    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
                    for v in &vals {
                        q = q.bind(v.as_deref());
                    }
                    q.execute(&mut *tx)
                        .await
                        .map_err(|e| format!("table {name} row {vals:?}: {e}"))?;
                    n += 1;
                }
            }
            Mode::Replace => {
                let sql = format!(
                    "INSERT OR REPLACE INTO {} ({}) VALUES ({})",
                    spec.name,
                    spec.cols_csv(),
                    vec!["?"; spec.cols.len()].join(", ")
                );
                for row in rows {
                    let vals: Vec<Option<String>> = row
                        .as_array()
                        .ok_or_else(|| format!("row not array in {name}"))?
                        .iter()
                        .map(|v| match v {
                            Value::Null => None,
                            Value::String(s) => Some(s.clone()),
                            _ => Some(v.to_string()),
                        })
                        .collect();
                    if name == "gateway_settings"
                        && vals
                            .first()
                            .and_then(|v| v.as_deref())
                            .is_some_and(|k| limit_spec(k).is_some())
                    {
                        continue;
                    }
                    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
                    for v in &vals {
                        q = q.bind(v.as_deref());
                    }
                    q.execute(&mut *tx)
                        .await
                        .map_err(|e| format!("table {name} row {vals:?}: {e}"))?;
                    n += 1;
                }
            }
            Mode::Upsert => {
                let pk = spec.cols[0];
                let set_cols: Vec<&str> = spec.cols[1..].to_vec();
                let assignments: String = set_cols
                    .iter()
                    .map(|c| format!("{c} = excluded.{c}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!(
                    "INSERT INTO {} ({}) VALUES ({}) ON CONFLICT({pk}) DO UPDATE SET {assignments}",
                    spec.name,
                    spec.cols_csv(),
                    vec!["?"; spec.cols.len()].join(", ")
                );
                for row in rows {
                    let vals: Vec<Option<String>> = row
                        .as_array()
                        .ok_or_else(|| format!("row not array in {name}"))?
                        .iter()
                        .map(|v| match v {
                            Value::Null => None,
                            Value::String(s) => Some(s.clone()),
                            _ => Some(v.to_string()),
                        })
                        .collect();
                    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
                    for v in &vals {
                        q = q.bind(v.as_deref());
                    }
                    q.execute(&mut *tx)
                        .await
                        .map_err(|e| format!("table {name} row {vals:?}: {e}"))?;
                    n += 1;
                }
            }
        }
        if name == "gateway_settings" {
            n += applied_limits;
        }
        counts.insert(name.to_string(), json!(n));
    }
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(Value::Object(counts))
}

// --------------------------------------------------------------- apply ----

pub async fn sync_apply(
    State(state): State<providers::proxy::AppState>,
    req: axum::extract::Request,
) -> Response {
    let pool = state.pool.clone();
    let token = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|s| s.trim().to_string());
    let Some(presented) = token else {
        return engine::errors::ApiError::new(
            StatusCode::UNAUTHORIZED,
            "sync_token_missing",
            "missing bearer token",
        )
        .into_response();
    };
    let Some(configured) = sync_token(&pool).await else {
        return engine::errors::ApiError::new(
            StatusCode::UNAUTHORIZED,
            "sync_token_not_configured",
            "sync token is not configured on this node",
        )
        .into_response();
    };
    if !engine::auth::session::ct_eq(&configured, &presented) {
        store::logs::audit(
            store::logs::SecurityEvent::new(
                store::logs::SEV_NOTICE,
                store::logs::CAT_ACCESS,
                "sync_apply_rejected",
                store::logs::OUT_DENY,
                "Synchronization apply rejected: sync token mismatch",
            )
            .request("POST", "/api/sync/apply"),
        );
        return engine::errors::ApiError::new(
            StatusCode::UNAUTHORIZED,
            "sync_token_invalid",
            "invalid sync token",
        )
        .into_response();
    }
    let body = match axum::body::to_bytes(req.into_body(), MAX_SYNC_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return engine::errors::ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "sync_body_too_large",
                "sync bundle too large",
            )
            .into_response();
        }
    };
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            return engine::errors::ApiError::new(
                StatusCode::BAD_REQUEST,
                "sync_body_invalid",
                "invalid sync bundle JSON",
            )
            .into_response();
        }
    };
    match apply_bundle(&pool, &payload).await {
        Ok(counts) => {
            // The key cache outlives direct writes to api_keys, so a key revoked
            // by the bundle would stay accepted for its TTL.
            if counts.get("api_keys").is_some() {
                engine::auth::invalidate().await;
            }
            crate::transport::api::refresh_routing(&state, "sync apply").await;
            engine::domain::events::publish_board("all");
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_CONFIG,
                    "sync_apply_accepted",
                    store::logs::OUT_ALLOW,
                    "Received and merged a synchronization bundle",
                )
                .detail("counts", counts.clone()),
            );
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "counts": counts })),
            )
                .into_response()
        }
        Err(e) => engine::errors::ApiError::new(StatusCode::BAD_REQUEST, "sync_apply_failed", e)
            .into_response(),
    }
}

// -------------------------------------------------------------- targets ----

#[derive(Serialize)]
struct TargetRow {
    id: String,
    name: String,
    url: String,
    enabled: bool,
    last_sync_at: Option<String>,
    last_status: Option<String>,
    last_error: Option<String>,
    created_at: Option<String>,
}

fn row_to_target(r: &sqlx::sqlite::SqliteRow) -> Result<TargetRow, sqlx::Error> {
    Ok(TargetRow {
        id: r.try_get("id")?,
        name: r.try_get("name")?,
        url: r.try_get("url")?,
        enabled: r.try_get::<i64, _>("enabled")? != 0,
        last_sync_at: r.try_get("last_sync_at")?,
        last_status: r.try_get("last_status")?,
        last_error: r.try_get("last_error")?,
        created_at: r.try_get("created_at")?,
    })
}

pub async fn sync_list_targets(State(pool): State<SharedState>) -> Response {
    match sqlx::query(
        "SELECT id, name, url, enabled, last_sync_at, last_status, last_error, created_at \
         FROM sync_targets ORDER BY created_at, id",
    )
    .fetch_all(&*pool)
    .await
    {
        Ok(rows) => {
            let items: Vec<TargetRow> = rows.iter().filter_map(|r| row_to_target(r).ok()).collect();
            (StatusCode::OK, Json(json!({ "targets": items }))).into_response()
        }
        Err(e) => crate::transport::api::internal_error("list sync targets", e),
    }
}
pub async fn sync_test_target(State(pool): State<SharedState>, Path(id): Path<String>) -> Response {
    let row: Option<(String, String)> =
        match sqlx::query_as("SELECT name, url FROM sync_targets WHERE id = ?")
            .bind(&id)
            .fetch_optional(&*pool)
            .await
        {
            Ok(r) => r,
            Err(e) => return crate::transport::api::internal_error("load sync target", e),
        };
    let Some((name, url)) = row else {
        return engine::errors::ApiError::new(
            StatusCode::NOT_FOUND,
            "sync_target_not_found",
            "sync target not found",
        )
        .into_response();
    };
    let url = match validate_sync_target(&url).await {
        Ok(url) => url,
        Err(e) => {
            return engine::errors::ApiError::new(
                StatusCode::BAD_REQUEST,
                "sync_target_invalid",
                e,
            )
            .into_response();
        }
    };
    let probe = format!("{}/health", url.trim_end_matches('/'));
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        // Never follow redirects: a target could bounce the request to a
        // literal private IP that the guarded resolver never sees.
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(std::sync::Arc::new(engine::upstream::GuardedResolver))
        .build()
    {
        Ok(c) => c,
        Err(e) => return crate::transport::api::internal_error("build sync probe client", e),
    };
    match client.get(&probe).send().await {
        Ok(resp) if resp.status().is_success() => {
            let status = resp.status().as_u16();
            (
                StatusCode::OK,
                Json(json!({ "reachable": true, "status": status, "name": name })),
            )
                .into_response()
        }
        Ok(resp) => {
            let status = resp.status();
            (
                StatusCode::OK,
                Json(json!({
                    "reachable": false,
                    "status": status.as_u16(),
                    "name": name,
                    "error": format!("unexpected status {status}"),
                })),
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::OK,
            Json(json!({ "reachable": false, "status": 0, "name": name, "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct TargetInput {
    name: String,
    url: String,
    enabled: Option<bool>,
}

fn validate_target_input(input: &TargetInput) -> Result<(), String> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > MAX_TARGET_NAME_LEN {
        return Err("name must be 1-120 characters".into());
    }
    let url = input.url.trim();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("url must start with http:// or https://".into());
    }
    if url.len() > MAX_TARGET_URL_LEN {
        return Err("url too long".into());
    }
    Ok(())
}

async fn validate_sync_target(raw: &str) -> Result<String, String> {
    let parsed = reqwest::Url::parse(raw).map_err(|e| format!("invalid url: {e}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("url must not contain credentials".into());
    }
    let allow_http = std::env::var("RAPROUTER_ALLOW_INSECURE_SYNC")
        .map(|v| v == "1")
        .unwrap_or(false);
    match parsed.scheme() {
        "https" => {}
        "http" if allow_http => {}
        _ => return Err("sync target must use https".into()),
    }
    if parsed.path() != "/" && !parsed.path().is_empty() {
        return Err("sync target must be an origin without a path".into());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("sync target must not contain a query or fragment".into());
    }
    let host = parsed.host_str().ok_or("url has no host")?;
    if host.eq_ignore_ascii_case("localhost") || host.ends_with(".localhost") {
        return Err("sync target must not be localhost".into());
    }
    let port = parsed.port_or_known_default().ok_or("url has no port")?;
    let addrs = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| format!("dns resolution failed: {e}"))?;
    for addr in addrs {
        if engine::upstream::is_blocked_ip(addr.ip()) {
            return Err(format!(
                "sync target resolves to a blocked address: {}",
                addr.ip()
            ));
        }
    }
    Ok(parsed.origin().ascii_serialization())
}
pub async fn sync_create_target(
    State(pool): State<SharedState>,
    Json(input): Json<TargetInput>,
) -> Response {
    if let Err(e) = validate_target_input(&input) {
        return engine::errors::ApiError::new(StatusCode::BAD_REQUEST, "sync_target_invalid", e)
            .into_response();
    }
    let id = engine::domain::ids::new_id();
    let name = input.name.trim();
    let url = match validate_sync_target(input.url.trim()).await {
        Ok(url) => url,
        Err(e) => {
            return engine::errors::ApiError::new(
                StatusCode::BAD_REQUEST,
                "sync_target_invalid",
                e,
            )
            .into_response();
        }
    };
    let enabled = input.enabled.unwrap_or(true);
    match sqlx::query(
        "INSERT INTO sync_targets (id, name, url, enabled, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(name)
    .bind(url)
    .bind(enabled)
    .bind(engine::domain::time::now_wib())
    .execute(&*pool)
    .await
    {
        Ok(_) => {
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_CONFIG,
                    "sync_target_created",
                    store::logs::OUT_ALLOW,
                    "Added a synchronization target",
                )
                .detail("target_id", json!(id)),
            );
            (StatusCode::CREATED, Json(json!({ "id": id }))).into_response()
        }
        Err(e) => crate::transport::api::internal_error("create sync target", e),
    }
}

#[derive(Deserialize)]
pub struct TargetUpdate {
    name: Option<String>,
    url: Option<String>,
    enabled: Option<bool>,
}

pub async fn sync_update_target(
    State(pool): State<SharedState>,
    Path(id): Path<String>,
    Json(input): Json<TargetUpdate>,
) -> Response {
    let row: Option<(String, String, i64)> =
        match sqlx::query_as("SELECT name, url, enabled FROM sync_targets WHERE id = ?")
            .bind(&id)
            .fetch_optional(&*pool)
            .await
        {
            Ok(r) => r,
            Err(e) => return crate::transport::api::internal_error("load sync target", e),
        };
    let Some((cur_name, cur_url, cur_enabled)) = row else {
        return engine::errors::ApiError::new(
            StatusCode::NOT_FOUND,
            "sync_target_not_found",
            "sync target not found",
        )
        .into_response();
    };
    let name = input.name.unwrap_or(cur_name);
    let url = input.url.unwrap_or(cur_url);
    let enabled = input.enabled.unwrap_or(cur_enabled != 0);
    let probe = TargetInput {
        name: name.clone(),
        url: url.clone(),
        enabled: Some(enabled),
    };
    if let Err(e) = validate_target_input(&probe) {
        return engine::errors::ApiError::new(StatusCode::BAD_REQUEST, "sync_target_invalid", e)
            .into_response();
    }
    let url = match validate_sync_target(&url).await {
        Ok(url) => url,
        Err(e) => {
            return engine::errors::ApiError::new(
                StatusCode::BAD_REQUEST,
                "sync_target_invalid",
                e,
            )
            .into_response();
        }
    };
    match sqlx::query("UPDATE sync_targets SET name = ?, url = ?, enabled = ? WHERE id = ?")
        .bind(&name)
        .bind(&url)
        .bind(enabled)
        .bind(&id)
        .execute(&*pool)
        .await
    {
        Ok(_) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Err(e) => crate::transport::api::internal_error("update sync target", e),
    }
}

pub async fn sync_delete_target(
    State(pool): State<SharedState>,
    Path(id): Path<String>,
) -> Response {
    match sqlx::query("DELETE FROM sync_targets WHERE id = ?")
        .bind(&id)
        .execute(&*pool)
        .await
    {
        Ok(_) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Err(e) => crate::transport::api::internal_error("delete sync target", e),
    }
}

// ---------------------------------------------------------------- run ----

async fn record_result(pool: &SharedState, id: &str, ok: bool, detail: Option<String>) {
    let (status, err) = if ok {
        ("ok", None)
    } else {
        (
            "failed",
            detail.map(|d| d.chars().take(MAX_ERROR_STORE_LEN).collect::<String>()),
        )
    };
    let _ = sqlx::query(
        "UPDATE sync_targets SET last_sync_at = ?, last_status = ?, last_error = ? WHERE id = ?",
    )
    .bind(engine::domain::time::now_wib())
    .bind(status)
    .bind(err)
    .bind(id)
    .execute(&**pool)
    .await;
    if !ok {
        // notify live dashboards
        engine::domain::events::publish_board("sync");
    }
}

async fn sync_one(pool: &SharedState, id: &str) -> Result<Value, String> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT name, url FROM sync_targets WHERE id = ?")
            .bind(id)
            .fetch_optional(&**pool)
            .await
            .map_err(|e| e.to_string())?;
    let Some((name, url)) = row else {
        return Err("sync target not found".into());
    };
    let url = validate_sync_target(&url)
        .await
        .map_err(|e| format!("target '{name}' is invalid: {e}"))?;
    let token = sync_token(pool)
        .await
        .ok_or("sync token is not configured on this node")?;
    let payload = build_payload(pool).await.map_err(|e| e.to_string())?;
    let endpoint = format!("{}/api/sync/apply", url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(SYNC_TIMEOUT)
        // Never follow redirects: the bundle carries sealed provider keys and
        // a sync token, and a literal-IP hop never touches the guarded resolver.
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(std::sync::Arc::new(engine::upstream::GuardedResolver))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(&endpoint)
        .bearer_auth(&token)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("request to '{name}' failed: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!(
            "target '{name}' answered {status}: {}",
            body.chars().take(300).collect::<String>()
        ));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("bad response from '{name}': {e}"))?;
    Ok(json!({
        "target_id": id,
        "target_name": name,
        "status": status.as_u16(),
        "counts": body["counts"],
    }))
}

pub async fn sync_run_one(State(pool): State<SharedState>, Path(id): Path<String>) -> Response {
    match sync_one(&pool, &id).await {
        Ok(result) => {
            record_result(&pool, &id, true, None).await;
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_CONFIG,
                    "sync_run_succeeded",
                    store::logs::OUT_ALLOW,
                    "Configuration synchronized to a target",
                )
                .detail("target_id", json!(id)),
            );
            (StatusCode::OK, Json(result)).into_response()
        }
        Err(e) => {
            record_result(&pool, &id, false, Some(e.clone())).await;
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_CONFIG,
                    "sync_run_failed",
                    store::logs::OUT_DENY,
                    "Configuration synchronization to a target failed",
                )
                .detail("target_id", json!(id)),
            );
            engine::errors::ApiError::new(StatusCode::BAD_GATEWAY, "sync_run_failed", e)
                .into_response()
        }
    }
}

async fn sync_all_inner(pool: &SharedState) -> (Vec<Value>, usize, usize) {
    let targets: Vec<(String, String)> = match sqlx::query_as(
        "SELECT id, name FROM sync_targets WHERE enabled = 1 ORDER BY created_at, id",
    )
    .fetch_all(&**pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return (Vec::new(), 0, 0),
    };
    if targets.is_empty() {
        return (Vec::new(), 0, 0);
    }
    let mut results = Vec::new();
    for (id, _name) in &targets {
        match sync_one(pool, id).await {
            Ok(result) => {
                record_result(pool, id, true, None).await;
                results.push(result);
            }
            Err(e) => {
                record_result(pool, id, false, Some(e.clone())).await;
                results.push(json!({ "target_id": id, "status": 0, "error": e }));
            }
        }
    }
    let failed = results
        .iter()
        .filter(|r| r["status"].as_u64().unwrap_or(0) == 0)
        .count();
    (results, failed, targets.len())
}

pub async fn sync_run_all(State(pool): State<SharedState>) -> Response {
    let (results, failed, total) = sync_all_inner(&pool).await;
    if total == 0 {
        return engine::errors::ApiError::new(
            StatusCode::BAD_REQUEST,
            "sync_no_targets",
            "no enabled sync targets configured",
        )
        .into_response();
    }
    store::logs::audit(
        store::logs::SecurityEvent::new(
            store::logs::SEV_NOTICE,
            store::logs::CAT_CONFIG,
            "sync_run_all",
            if failed == 0 {
                store::logs::OUT_ALLOW
            } else {
                store::logs::OUT_DENY
            },
            "Synchronized configuration to all targets",
        )
        .detail("targets", json!(total))
        .detail("failed", json!(failed)),
    );
    (
        StatusCode::OK,
        Json(json!({ "results": results, "failed": failed })),
    )
        .into_response()
}

// ------------------------------------------------------------- settings ----

pub async fn sync_get_settings(State(pool): State<SharedState>) -> Response {
    let source = sync_token_source(&pool).await;
    let auto = json!({
        "enabled": gateway_setting_bool(&pool, AUTO_SYNC_ENABLED, false).await,
    });
    (
        StatusCode::OK,
        Json(json!({ "source": source, "configured": source != "unset", "auto": auto })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct AutoInput {
    pub enabled: Option<bool>,
}

#[derive(Deserialize)]
pub struct SyncTokenInput {
    current_token: Option<String>,
    token: Option<String>,
    auto: Option<AutoInput>,
}

pub async fn sync_put_settings(
    State(pool): State<SharedState>,
    Json(input): Json<SyncTokenInput>,
) -> Response {
    if let Some(auto) = input.auto {
        let Some(enabled) = auto.enabled else {
            return engine::errors::ApiError::new(
                StatusCode::BAD_REQUEST,
                "sync_auto_invalid",
                "auto sync enabled flag is required",
            )
            .into_response();
        };
        match sqlx::query(
            "INSERT INTO gateway_settings (key, value) VALUES (?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(AUTO_SYNC_ENABLED)
        .bind(if enabled { "1" } else { "0" })
        .execute(&*pool)
        .await
        {
            Ok(_) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
            Err(e) => crate::transport::api::internal_error("save auto sync enabled", e),
        }
    } else {
        sync_put_token(&pool, input).await
    }
}

async fn sync_put_token(pool: &SharedState, input: SyncTokenInput) -> Response {
    if std::env::var(SYNC_TOKEN_ENV)
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        return engine::errors::ApiError::new(
            StatusCode::CONFLICT,
            "sync_token_env_managed",
            "sync token is managed by RAPROUTER_SYNC_TOKEN; change the environment variable instead",
        )
        .into_response();
    }
    let Some(token) = input.token.as_deref() else {
        return engine::errors::ApiError::new(
            StatusCode::BAD_REQUEST,
            "sync_token_missing",
            "token is required",
        )
        .into_response();
    };
    let token = token.trim();
    if token.len() < MIN_TOKEN_LEN {
        return engine::errors::ApiError::new(
            StatusCode::BAD_REQUEST,
            "sync_token_too_short",
            format!("token must be at least {MIN_TOKEN_LEN} characters"),
        )
        .into_response();
    }
    let existing = sync_token(pool).await;
    if let Some(cur) = &existing {
        let provided = input.current_token.as_deref().unwrap_or("");
        if !engine::auth::session::ct_eq(cur, provided) {
            return engine::errors::ApiError::new(
                StatusCode::FORBIDDEN,
                "sync_token_current_mismatch",
                "current token is incorrect",
            )
            .into_response();
        }
    }
    match sqlx::query(
        "INSERT INTO gateway_settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(SYNC_TOKEN_SETTING)
    .bind(token)
    .execute(&**pool)
    .await
    {
        Ok(_) => {
            store::logs::audit(store::logs::SecurityEvent::new(
                store::logs::SEV_NOTICE,
                store::logs::CAT_CONFIG,
                "sync_token_updated",
                store::logs::OUT_ALLOW,
                "Updated the synchronization token",
            ));
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Err(e) => crate::transport::api::internal_error("save sync token", e),
    }
}

async fn gateway_setting_bool(pool: &SharedState, key: &str, default: bool) -> bool {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM gateway_settings WHERE key = ?")
        .bind(key)
        .fetch_optional(&**pool)
        .await
        .ok()
        .flatten();
    v.map(|v| v == "1").unwrap_or(default)
}

pub const AUTO_SYNC_ENABLED: &str = "auto_sync_enabled";

static CONFIG_CHANGED: std::sync::LazyLock<tokio::sync::watch::Sender<bool>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::channel(false).0);

/// Called by the dashboard middleware after any successful mutating request.
pub fn notify_config_changed() {
    let _ = CONFIG_CHANGED.send(true);
}

/// Middleware: notifies the auto-sync watcher after a successful non-GET
/// dashboard request (all configuration mutations go through /api).
pub async fn sync_change_mw(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let method = req.method().clone();
    let res = next.run(req).await;
    if method != axum::http::Method::GET
        && method != axum::http::Method::HEAD
        && method != axum::http::Method::OPTIONS
        && res.status().is_success()
    {
        notify_config_changed();
    }
    res
}

/// Watches for configuration changes and immediately pushes to all enabled
/// targets (debounced 600 ms to coalesce bursts). No periodic polling: the
/// baseline is established once at startup; anything that changes the config
/// fingerprint after that triggers a push.
pub fn spawn_auto_sync(pool: SharedState) {
    tokio::spawn(async move {
        let baseline = config_fingerprint(&pool).await.ok();
        let mut last_fp = baseline;
        let mut rx = CONFIG_CHANGED.subscribe();
        loop {
            if rx.changed().await.is_err() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            if !gateway_setting_bool(&pool, AUTO_SYNC_ENABLED, false).await {
                last_fp = None;
                continue;
            }
            if sync_token(&pool).await.is_none() {
                last_fp = None;
                continue;
            }
            let fp = match config_fingerprint(&pool).await {
                Ok(f) => f,
                Err(_) => continue,
            };
            if last_fp.as_ref() == Some(&fp) {
                continue;
            }
            last_fp = Some(fp);
            let (_, failed, total) = sync_all_inner(&pool).await;
            if total > 0 {
                tracing::info!("auto sync: pushed config to {total} targets (failed: {failed})");
            }
        }
    });
}

pub async fn config_fingerprint(pool: &SharedState) -> Result<String, sqlx::Error> {
    let payload = build_payload(pool).await?;
    let s = serde_json::to_string(&payload["tables"]).unwrap_or_default();
    use sha2::{Digest, Sha256};
    Ok(hex::encode(Sha256::digest(s.as_bytes())))
}
#[cfg(test)]
mod tests {
    use super::*;

    async fn test_pool(tag: &str) -> SharedState {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-sync-limits-{tag}-{}-{}",
            std::process::id(),
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = store::db::init_db(dir.join("test.db").to_str().unwrap())
            .await
            .unwrap();
        std::sync::Arc::new(pool)
    }

    fn limit_bundle(key: &str, value: &str) -> Value {
        json!({
            "kind": SYNC_FORMAT,
            "version": SYNC_VERSION,
            "tables": {
                "gateway_settings": {
                    "cols": ["key", "value"],
                    "rows": [[key, value]],
                }
            }
        })
    }

    #[tokio::test]
    async fn apply_bundle_rejects_out_of_range_limit_and_keeps_stored_value() {
        let pool = test_pool("apply").await;
        store::gateway_settings::set(&pool, "request_timeout_secs", 45)
            .await
            .unwrap();

        let err = apply_bundle(&pool, &limit_bundle("request_timeout_secs", "1"))
            .await
            .unwrap_err();
        assert!(err.contains("request_timeout_secs"), "{err}");
        let stored: String = sqlx::query_scalar(
            "SELECT value FROM gateway_settings WHERE key = 'request_timeout_secs'",
        )
        .fetch_one(&*pool)
        .await
        .unwrap();
        assert_eq!(stored, "45", "out-of-range value must not overwrite");

        let counts = apply_bundle(&pool, &limit_bundle("request_timeout_secs", "60"))
            .await
            .unwrap();
        assert_eq!(counts["gateway_settings"], 1);
        let stored: String = sqlx::query_scalar(
            "SELECT value FROM gateway_settings WHERE key = 'request_timeout_secs'",
        )
        .fetch_one(&*pool)
        .await
        .unwrap();
        assert_eq!(stored, "60");
    }

    #[tokio::test]
    async fn rejects_loopback_and_private_targets() {
        for raw in [
            "https://127.0.0.1:20128",
            "https://[::1]:20128",
            "https://169.254.169.254",
        ] {
            assert!(
                validate_sync_target(raw).await.is_err(),
                "{raw} must be rejected"
            );
        }
    }
    #[tokio::test]
    async fn rejects_paths_before_resolving_dns() {
        let err = validate_sync_target("https://example.com/api")
            .await
            .unwrap_err();
        assert!(err.contains("without a path"), "{err}");
        let err = validate_sync_target("https://example.com/?next=1")
            .await
            .unwrap_err();
        assert!(err.contains("query"), "{err}");
    }
}
