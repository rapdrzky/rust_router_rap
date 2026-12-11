//! Public read-only endpoints for the marketing site pages.
//!
//! Every number here comes from the live database or the running process.
//! Nothing is synthesized: an empty table renders as an empty state on the
//! client instead of a plausible-looking figure.

use axum::extract::{ConnectInfo, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Pins uptime to process start instead of the first status request.
pub fn mark_started() {
    LazyLock::force(&STARTED);
}

/// The longest range the status page offers; shorter ranges are slices of it.
const UPTIME_HISTORY_DAYS: i64 = 90;
/// Hourly detail covers the 7-day range; the 24-hour view slices it.
const UPTIME_HISTORY_HOURS: i64 = 168;
/// Enough recent gaps to fill the incident list without inflating the payload.
const UPTIME_INCIDENT_LIMIT: usize = 10;

const PUBLIC_MAX_PER_MINUTE: usize = 120;
const MAX_LOG_LIMIT: u64 = 100;
const MAX_LOG_OFFSET: u64 = 10_000;
const MAX_SEARCH_CHARS: usize = 64;

static PUBLIC_HITS: LazyLock<Mutex<HashMap<IpAddr, Vec<Instant>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn public_allowed(req: &Request) -> bool {
    // The TCP peer collapses to the loopback tunnel under cloudflared; the
    // forwarded client address is what actually distinguishes visitors, so it
    // keys the limiter whenever a trusted proxy supplied it.
    let ip = engine::forwarded_client_ip(req.headers(), &peer_of(req))
        .and_then(|v| v.parse::<IpAddr>().ok())
        .unwrap_or_else(|| peer_of(req).ip());
    if ip.is_loopback() {
        return true;
    }
    track_public_hit(ip)
}

/// Same as [`public_allowed`], for handlers whose extractor list already ends
/// with `ConnectInfo`: that peer is the fallback when no forwarding header
/// survives.
fn public_allowed_with_peer(req: &Request, peer: &ConnectInfo<SocketAddr>) -> bool {
    let ip = engine::forwarded_client_ip(req.headers(), &peer.0)
        .and_then(|v| v.parse::<IpAddr>().ok())
        .unwrap_or(peer.0.ip());
    if ip.is_loopback() {
        return true;
    }
    track_public_hit(ip)
}

fn track_public_hit(ip: IpAddr) -> bool {
    let Ok(mut hits) = PUBLIC_HITS.lock() else {
        return false;
    };
    let now = Instant::now();
    if hits.len() > 4096 {
        hits.retain(|_, stamps| {
            stamps.retain(|stamp| now.duration_since(*stamp) < Duration::from_secs(60));
            !stamps.is_empty()
        });
    }
    let stamps = hits.entry(ip).or_default();
    stamps.retain(|stamp| now.duration_since(*stamp) < Duration::from_secs(60));
    if stamps.len() >= PUBLIC_MAX_PER_MINUTE {
        return false;
    }
    stamps.push(now);
    true
}

fn too_many() -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, "60")],
        Json(json!({ "error": "public endpoint rate limit reached" })),
    )
        .into_response()
}

fn no_store(body: serde_json::Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

fn internal(context: &str, e: impl std::fmt::Display) -> Response {
    tracing::error!("{context}: {e}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": "internal error" })),
    )
        .into_response()
}

/// The literal TCP peer, before any forwarding headers are considered.
fn peer_of(req: &Request) -> SocketAddr {
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0)
        .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 0)))
}

