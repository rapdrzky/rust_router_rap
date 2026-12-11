use axum::{
    body::Body,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Json, Response},
};
use engine::SharedState;
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::{Arc, LazyLock, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
const PUBLIC_STREAM_MAX_CONNECTIONS: usize = 64;
const PUBLIC_STREAM_MAX_PER_MINUTE: usize = 10;
/// A public stream closes itself after this long so one client cannot hold a
/// global slot (and the database polling it drives) indefinitely.
const PUBLIC_STREAM_MAX_LIFETIME: Duration = Duration::from_secs(300);
static PUBLIC_STREAM_SLOTS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(PUBLIC_STREAM_MAX_CONNECTIONS)));
static PUBLIC_STREAM_HITS: LazyLock<Mutex<HashMap<IpAddr, Vec<Instant>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
fn public_stream_allowed(ip: IpAddr) -> bool {
    if ip.is_loopback() {
        return true;
    }
    let Ok(mut hits) = PUBLIC_STREAM_HITS.lock() else {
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
    if stamps.len() >= PUBLIC_STREAM_MAX_PER_MINUTE {
        return false;
    }
    stamps.push(now);
    true
}
/// Ends the wrapped stream once the deadline passes, even when the client keeps
/// the connection open without reading or the stream has nothing to send.
struct MaxLifetime<S> {
    inner: Pin<Box<S>>,
    deadline: Pin<Box<tokio::time::Sleep>>,
}
impl<S: Stream> MaxLifetime<S> {
    fn new(inner: S, lifetime: Duration) -> Self {
        Self {
            inner: Box::pin(inner),
            deadline: Box::pin(tokio::time::sleep(lifetime)),
        }
    }
}
impl<S: Stream> Stream for MaxLifetime<S> {
    type Item = S::Item;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        self.inner.as_mut().poll_next(cx)
    }
}
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct UsageRow {
    pub id: String,
    pub timestamp: String,
    pub model_requested: String,
    pub model_actual: String,
    pub provider_name: String,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_tokens: i64,
    pub reasoning_tokens: i64,
    pub cost_micro_usd: i64,
    pub usage_estimated: i64,
    pub tag: Option<String>,
    pub latency_ms: i64,
    pub ttft_ms: Option<i64>,
    pub status_code: i64,
    pub error_message: Option<String>,
    pub client_name: Option<String>,
    pub client_ip: Option<String>,
    pub user_ip: Option<String>,
    pub client_region: Option<String>,
    pub connection: Option<String>,
    pub is_stream: i64,
    pub key_masked: Option<String>,
}
pub async fn get_active(State(state): State<providers::proxy::AppState>) -> impl IntoResponse {
    let active = state.active_requests.read().await;
    Json(json!({ "data": active.clone() }))
}
#[derive(Debug, Deserialize)]
pub struct PaginationParams {
    pub limit: Option<u64>,
    pub offset: Option<u64>,
    pub sort: Option<String>,
}
const DEFAULT_PAGE_LIMIT: u64 = 100;
const MAX_PAGE_LIMIT: u64 = 1000;
const MAX_PAGE_OFFSET: u64 = 10_000_000;
pub async fn list_usages(
    State(pool): State<SharedState>,
    axum::extract::Query(pag): axum::extract::Query<PaginationParams>,
) -> impl IntoResponse {
    let limit = pag
        .limit
        .unwrap_or(DEFAULT_PAGE_LIMIT)
        .clamp(1, MAX_PAGE_LIMIT);
    let offset = pag.offset.unwrap_or(0).min(MAX_PAGE_OFFSET);
    let order = match pag.sort.as_deref() {
        Some("asc") => "ASC",
        _ => "DESC",
    };
    let rows = sqlx::query_as::<_, UsageRow>(
        sqlx::AssertSqlSafe(format!(
            "SELECT u.id, u.timestamp, u.model_requested, u.model_actual, u.provider_name, u.prompt_tokens, u.completion_tokens, u.cached_tokens, u.reasoning_tokens, u.cost_micro_usd, u.usage_estimated, u.tag, u.latency_ms, u.ttft_ms, u.status_code, u.error_message, u.client_name, u.client_ip, u.user_ip, u.client_region, u.connection, u.is_stream, \
             COALESCE(NULLIF(k.key_prefix, ''), NULL) AS key_masked \
             FROM usage_logs u LEFT JOIN api_keys k ON k.id = u.key_id \
             ORDER BY u.timestamp {} LIMIT ? OFFSET ?",
            order
        ))
    ).bind(limit as i64).bind(offset as i64)
        .fetch_all(&*pool)
        .await
        .unwrap_or_default();
    let total = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM usage_logs")
        .fetch_one(&*pool)
        .await
        .unwrap_or(0);
    Json(json!({
        "data": rows,
        "total": total,
        "limit": limit,
        "offset": offset,
        "has_more": (offset + limit) < total as u64,
    }))
}
pub async fn stream_usages(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let pool = state.pool.clone();
    let period = params
        .get("period")
        .cloned()
        .unwrap_or_else(|| "daily".into());
    let window = match super::stats::period_window(
        &period,
        params.get("from").cloned(),
        params.get("to").cloned(),
    ) {
        Ok(w) => w,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("usage_period_invalid", e),
            )
                .into_response();
        }
    };
    let mut usage_rx = engine::domain::events::subscribe();
    let mut active_rx = engine::domain::events::subscribe_active();
    let mut board_rx = engine::domain::events::subscribe_board();
    let mut stats_tick = tokio::time::interval(Duration::from_secs(2));
    let mut slow_tick = tokio::time::interval(Duration::from_secs(10));
    let stream = async_stream::stream! {
        let s = super::stats::period_totals(&pool, &period, &window).await;
        yield Ok::<_, std::convert::Infallible>(format!("event: stats\ndata: {}\n\n", serde_json::to_string(&s).unwrap()));
        {
            let h = super::stats::provider_health_snapshot(&pool).await;
            yield Ok(format!("event: health\ndata: {}\n\n", serde_json::to_string(&json!({ "data": h })).unwrap()));
        }
        {
            let active = state.active_requests.read().await;
            yield Ok(format!("event: active\ndata: {}\n\n", serde_json::to_string(&*active).unwrap()));
        }
        loop {
            tokio::select! {
                ev = usage_rx.recv() => {
                    if let Ok(e) = ev {
                        yield Ok(format!("event: usage\ndata: {}\n\n", serde_json::to_string(&e).unwrap()));
                        let s = super::stats::period_totals(&pool, &period, &window).await;
                        yield Ok(format!("event: stats\ndata: {}\n\n", serde_json::to_string(&s).unwrap()));
                    }
                }
                ev = active_rx.recv() => {
                    if ev.is_ok() {
                        let active = state.active_requests.read().await;
                        yield Ok(format!("event: active\ndata: {}\n\n", serde_json::to_string(&*active).unwrap()));
                    }
                }
                ev = board_rx.recv() => {
                    if let Ok(e) = ev {
                        yield Ok(format!("event: board\ndata: {}\n\n", serde_json::to_string(&e).unwrap()));
                    }
                }
                _ = slow_tick.tick() => {
                    let h = super::stats::provider_health_snapshot(&pool).await;
                    yield Ok(format!("event: health\ndata: {}\n\n", serde_json::to_string(&json!({ "data": h })).unwrap()));
                }
                _ = stats_tick.tick() => {
                    let s = super::stats::period_totals(&pool, &period, &window).await;
                    yield Ok(format!("event: stats\ndata: {}\n\n", serde_json::to_string(&s).unwrap()));
                }
            }
        }
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONNECTION, "keep-alive")
        .header("X-Accel-Buffering", "no")
        .body(Body::from_stream(stream))
        .unwrap()
}
#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::{MaxLifetime, PUBLIC_STREAM_MAX_PER_MINUTE, public_stream_allowed};
    use std::net::IpAddr;
    use std::time::Duration;
    #[test]
    fn loopback_is_never_throttled() {
        let ip = IpAddr::from([127, 0, 0, 1]);
        for _ in 0..(PUBLIC_STREAM_MAX_PER_MINUTE * 2) {
            assert!(public_stream_allowed(ip));
        }
    }
    #[test]
    fn remote_ip_is_capped_per_minute() {
        let ip: IpAddr = "203.0.113.42".parse().unwrap();
        for _ in 0..PUBLIC_STREAM_MAX_PER_MINUTE {
            assert!(public_stream_allowed(ip));
        }
        assert!(!public_stream_allowed(ip));
    }
    #[tokio::test]
    async fn lifetime_limit_ends_stream_and_releases_its_resources() {
        use futures_util::StreamExt;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        struct Probe(Arc<AtomicBool>);
        impl Drop for Probe {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let probe = Probe(dropped.clone());
        let inner = async_stream::stream! {
            let _probe = probe;
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                yield 1u8;
            }
        };
        let mut limited = MaxLifetime::new(inner, Duration::from_millis(20));
        let item = tokio::time::timeout(Duration::from_secs(5), limited.next())
            .await
            .expect("idle stream must not outlive its lifetime");
        assert_eq!(item, None);
        drop(limited);
        assert!(
            dropped.load(Ordering::SeqCst),
            "ending the stream must drop the permit guard it holds"
        );
    }
}
pub async fn stream_public_usages(
    State(state): State<providers::proxy::AppState>,
    req: axum::extract::Request,
) -> Response {
    // Keyed like the other public limiters: behind a loopback tunnel the TCP
    // peer is always 127.0.0.1, so the forwarded client address distinguishes
    // real visitors when a trusted proxy supplied it.
    let ip = {
        let peer = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|c| c.0)
            .unwrap_or_else(|| std::net::SocketAddr::from(([127, 0, 0, 1], 0)));
        engine::forwarded_client_ip(req.headers(), &peer)
            .and_then(|v| v.parse::<IpAddr>().ok())
            .unwrap_or_else(|| peer.ip())
    };
    if !public_stream_allowed(ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "60")],
            Json(json!({ "error": "public stream rate limit reached" })),
        )
            .into_response();
    }
    let permit = match PUBLIC_STREAM_SLOTS.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, "5")],
                Json(json!({ "error": "public stream capacity reached" })),
            )
                .into_response();
        }
    };
    let pool = state.pool.clone();
    let mut usage_rx = engine::domain::events::subscribe();
    let mut active_rx = engine::domain::events::subscribe_active();
    let stream = async_stream::stream! {
        let _permit = permit;
        {
            let rows = sqlx::query_as::<_, (String, String, String, String, String, i64, i64, i64, i64, Option<i64>, i64, i64, Option<String>, Option<String>)>(
                "SELECT usage_logs.id, usage_logs.timestamp, usage_logs.model_requested, usage_logs.model_actual, usage_logs.provider_name, usage_logs.prompt_tokens, \
                        usage_logs.completion_tokens, usage_logs.cached_tokens, usage_logs.latency_ms, usage_logs.ttft_ms, usage_logs.status_code, usage_logs.is_stream, usage_logs.connection, ak.key_prefix \
                 FROM usage_logs LEFT JOIN api_keys ak ON usage_logs.key_id = ak.id ORDER BY usage_logs.timestamp DESC, usage_logs.id DESC LIMIT 20",
            )
            .fetch_all(&*pool)
            .await
            .unwrap_or_default();
            let (total_requests, total_tokens): (i64, i64) = sqlx::query_as(
                "SELECT COUNT(*), COALESCE(SUM(prompt_tokens + completion_tokens), 0) FROM usage_logs",
            )
            .fetch_one(&*pool)
            .await
            .unwrap_or((0, 0));
            use serde_json::Value;
            let mut breakdown: serde_json::Map<String, Value> = serde_json::Map::new();
            for class in ["normal", "bansos"] {
                let cond = if class == "bansos" {
                    "(ak.key_prefix LIKE 'rr_bankey%' OR ak.key_prefix LIKE 'sk_rap_bansos_%')"
                } else {
                    "(ak.key_prefix IS NULL OR (ak.key_prefix NOT LIKE 'rr_bankey%' AND ak.key_prefix NOT LIKE 'sk_rap_bansos_%'))"
                };
                let periods: [(&str, &str); 5] = [
                    ("harian", "usage_logs.timestamp >= datetime('now','+7 hours','start of day')"),
                    ("mingguan", "usage_logs.timestamp >= datetime('now','+7 hours','-6 days','start of day')"),
                    ("bulanan", "usage_logs.timestamp >= datetime('now','+7 hours','start of month')"),
                    ("tahunan", "usage_logs.timestamp >= datetime('now','+7 hours','start of year')"),
                    ("keseluruhan", "1=1"),
                ];
                let mut m: serde_json::Map<String, Value> = serde_json::Map::new();
                for (pname, pcond) in periods.iter() {
                    let sql = format!(
                        "SELECT COUNT(*), COALESCE(SUM(usage_logs.prompt_tokens + usage_logs.completion_tokens),0) \
                         FROM usage_logs LEFT JOIN api_keys ak ON usage_logs.key_id = ak.id WHERE {} AND {}",
                        cond, pcond
                    );
                    let (r, t): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_one(&*pool).await.unwrap_or((0, 0));
                    m.insert(pname.to_string(), json!({ "requests": r, "tokens": t }));
                }
                breakdown.insert(class.to_string(), Value::Object(m));
            }
            let totals_value = json!({
                "requests": total_requests,
                "tokens": total_tokens,
                "breakdown": breakdown,
            });
            if !rows.is_empty() {
                let arr: Vec<Value> = rows
                    .into_iter()
                    .map(|(id, ts, mreq, mact, prov, pt, ct, cached, lat, ttft, status, is_stream, _conn, _kprefix)| {
                        json!({
                            "id": id, "timestamp": ts,
                            "model_requested": mreq, "model_actual": mact,
                            "provider_name": prov, "prompt_tokens": pt,
                            "completion_tokens": ct, "cached_tokens": cached,
                            "latency_ms": lat, "ttft_ms": ttft,
                            "status_code": status, "is_stream": is_stream,
                        })
                    })
                    .collect();
                yield Ok::<_, std::convert::Infallible>(format!(
                    "event: usage\ndata: {}\n\n",
                    serde_json::to_string(&json!({ "initial": arr, "totals": totals_value })).unwrap()
                ));
            }
        }
        {
            let active = state.active_requests.read().await;
            yield Ok(format!(
                "event: active\ndata: {}\n\n",
                serde_json::to_string(&json!({ "data": active.len() })).unwrap()
            ));
        }
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                ev = usage_rx.recv() => {
                    if let Ok(e) = ev {
                        let row = json!({
                            "id": e.id, "timestamp": e.timestamp,
                            "model_requested": e.model_requested, "model_actual": e.model_actual,
                            "provider_name": e.provider_name,
                            "prompt_tokens": e.prompt_tokens, "completion_tokens": e.completion_tokens,
                            "cached_tokens": e.cached_tokens, "latency_ms": e.latency_ms,
                            "ttft_ms": e.ttft_ms, "status_code": e.status_code,
                            "is_stream": e.is_stream,
                        });
                        yield Ok(format!(
                            "event: usage\ndata: {}\n\n",
                            serde_json::to_string(&json!({ "row": row })).unwrap()
                        ));
                    }
                }
                ev = active_rx.recv() => {
                    if ev.is_ok() {
                        let active = state.active_requests.read().await;
                        yield Ok(format!(
                            "event: active\ndata: {}\n\n",
                            serde_json::to_string(&json!({ "data": active.len() })).unwrap()
                        ));
                    }
                }
                _ = tick.tick() => {
                    let active = state.active_requests.read().await;
                    yield Ok(format!(
                        "event: active\ndata: {}\n\n",
                        serde_json::to_string(&json!({ "data": active.len() })).unwrap()
                    ));
                }
            }
        }
    };
    // The permit guard lives inside the generator; ending the stream drops it.
    let stream = MaxLifetime::new(stream, PUBLIC_STREAM_MAX_LIFETIME);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONNECTION, "keep-alive")
        .header("X-Accel-Buffering", "no")
        .body(Body::from_stream(stream))
        .unwrap()
}
