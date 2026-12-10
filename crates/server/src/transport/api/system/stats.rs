use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};
use engine::SharedState;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;
#[derive(Debug, Clone)]
pub struct PeriodWindow {
    pub clause: String,
    pub from: Option<String>,
    pub to: Option<String>,
}
pub fn period_window(
    period: &str,
    from: Option<String>,
    to: Option<String>,
) -> Result<PeriodWindow, &'static str> {
    use engine::domain::time::WIB_NOW as NOW;
    let (clause, from, to) = match period {
        "daily" => (
            format!(
                " WHERE timestamp >= datetime({NOW}, 'start of day') \
                   AND timestamp < datetime({NOW}, 'start of day', '+1 day')"
            ),
            None,
            None,
        ),
        "weekly" => (
            format!(
                " WHERE timestamp >= datetime({NOW}, '-6 days', 'start of day') \
                   AND timestamp < datetime({NOW}, 'start of day', '+1 day')"
            ),
            None,
            None,
        ),
        "monthly" => (
            format!(
                " WHERE timestamp >= datetime({NOW}, '-29 days', 'start of day') \
                   AND timestamp < datetime({NOW}, 'start of day', '+1 day')"
            ),
            None,
            None,
        ),
        "yearly" => (
            format!(
                " WHERE timestamp >= datetime({NOW}, '-364 days', 'start of day') \
                   AND timestamp < datetime({NOW}, 'start of day', '+1 day')"
            ),
            None,
            None,
        ),
        "custom" => match (from, to) {
            (Some(f), Some(t)) => (
                " WHERE timestamp >= date(?) AND timestamp < datetime(date(?), '+1 day')"
                    .to_string(),
                Some(f),
                Some(t),
            ),
            _ => return Err("custom period needs from and to"),
        },
        _ => (String::new(), None, None),
    };
    Ok(PeriodWindow { clause, from, to })
}
#[derive(Debug, Serialize)]
pub struct PeriodTotals {
    pub period: String,
    pub requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_tokens: i64,
    pub cost_micro_usd: i64,
    pub cache_hits: i64,
    pub cache_hit_rate_pct: f64,
    pub avg_latency_ms: f64,
    pub cache_reuse_pct: f64,
    pub latency_p50_ms: i64,
    pub latency_p95_ms: i64,
    pub success: i64,
    pub failed: i64,
    pub aborted: i64,
}
pub async fn period_totals(pool: &SqlitePool, period: &str, window: &PeriodWindow) -> PeriodTotals {
    let sql = format!(
        r#"SELECT COUNT(*),
            COALESCE(SUM(prompt_tokens), 0),
            COALESCE(SUM(completion_tokens), 0),
            COALESCE(SUM(cached_tokens), 0),
            COALESCE(SUM(cost_micro_usd), 0),
            COALESCE(SUM(CASE WHEN provider_name = 'cache' THEN 1 ELSE 0 END), 0),
            COALESCE(AVG(CASE WHEN status_code = ? THEN NULL ELSE latency_ms END), 0),
            COALESCE(SUM(CASE WHEN status_code < 400 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN status_code >= 400 AND status_code != ? THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN status_code = ? THEN 1 ELSE 0 END), 0)
        FROM usage_logs{where_clause}"#,
        where_clause = window.clause,
    );
    let mut q = sqlx::query_as::<_, (i64, i64, i64, i64, i64, i64, f64, i64, i64, i64)>(
        sqlx::AssertSqlSafe(sql),
    );
    q = q
        .bind(providers::proxy::STATUS_CLIENT_ABORT)
        .bind(providers::proxy::STATUS_CLIENT_ABORT)
        .bind(providers::proxy::STATUS_CLIENT_ABORT);
    if let Some(f) = &window.from {
        q = q.bind(f);
    }
    if let Some(t) = &window.to {
        q = q.bind(t);
    }
    let (requests, input, output, cached, cost, cache_hits, avg_latency, success, failed, aborted) =
        q.fetch_one(pool)
            .await
            .unwrap_or((0, 0, 0, 0, 0, 0, 0.0, 0, 0, 0));
    let (p50, p95) = latency_percentiles(pool, window).await;
    PeriodTotals {
        period: period.to_string(),
        requests,
        input_tokens: input,
        output_tokens: output,
        cached_tokens: cached,
        cost_micro_usd: cost,
        cache_hits,
        cache_hit_rate_pct: if requests > 0 {
            (1000.0 * cache_hits as f64 / requests as f64).round() / 10.0
        } else {
            0.0
        },
        cache_reuse_pct: if input > 0 {
            (1000.0 * cached as f64 / input as f64).round() / 10.0
        } else {
            0.0
        },
        avg_latency_ms: avg_latency,
        latency_p50_ms: p50,
        latency_p95_ms: p95,
        success,
        failed,
        aborted,
    }
}
async fn latency_percentiles(pool: &SqlitePool, window: &PeriodWindow) -> (i64, i64) {
    let (where_clause, joiner) = if window.clause.is_empty() {
        (String::new(), " WHERE status_code != ?")
    } else {
        (window.clause.clone(), " AND status_code != ?")
    };
    // SQLite rejects column references inside LIMIT/OFFSET, so pick the rank
    // with a WHERE comparison instead of an offset expression.
    let sql = format!(
        r#"WITH filtered AS (
                SELECT latency_ms,
                       ROW_NUMBER() OVER (ORDER BY latency_ms) AS rn,
                       COUNT(*) OVER () AS n
                FROM usage_logs{where_clause}{joiner}
            )
            SELECT
                COALESCE((SELECT latency_ms FROM filtered
                          WHERE rn = MAX((n - 1) * 50 / 100, 0) + 1), 0),
                COALESCE((SELECT latency_ms FROM filtered
                          WHERE rn = MAX((n - 1) * 95 / 100, 0) + 1), 0)
            FROM filtered LIMIT 1"#,
    );
    let mut q = sqlx::query_as::<_, (i64, i64)>(sqlx::AssertSqlSafe(sql));
    // Custom windows put their two date placeholders in the WHERE clause ahead
    // of the status filter appended by `joiner`; bind in textual order.
    if let Some(f) = &window.from {
        q = q.bind(f);
    }
    if let Some(t) = &window.to {
        q = q.bind(t);
    }
    q = q.bind(providers::proxy::STATUS_CLIENT_ABORT);
    q.fetch_one(pool).await.unwrap_or((0, 0))
}
pub async fn get_breakdown(
    State(pool): State<SharedState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let period = params
        .get("period")
        .cloned()
        .unwrap_or_else(|| "daily".into());
    let kind = params.get("kind").map(|s| s.as_str()).unwrap_or("provider");
    let window = match period_window(
        &period,
        params.get("from").cloned(),
        params.get("to").cloned(),
    ) {
        Ok(w) => w,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("stats_period_invalid", e),
            )
                .into_response();
        }
    };
    let name_expr = if kind == "model" {
        MODEL_BARE_EXPR.to_string()
    } else {
        "provider_name".to_string()
    };
    let sql = format!(
        r#"SELECT {name_expr} AS name,
            COUNT(*) AS requests,
            COALESCE(SUM(prompt_tokens), 0) AS input_tokens,
            COALESCE(SUM(completion_tokens), 0) AS output_tokens,
            COALESCE(SUM(cached_tokens), 0) AS cached_tokens,
            COALESCE(SUM(CASE WHEN status_code >= 400 AND status_code != ? THEN 1 ELSE 0 END), 0) AS errors,
            COALESCE(AVG(CASE WHEN status_code = ? THEN NULL ELSE latency_ms END), 0) AS avg_latency_ms,
            AVG(ttft_ms) AS avg_ttft_ms,
            COUNT(ttft_ms) AS ttft_samples
        FROM usage_logs{where_clause}
        GROUP BY name ORDER BY requests DESC LIMIT 10"#,
        name_expr = name_expr,
        where_clause = window.clause,
    );
    let mut q = sqlx::query_as::<
        _,
        (
            Option<String>,
            i64,
            i64,
            i64,
            i64,
            i64,
            f64,
            Option<f64>,
            i64,
        ),
    >(sqlx::AssertSqlSafe(sql));
    q = q
        .bind(providers::proxy::STATUS_CLIENT_ABORT)
        .bind(providers::proxy::STATUS_CLIENT_ABORT);
    if let Some(f) = &window.from {
        q = q.bind(f);
    }
    if let Some(t) = &window.to {
        q = q.bind(t);
    }
    let rows = q.fetch_all(&*pool).await.unwrap_or_default();
    Json(json!({
        "period": period,
        "kind": kind,
        "data": rows
            .iter()
            .map(|(n, r, i, o, c, e, l, t, n_ttft)| {
                let avg_ttft = match t {
                    Some(v) => json!((v * 100.0).round() / 100.0),
                    None => serde_json::Value::Null,
                };
                json!({
                    "name": n,
                    "requests": r,
                    "input_tokens": i,
                    "output_tokens": o,
                    "cached_tokens": c,
                    "errors": e,
                    "avg_latency_ms": (l * 100.0).round() / 100.0,
                    "avg_ttft_ms": avg_ttft,
                    "ttft_samples": *n_ttft,
                })
            })
            .collect::<Vec<_>>()
    }))
    .into_response()
}
const MODEL_BARE_EXPR: &str = r#"CASE
                WHEN instr(model_requested, '/') > 0
                     AND (
                          provider_name != ''
                          AND substr(model_requested, 1, instr(model_requested, '/') - 1) = provider_name
                          OR substr(model_requested, 1, instr(model_requested, '/') - 1) = 'raprouter'
                     )
                THEN substr(model_requested, instr(model_requested, '/') + 1)
                ELSE model_requested END"#;