/// Escapes `\`, `%` and `_` for a `LIKE … ESCAPE '\'` pattern.
pub fn escape_like(q: &str) -> String {
    let mut out = String::with_capacity(q.len() + 4);
    for ch in q.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Public status is the server's own uptime: when this process started, how
/// long it has been up, hourly and daily buckets since the first recorded run,
/// and the downtime gaps behind them. Request throughput lives on the logs
/// page, not here.
pub async fn status(State(state): State<providers::proxy::AppState>, req: Request) -> Response {
    if !public_allowed(&req) {
        return too_many();
    }
    let request_started = Instant::now();
    let pool = state.pool.clone();

    let db_started = Instant::now();
    let db_ok = sqlx::query_scalar::<_, i64>("SELECT 1")
        .fetch_one(&*pool)
        .await
        .is_ok();
    let db_latency_ms = db_started.elapsed().as_secs_f64() * 1000.0;

    let providers_configured = state.engine.get_all_providers().await.len() as i64;

    let now = engine::domain::time::now_wib();
    let runs = match store::uptime::runs_since(&pool, UPTIME_HISTORY_DAYS).await {
        Ok(runs) => runs,
        Err(e) => return internal("public status runs", e),
    };
    let spans = store::uptime::collapse(&runs, &now, UPTIME_HISTORY_DAYS);
    // History starts at the first recorded run: days and hours before it are
    // left out instead of being shipped as a wall of unknown buckets.
    let history_start = runs
        .first()
        .and_then(|run| run.started_at.get(..10))
        .map(str::to_string);
    let first_hour = runs
        .first()
        .and_then(|run| run.started_at.get(..13))
        .map(str::to_string);
    let days: Vec<_> = store::uptime::day_buckets(&spans, &now, UPTIME_HISTORY_DAYS)
        .into_iter()
        .filter(|day| match history_start.as_deref() {
            Some(start) => day.day.as_str() >= start,
            None => false,
        })
        .collect();
    let hours: Vec<_> = store::uptime::hour_buckets(&spans, &now, UPTIME_HISTORY_HOURS)
        .into_iter()
        .filter(|hour| match first_hour.as_deref() {
            Some(start) => hour.hour.as_str() >= start,
            None => false,
        })
        .collect();
    let incidents = store::uptime::downtime_incidents(&spans, UPTIME_INCIDENT_LIMIT);
    let started_at = runs
        .iter()
        .find(|run| run.stopped_at.is_none())
        .map(|run| run.started_at.clone());
    let resources = crate::infra::sysinfo::snapshot().map(|resources| {
        json!({
            "cpu_percent": resources.cpu_percent,
            "mem_used_bytes": resources.mem_used_bytes,
            "mem_total_bytes": resources.mem_total_bytes,
            "cpu_cores": resources.cpu_cores,
        })
    });

    no_store(json!({
        "data": {
            "status": if db_ok && providers_configured > 0 { "operational" } else { "degraded" },
            "uptime_secs": STARTED.elapsed().as_secs(),
            "started_at": started_at,
            "db_ok": db_ok,
            "db_latency_ms": db_latency_ms,
            "server_latency_ms": request_started.elapsed().as_secs_f64() * 1000.0,
            "providers_configured": providers_configured,
            "resources": resources,
            "history_start": history_start,
            "days": days,
            "hours": hours,
            "incidents": incidents,
        }
    }))
}

#[derive(Debug, Deserialize)]
pub struct LogsQuery {
    pub limit: Option<u64>,
    pub offset: Option<u64>,
    pub period: Option<String>,
    pub status: Option<String>,
    pub q: Option<String>,
}

fn period_clause(period: &str) -> Option<&'static str> {
    match period {
        "1h" => Some("datetime('now', '+7 hours', '-1 hour')"),
        "24h" => Some("datetime('now', '+7 hours', '-1 day')"),
        "7d" => Some("datetime('now', '+7 hours', '-7 days')"),
        _ => None,
    }
}

fn status_clause(status: &str) -> Option<&'static str> {
    match status {
        "2xx" => Some("u.status_code >= 200 AND u.status_code < 300"),
        "4xx" => Some("u.status_code >= 400 AND u.status_code < 500"),
        "5xx" => Some("u.status_code >= 500"),
        _ => None,
    }
}

/// Public logs expose the fallback chain as provider names plus outcome and
/// status only. Every field is re-checked here so a legacy or hand-written row
/// cannot leak an upstream message through the column.
fn sanitize_attempts(raw: Option<&str>) -> Vec<serde_json::Value> {
    let parsed = raw
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .unwrap_or(serde_json::Value::Null);
    let Some(items) = parsed.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let provider: String = item
                .get("provider")?
                .as_str()?
                .chars()
                .take(64)
                .collect::<String>();
            if provider.is_empty() {
                return None;
            }
            let outcome = match item.get("outcome")?.as_str()? {
                "ok" => "ok",
                "retryable" => "retryable",
                "error" => "error",
                _ => return None,
            };
            let status = item
                .get("status")
                .and_then(|value| value.as_u64())
                .and_then(|value| u16::try_from(value).ok());
            Some(json!({
                "provider": provider,
                "outcome": outcome,
                "status": status,
            }))
        })
        .collect()
}

pub async fn logs(
    State(state): State<providers::proxy::AppState>,
    peer: ConnectInfo<SocketAddr>,
    Query(params): Query<LogsQuery>,
    req: Request,
) -> Response {
    if !public_allowed_with_peer(&req, &peer) {
        return too_many();
    }
    let pool = state.pool.clone();
    let limit = params.limit.unwrap_or(25).clamp(1, MAX_LOG_LIMIT);
    let offset = params.offset.unwrap_or(0).min(MAX_LOG_OFFSET);
    let period = params.period.as_deref().unwrap_or("24h");
    let search = params
        .q
        .as_deref()
        .map(|q| q.trim().chars().take(MAX_SEARCH_CHARS).collect::<String>())
        .filter(|q| !q.is_empty());

    let mut rows_sql = String::from(
        // TTFT is only sampled on streams. For a non-stream reply the first
        // token arrives with the finished body, so the reported time to first
        // token is the request latency; failed rows keep NULL (no token).
        "SELECT u.timestamp, u.provider_name, \
                COALESCE(NULLIF(u.model_requested, ''), NULLIF(u.model_actual, ''), ''), \
                COALESCE(NULLIF(u.model_actual, ''), ''), \
                COALESCE(u.status_code, 0), \
                COALESCE(u.latency_ms, 0), \
                COALESCE(u.ttft_ms, CASE WHEN COALESCE(u.status_code, 0) < 400 THEN u.latency_ms END), \
                COALESCE(u.prompt_tokens, 0), \
                COALESCE(u.completion_tokens, 0), COALESCE(u.cached_tokens, 0), u.attempts \
         FROM usage_logs u WHERE 1=1",
    );
    let mut count_sql = String::from("SELECT COUNT(*) FROM usage_logs u WHERE 1=1");
    let mut binds: Vec<String> = Vec::new();

    if let Some(expr) = period_clause(period) {
        let clause = format!(" AND u.timestamp >= {expr}");
        rows_sql.push_str(&clause);
        count_sql.push_str(&clause);
    }
    if let Some(clause) = status_clause(params.status.as_deref().unwrap_or("all")) {
        let clause = format!(" AND {clause}");
        rows_sql.push_str(&clause);
        count_sql.push_str(&clause);
    }
    if let Some(search) = search {
        let clause = " AND (u.id LIKE ? ESCAPE '\\' OR COALESCE(u.model_actual, '') LIKE ? ESCAPE '\\' \
                       OR COALESCE(u.model_requested, '') LIKE ? ESCAPE '\\' OR COALESCE(u.provider_name, '') LIKE ? ESCAPE '\\')";
        rows_sql.push_str(clause);
        count_sql.push_str(clause);
        // Escape LIKE wildcards so a user typing `%` or `_` searches for them
        // literally instead of matching everything.
        let escaped = escape_like(&search);
        let pattern = format!("%{escaped}%");
        for _ in 0..4 {
            binds.push(pattern.clone());
        }
    }

    rows_sql.push_str(" ORDER BY u.timestamp DESC, u.id DESC LIMIT ? OFFSET ?");

    let mut rows_stmt = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            String,
            i64,
            i64,
            Option<i64>,
            i64,
            i64,
            i64,
            Option<String>,
        ),
    >(sqlx::AssertSqlSafe(rows_sql));
    for bind in &binds {
        rows_stmt = rows_stmt.bind(bind);
    }
    let rows = match rows_stmt
        .bind(limit as i64)
        .bind(offset as i64)
        .fetch_all(&*pool)
        .await
    {
        Ok(rows) => rows,
        Err(e) => return internal("public logs rows", e),
    };

    let mut count_stmt = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(count_sql));
    for bind in &binds {
        count_stmt = count_stmt.bind(bind);
    }
    let total = match count_stmt.fetch_one(&*pool).await {
        Ok(total) => total,
        Err(e) => return internal("public logs total", e),
    };

    let data: Vec<serde_json::Value> = rows
        .into_iter()
        .map(
            |(
                timestamp,
                provider_name,
                model,
                model_actual,
                status_code,
                latency_ms,
                ttft_ms,
                prompt,
                completion,
                cached,
                attempts,
            )| {
                json!({
                    "timestamp": timestamp,
                    "provider_name": provider_name,
                    "model": model,
                    // The name the provider answered with; null when it is the
                    // same as the requested name.
                    "model_actual": (model_actual != model).then_some(model_actual),
                    "status_code": status_code,
                    "latency_ms": latency_ms,
                    "ttft_ms": ttft_ms,
                    "prompt_tokens": prompt,
                    "completion_tokens": completion,
                    "cached_tokens": cached,
                    "attempts": sanitize_attempts(attempts.as_deref()),
                })
            },
        )
        .collect();

    no_store(json!({
        "data": data,
        "total": total,
        "limit": limit,
        "offset": offset,
        "has_more": offset + limit < total as u64,
    }))
}