pub async fn get_stats(State(pool): State<SharedState>) -> impl IntoResponse {
    // One scan for every usage counter; six separate SUM/COUNT queries scan the
    // same table six times.
    let (total_requests, total_input_tokens, total_output_tokens, total_cached_tokens): (
        i64,
        i64,
        i64,
        i64,
    ) = sqlx::query_as(
        "SELECT COALESCE(SUM(requests), 0), COALESCE(SUM(prompt_tokens), 0), \
         COALESCE(SUM(completion_tokens), 0), COALESCE(SUM(cached_tokens), 0) FROM usage_daily",
    )
    .fetch_one(&*pool)
    .await
    .unwrap_or((0, 0, 0, 0));
    let total_providers: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM providers WHERE is_valid = 1 AND is_active = 1")
            .fetch_one(&*pool)
            .await
            .unwrap_or(0);
    let total_models: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM provider_models m \
         JOIN providers p ON p.id = m.provider_id \
         WHERE m.is_valid = 1 AND m.enabled = 1 AND p.is_active = 1",
    )
    .fetch_one(&*pool)
    .await
    .unwrap_or(0);
    Json(json!({
        "total_providers": total_providers,
        "total_models": total_models,
        "total_requests": total_requests,
        "total_input_tokens": total_input_tokens,
        "total_output_tokens": total_output_tokens,
        "total_cached_tokens": total_cached_tokens
    }))
}
pub type HealthRow = (String, i64, i64, i64, Option<f64>, Option<String>);
pub fn provider_health_rows(rows: &[HealthRow]) -> Vec<Value> {
    rows.iter()
        .map(|(name, requests, errors, tokens, latency, first_seen)| {
            let uptime: Option<i64> = if *requests > 0 {
                Some((100.0f64 * (1.0 - (*errors as f64) / (*requests as f64))).round() as i64)
            } else {
                None
            };
            json!({
                "name": name,
                "requests": requests,
                "errors": errors,
                "uptime": uptime,
                "tokens": tokens,
                "latency": latency,
                "first_seen": first_seen,
            })
        })
        .collect()
}
pub async fn provider_health_snapshot(pool: &SharedState) -> Vec<Value> {
    let rows = sqlx::query_as::<_, (String, i64, i64, i64, Option<f64>, Option<String>)>(
        r#"SELECT provider_name,
            COUNT(*) AS requests,
            SUM(CASE WHEN status_code >= 400 THEN 1 ELSE 0 END) AS error_count,
            COALESCE(SUM(prompt_tokens + completion_tokens), 0) AS tokens,
            AVG(latency_ms) AS latency,
            MIN(timestamp) AS first_seen
        FROM usage_logs
        WHERE timestamp >= datetime('now', '+7 hours', '-24 hours') AND provider_name != ''
          AND status_code != ?
        GROUP BY provider_name"#,
    )
    .bind(providers::proxy::STATUS_CLIENT_ABORT)
    .fetch_all(&**pool)
    .await
    .unwrap_or_default();
    provider_health_rows(&rows)
}
pub async fn get_provider_health(State(pool): State<SharedState>) -> impl IntoResponse {
    Json(json!({ "data": provider_health_snapshot(&pool).await }))
}
#[cfg(test)]
mod tests {
    use super::*;
    use engine::domain::time::WIB_NOW as NOW;
    use std::sync::Arc;
    async fn db_with_rows(tag: &str) -> (std::path::PathBuf, SqlitePool) {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-stats-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.db");
        let pool = store::db::init_db(db_path.to_str().unwrap()).await.unwrap();
        (db_path, pool)
    }
    async fn insert_at(pool: &SqlitePool, id: &str, wib_expr: &str) {
        let ts: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT datetime({NOW}, {wib_expr})"
        )))
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO usage_logs (id, timestamp, model_requested, provider_name, prompt_tokens, completion_tokens, status_code, key_id) \
             VALUES (?, ?, 'm', 'p', 1, 1, 200, 1)",
        )
        .bind(id)
        .bind(&ts)
        .execute(pool)
        .await
        .unwrap();
    }
    async fn insert_latency_at(
        pool: &SqlitePool,
        id: &str,
        wib_expr: &str,
        latency_ms: i64,
        status_code: i64,
    ) {
        let ts: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT datetime({NOW}, {wib_expr})"
        )))
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO usage_logs (id, timestamp, model_requested, provider_name, prompt_tokens, completion_tokens, latency_ms, status_code, key_id) \
             VALUES (?, ?, 'm', 'p', 1, 1, ?, ?, 1)",
        )
        .bind(id)
        .bind(&ts)
        .bind(latency_ms)
        .bind(status_code)
        .execute(pool)
        .await
        .unwrap();
    }
    async fn count(pool: &SqlitePool, window: &PeriodWindow) -> i64 {
        let sql = format!("SELECT COUNT(*) FROM usage_logs{}", window.clause);
        let mut q = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql));
        if let Some(f) = &window.from {
            q = q.bind(f);
        }
        if let Some(t) = &window.to {
            q = q.bind(t);
        }
        q.fetch_one(pool).await.unwrap()
    }
    #[tokio::test]
    async fn breakdown_reports_null_ttft_when_no_stream_row_has_a_sample() {
        let (db_path, pool) = db_with_rows("ttft").await;
        insert_at(&pool, "no-ttft", "'start of day'").await;
        let resp = get_breakdown(
            State(Arc::new(pool.clone())),
            axum::extract::Query(std::collections::HashMap::new()),
        )
        .await;
        let resp = axum::response::IntoResponse::into_response(resp);
        let bytes = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        let row = &body["data"][0];
        assert_eq!(
            row["avg_ttft_ms"],
            Value::Null,
            "no ttft sample must read as unknown, not 0 ms"
        );
        assert_eq!(row["ttft_samples"], json!(0));
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
    #[tokio::test]
    async fn daily_window_is_a_half_open_range_on_whole_days() {
        let (db_path, pool) = db_with_rows("daily").await;
        insert_at(&pool, "a", "'start of day'").await;
        insert_at(&pool, "b", "'start of day', '+1 day', '-1 second'").await;
        insert_at(&pool, "c", "'start of day', '-1 second'").await;
        insert_at(&pool, "d", "'start of day', '+1 day'").await;
        let w = period_window("daily", None, None).unwrap();
        assert_eq!(count(&pool, &w).await, 2, "daily must be exactly today");
        assert!(
            !w.clause.contains("date(timestamp)") && !w.clause.contains("strftime"),
            "daily clause is not sargable: {}",
            w.clause
        );
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
    #[tokio::test]
    async fn weekly_window_is_trailing_7_days() {
        let (db_path, pool) = db_with_rows("weekly").await;
        insert_at(&pool, "oldest_in", "'start of day', '-6 days'").await;
        insert_at(&pool, "today_end", "'start of day', '+1 day', '-1 second'").await;
        insert_at(&pool, "before", "'start of day', '-7 days', '-1 second'").await;
        insert_at(&pool, "next", "'start of day', '+1 day'").await;
        let w = period_window("weekly", None, None).unwrap();
        assert_eq!(count(&pool, &w).await, 2, "weekly must be the last 7 days");
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
    #[tokio::test]
    async fn monthly_window_is_trailing_30_days() {
        let (db_path, pool) = db_with_rows("monthly").await;
        insert_at(&pool, "oldest_in", "'start of day', '-29 days'").await;
        insert_at(&pool, "today_end", "'start of day', '+1 day', '-1 second'").await;
        insert_at(&pool, "before", "'start of day', '-30 days', '-1 second'").await;
        insert_at(&pool, "next", "'start of day', '+1 day'").await;
        let m = period_window("monthly", None, None).unwrap();
        assert_eq!(
            count(&pool, &m).await,
            2,
            "monthly must be the last 30 days"
        );
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
    #[tokio::test]
    async fn yearly_window_is_trailing_365_days() {
        let (db_path, pool) = db_with_rows("yearly").await;
        insert_at(&pool, "oldest_in", "'start of day', '-364 days'").await;
        insert_at(&pool, "today_end", "'start of day', '+1 day', '-1 second'").await;
        insert_at(&pool, "before", "'start of day', '-365 days', '-1 second'").await;
        insert_at(&pool, "next", "'start of day', '+1 day'").await;
        let y = period_window("yearly", None, None).unwrap();
        assert_eq!(
            count(&pool, &y).await,
            2,
            "yearly must be the last 365 days"
        );
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
    #[tokio::test]
    async fn custom_range_includes_the_whole_to_day() {
        let (db_path, pool) = db_with_rows("custom").await;
        insert_at(
            &pool,
            "day_before",
            "'start of day', '-2 days', '-1 second'",
        )
        .await;
        insert_at(&pool, "from_start", "'start of day', '-2 days'").await;
        insert_at(&pool, "to_last_second", "'start of day', '-1 second'").await;
        insert_at(&pool, "day_after", "'start of day'").await;
        let from: String = sqlx::query_scalar("SELECT date('now', '+7 hours', '-2 days')")
            .fetch_one(&pool)
            .await
            .unwrap();
        let to: String = sqlx::query_scalar("SELECT date('now', '+7 hours', '-1 day')")
            .fetch_one(&pool)
            .await
            .unwrap();
        let w = period_window("custom", Some(from), Some(to)).unwrap();
        assert_eq!(
            count(&pool, &w).await,
            2,
            "custom range must include the whole 'to' day and exclude its neighbours"
        );
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
    #[tokio::test]
    async fn custom_range_requires_both_endpoints() {
        assert!(period_window("custom", None, None).is_err());
        assert!(period_window("custom", Some("2026-01-01".into()), None).is_err());
    }
    #[tokio::test]
    async fn custom_period_percentiles_bind_dates_before_the_status_filter() {
        let (db_path, pool) = db_with_rows("percentiles").await;
        for (id, latency, hour) in [
            ("p10", 10, "+1 hour"),
            ("p20", 20, "+2 hours"),
            ("p30", 30, "+3 hours"),
            ("p40", 40, "+4 hours"),
        ] {
            insert_latency_at(
                &pool,
                id,
                &format!("'start of day', '-1 day', '{hour}'"),
                latency,
                200,
            )
            .await;
        }
        // Inside the range but aborted: must not count towards latency.
        insert_latency_at(
            &pool,
            "aborted",
            "'start of day', '-1 day', '+5 hours'",
            5000,
            providers::proxy::STATUS_CLIENT_ABORT,
        )
        .await;
        // Before the custom window: must not count either.
        insert_latency_at(&pool, "outside", "'start of day', '-3 days'", 9000, 200).await;
        let from: String = sqlx::query_scalar("SELECT date('now', '+7 hours', '-2 days')")
            .fetch_one(&pool)
            .await
            .unwrap();
        let to: String = sqlx::query_scalar("SELECT date('now', '+7 hours', '-1 day')")
            .fetch_one(&pool)
            .await
            .unwrap();
        let w = period_window("custom", Some(from), Some(to)).unwrap();
        assert_eq!(
            latency_percentiles(&pool, &w).await,
            (20, 30),
            "custom-period percentiles must filter to the window and skip aborts"
        );
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
}