/// The key the owner put on the bansos page from the dashboard, with the
/// limits and today's usage the page shows next to it.
pub async fn bansos(State(state): State<providers::proxy::AppState>, req: Request) -> Response {
    if !public_allowed(&req) {
        return too_many();
    }
    let Some(id) = engine::auth::published_bansos_key_id(&state.pool).await else {
        let active: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM api_keys WHERE is_active = 1 \
             AND (COALESCE(key_prefix, '') LIKE 'rr_bankey%' \
                  OR COALESCE(key_prefix, '') LIKE 'sk_rap_bansos_%')",
        )
        .fetch_one(&*state.pool)
        .await
        .unwrap_or(0);
        return no_store(json!({
            "data": { "available": false, "reason": "not_published", "active_keys": active }
        }));
    };

    let row = sqlx::query_as::<
        _,
        (
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
        ),
    >(
        "SELECT key_sealed, expires_at, rpm, daily_quota, concurrency, token_limit \
         FROM api_keys WHERE id = ? AND is_active = 1",
    )
    .bind(&id)
    .fetch_optional(&*state.pool)
    .await;
    // Active and unexpired: the stored id only resolves while both hold.
    let (sealed, expires_at, rpm, daily_quota, concurrency, token_limit) = match row {
        Ok(Some(row)) => row,
        Ok(None) => {
            return no_store(json!({ "data": { "available": false, "reason": "key_not_active" } }));
        }
        Err(e) => return internal("public bansos lookup", e),
    };
    let key = sealed
        .and_then(|s| crypto::secrets::open_in("api_keys.key_sealed", &s).ok())
        .unwrap_or_default();
    if key.is_empty() {
        return internal(
            "public bansos secret",
            "sealed secret missing or unreadable",
        );
    }

    let (requests_today, tokens_today): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(COALESCE(prompt_tokens, 0) + COALESCE(completion_tokens, 0)), 0) \
         FROM usage_logs WHERE key_id = ? AND timestamp >= datetime('now', '+7 hours', 'start of day')",
    )
    .bind(&id)
    .fetch_one(&*state.pool)
    .await
    .unwrap_or((0, 0));

    no_store(json!({
        "data": {
            "available": true,
            "key": key,
            "limits": {
                "rpm": rpm,
                "daily_quota": daily_quota,
                "concurrency": concurrency,
                "token_limit": token_limit,
                "expires_at": expires_at,
            },
            "usage": {
                "requests_today": requests_today,
                "tokens_today": tokens_today,
            },
        }
    }))
}

