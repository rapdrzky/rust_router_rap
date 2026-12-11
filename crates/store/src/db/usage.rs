use sqlx::SqlitePool;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::sync::mpsc::error::TrySendError;

const USAGE_FLUSH_DEADLINE: std::time::Duration = std::time::Duration::from_millis(100);
const USAGE_BATCH_ROWS: usize = 512;
const USAGE_CHANNEL_CAP: usize = 16_384;
/// Hard cap on rows a writer may hold while the database keeps refusing
/// them. Without it a permanent failure grows the buffer with every batch
/// until the process runs out of memory.
const USAGE_BUFFER_MAX_ROWS: usize = 50_000;
static ACCOUNTING_DROPPED: AtomicU64 = AtomicU64::new(0);
static ACCOUNTING_DROP_WARNED: AtomicBool = AtomicBool::new(false);
/// Usage rows dropped because the accounting channel was full. The request
/// path never waits for the writer; a full channel is a load-shedding signal.
pub fn accounting_dropped_total() -> u64 {
    ACCOUNTING_DROPPED.load(Ordering::Relaxed)
}
fn note_accounting_dropped() {
    note_accounting_dropped_n(1);
}
/// Counts `n` rows dropped at once. Shares the one-time warning with the
/// single-row path so a full channel and an overflowing buffer are reported
/// through the same signal.
fn note_accounting_dropped_n(n: u64) {
    if n == 0 {
        return;
    }
    ACCOUNTING_DROPPED.fetch_add(n, Ordering::Relaxed);
    if !ACCOUNTING_DROP_WARNED.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            "Accounting channel is full; dropping usage rows. \
             Further drops are counted in accounting_dropped_total."
        );
    }
}
/// Attempts to deliver a batch before giving up. The batch is only cleared
/// after a successful commit, so a persistent database failure keeps the
/// rows buffered for the next flush instead of silently under-counting
/// usage and cost.
const USAGE_RETRY_ATTEMPTS: u32 = 4;
const USAGE_RETRY_BASE_DELAY: std::time::Duration = std::time::Duration::from_millis(20);
const USAGE_RETRY_MAX_DELAY: std::time::Duration = std::time::Duration::from_secs(1);
#[derive(Clone)]
pub struct UsageRow {
    pub id: String,
    pub timestamp: String,
    pub model_requested: String,
    pub model_actual: String,
    pub provider_name: String,
    pub provider_id: Option<String>,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_tokens: i64,
    pub reasoning_tokens: i64,
    pub cost_micro_usd: i64,
    pub usage_estimated: i64,
    pub quota_lease: Option<std::sync::Arc<engine::auth::QuotaLease>>,
    pub latency_ms: i64,
    pub ttft_ms: Option<i64>,
    pub status_code: i64,
    pub error_message: Option<String>,
    pub client_name: Option<String>,
    pub key_id: Option<String>,
    pub client_ip: Option<String>,
    pub user_ip: Option<String>,
    pub connection: Option<String>,
    pub is_stream: i64,
    pub client_region: Option<String>,
    pub tag: Option<String>,
    /// Sanitized JSON array of provider attempts (`provider`, `outcome`,
    /// `status`) so the logs page can explain a fallback chain.
    pub attempts: Option<String>,
}
const USAGE_INSERT_SQL: &str = "INSERT INTO usage_logs (id, timestamp, model_requested, model_actual, provider_name, provider_id, prompt_tokens, completion_tokens, cached_tokens, reasoning_tokens, latency_ms, ttft_ms, status_code, error_message, client_name, key_id, client_ip, user_ip, connection, is_stream, client_region, cost_micro_usd, usage_estimated, tag, attempts) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
fn bind_usage_row<'q>(
    row: &'q UsageRow,
) -> sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    sqlx::query(USAGE_INSERT_SQL)
        .bind(&row.id)
        .bind(&row.timestamp)
        .bind(&row.model_requested)
        .bind(&row.model_actual)
        .bind(&row.provider_name)
        .bind(&row.provider_id)
        .bind(row.prompt_tokens)
        .bind(row.completion_tokens)
        .bind(row.cached_tokens)
        .bind(row.reasoning_tokens)
        .bind(row.latency_ms)
        .bind(row.ttft_ms)
        .bind(row.status_code)
        .bind(&row.error_message)
        .bind(&row.client_name)
        .bind(&row.key_id)
        .bind(&row.client_ip)
        .bind(&row.user_ip)
        .bind(&row.connection)
        .bind(row.is_stream)
        .bind(&row.client_region)
        .bind(row.cost_micro_usd)
        .bind(row.usage_estimated)
        .bind(&row.tag)
        .bind(&row.attempts)
}
enum UsageWriterMsg {
    Row(Box<UsageRow>),
    #[cfg(any(test, feature = "test-support"))]
    Flush(tokio::sync::oneshot::Sender<()>),
    /// Flushes what is buffered, answers, and stops the writer.
    Close(tokio::sync::oneshot::Sender<()>),
}
type UsageWriterSender = tokio::sync::mpsc::Sender<UsageWriterMsg>;
type UsageWriterMap = std::collections::HashMap<usize, UsageWriterEntry>;
struct UsageWriterEntry {
    /// Identity of the pool this writer serves. A `Weak` rather than the pool
    /// itself so the registry never keeps a dropped database alive, and so a
    /// new pool landing on a recycled address is not mistaken for the old one.
    pool: std::sync::Weak<SqlitePool>,
    tx: UsageWriterSender,
}
static USAGE_WRITERS: std::sync::LazyLock<std::sync::Mutex<UsageWriterMap>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// Drops entries whose pool is gone. Their writer sees the closed channel,
/// discards anything still buffered, and exits.
fn prune_dead_writers(map: &mut UsageWriterMap) {
    map.retain(|_, entry| entry.pool.strong_count() > 0);
}

/// Registered writer that still serves this very pool allocation.
#[cfg(any(test, feature = "test-support"))]
fn live_writer(pool: &engine::SharedState, map: &mut UsageWriterMap) -> Option<UsageWriterSender> {
    let weak = Arc::downgrade(pool);
    let addr = Arc::as_ptr(pool) as usize;
    map.get(&addr)
        .filter(|entry| entry.pool.ptr_eq(&weak) && entry.pool.strong_count() > 0)
        .map(|entry| entry.tx.clone())
}

fn usage_writer_for(pool: &engine::SharedState) -> UsageWriterSender {
    let weak = Arc::downgrade(pool);
    let addr = Arc::as_ptr(pool) as usize;
    let (tx, rx) = tokio::sync::mpsc::channel::<UsageWriterMsg>(USAGE_CHANNEL_CAP);
    let mut map = USAGE_WRITERS.lock().unwrap_or_else(|e| e.into_inner());
    prune_dead_writers(&mut map);
    if let Some(existing) = map.get(&addr)
        && existing.pool.ptr_eq(&weak)
    {
        return existing.tx.clone();
    }
    tokio::spawn(usage_writer_task(addr, weak.clone(), tx.clone(), rx));
    map.insert(
        addr,
        UsageWriterEntry {
            pool: weak,
            tx: tx.clone(),
        },
    );
    tx
}
/// Drops the oldest buffered rows until at most `cap` remain and returns how
/// many were discarded. Keeping the youngest rows means the freshest usage,
/// cost, and their quota leases survive a long outage; the dropped rows
/// release their leases through `QuotaLease::drop` like any shed row.
fn trim_usage_buffer(buf: &mut Vec<UsageRow>, cap: usize) -> usize {
    if buf.len() <= cap {
        return 0;
    }
    let excess = buf.len() - cap;
    buf.drain(..excess);
    excess
}
async fn usage_flush_batch(pool: &sqlx::SqlitePool, buf: &mut Vec<UsageRow>) {
    if buf.is_empty() {
        return;
    }
    let count = buf.len();
    match flush_batch_once(pool, buf).await {
        Ok(()) => mark_committed(buf).await,
        Err(e) => {
            // Keep the batch: dropping it silently makes usage/cost/quotas
            // under-count and is unrecoverable. Retrying briefly covers the
            // common transient causes (SQLITE_BUSY, lock held by a backup);
            // beyond that the rows wait for the next flush, and the count is
            // logged so a persistent failure is visible.
            let mut delay = USAGE_RETRY_BASE_DELAY;
            for attempt in 2..=USAGE_RETRY_ATTEMPTS {
                tracing::warn!(
                    "usage batch failed (attempt {attempt}/{}): {e}",
                    USAGE_RETRY_ATTEMPTS
                );
                tokio::time::sleep(delay).await;
                delay = std::cmp::min(delay * 2, USAGE_RETRY_MAX_DELAY);
                match flush_batch_once(pool, buf).await {
                    Ok(()) => {
                        mark_committed(buf).await;
                        tracing::warn!("usage batch committed on retry: {count} rows");
                        return;
                    }
                    Err(e) => tracing::warn!("usage retry failed: {e}"),
                }
            }
            tracing::error!(
                "usage batch still failing after {USAGE_RETRY_ATTEMPTS} attempts, {count} rows held in memory: {e}"
            );
            // A permanently unavailable database must not grow this buffer
            // without bound: keep the newest rows and shed the rest, counting
            // them as dropped.
            let dropped = trim_usage_buffer(buf, USAGE_BUFFER_MAX_ROWS);
            if dropped > 0 {
                note_accounting_dropped_n(dropped as u64);
                tracing::error!(
                    "usage buffer exceeded {USAGE_BUFFER_MAX_ROWS} rows, dropped {dropped} oldest rows"
                );
            }
        }
    }
}

async fn flush_batch_once(
    pool: &sqlx::SqlitePool,
    buf: &mut [UsageRow],
) -> Result<(), sqlx::Error> {
    let mut tx = super::begin_write(pool).await?;
    for row in buf.iter() {
        bind_usage_row(row).execute(&mut *tx).await?;
        let day = row.timestamp.get(..10).unwrap_or(row.timestamp.as_str());
        let key_id = row.key_id.as_deref().unwrap_or("");
        sqlx::query(
            "INSERT INTO usage_daily                  (day, key_id, provider_name, model, requests, prompt_tokens, completion_tokens, cached_tokens, cost_micro_usd)                  VALUES (?, ?, ?, ?, 1, ?, ?, ?, ?)                  ON CONFLICT(day, key_id, provider_name, model) DO UPDATE SET                    requests = requests + 1,                    prompt_tokens = prompt_tokens + excluded.prompt_tokens,                    completion_tokens = completion_tokens + excluded.completion_tokens,                    cached_tokens = cached_tokens + excluded.cached_tokens,                    cost_micro_usd = cost_micro_usd + excluded.cost_micro_usd",
        )
        .bind(day)
        .bind(key_id)
        .bind(&row.provider_name)
        .bind(&row.model_actual)
        .bind(row.prompt_tokens)
        .bind(row.completion_tokens)
        .bind(row.cached_tokens)
        .bind(row.cost_micro_usd)
        .execute(&mut *tx)
        .await?;
        if let Some(kid) = row.key_id.as_deref() {
            sqlx::query("UPDATE api_keys SET last_used_at = ? WHERE id = ?")
                .bind(&row.timestamp)
                .bind(kid)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await
}

async fn mark_committed(buf: &mut Vec<UsageRow>) {
    let mut touched: Vec<String> = Vec::new();
    for row in buf.iter() {
        if let Some(kid) = row.key_id.as_deref()
            && !touched.iter().any(|k| k == kid)
        {
            touched.push(kid.to_string());
        }
    }
    for kid in touched {
        engine::auth::invalidate_request_count(&kid);
        engine::auth::invalidate_token_total(&kid).await;
    }
    // Release quota slots only after the committed rows are visible to the
    // request-count query, otherwise a stale count plus a released slot lets
    // one extra request through.
    let leases: Vec<std::sync::Arc<engine::auth::QuotaLease>> = buf
        .iter()
        .filter_map(|row| row.quota_lease.clone())
        .collect();
    for lease in leases {
        lease.release().await;
    }
    buf.clear();
}
/// Flushes `buf` through the pool the writer was registered for. A writer
/// whose pool was dropped discards its buffer instead of resurrecting a
/// database nothing points at anymore.
async fn flush_buffered(pool: &std::sync::Weak<SqlitePool>, buf: &mut Vec<UsageRow>) {
    if buf.is_empty() {
        return;
    }
    match pool.upgrade() {
        Some(pool) => usage_flush_batch(&pool, buf).await,
        None => {
            tracing::debug!(
                "usage writer pool dropped, discarding {} buffered rows",
                buf.len()
            );
            buf.clear();
        }
    }
}

/// Takes everything already queued behind a flush/close marker. These rows
/// were sent before the registry stopped handing out this writer, so they must
/// not be dropped on shutdown.
fn drain_queued_rows(
    rx: &mut tokio::sync::mpsc::Receiver<UsageWriterMsg>,
    buf: &mut Vec<UsageRow>,
) {
    while let Ok(msg) = rx.try_recv() {
        match msg {
            UsageWriterMsg::Row(row) => buf.push(*row),
            #[cfg(any(test, feature = "test-support"))]
            UsageWriterMsg::Flush(ack) => {
                let _ = ack.send(());
            }
            UsageWriterMsg::Close(ack) => {
                let _ = ack.send(());
            }
        }
    }
}

async fn usage_writer_task(
    addr: usize,
    pool: std::sync::Weak<SqlitePool>,
    sender: UsageWriterSender,
    mut rx: tokio::sync::mpsc::Receiver<UsageWriterMsg>,
) {
    let mut buf: Vec<UsageRow> = Vec::with_capacity(USAGE_BATCH_ROWS);
    let mut stopping = false;
    while !stopping {
        let first = match rx.recv().await {
            None => break,
            Some(UsageWriterMsg::Row(row)) => *row,
            #[cfg(any(test, feature = "test-support"))]
            Some(UsageWriterMsg::Flush(ack)) => {
                flush_buffered(&pool, &mut buf).await;
                let _ = ack.send(());
                continue;
            }
            Some(UsageWriterMsg::Close(ack)) => {
                drain_queued_rows(&mut rx, &mut buf);
                flush_buffered(&pool, &mut buf).await;
                let _ = ack.send(());
                break;
            }
        };
        buf.push(first);
        let mut flush_ack: Option<tokio::sync::oneshot::Sender<()>> = None;
        while buf.len() < USAGE_BATCH_ROWS {
            match tokio::time::timeout(USAGE_FLUSH_DEADLINE, rx.recv()).await {
                Err(_elapsed) => break,
                Ok(None) => {
                    stopping = true;
                    break;
                }
                Ok(Some(UsageWriterMsg::Row(row))) => buf.push(*row),
                #[cfg(any(test, feature = "test-support"))]
                Ok(Some(UsageWriterMsg::Flush(ack))) => {
                    flush_ack = Some(ack);
                    break;
                }
                Ok(Some(UsageWriterMsg::Close(ack))) => {
                    drain_queued_rows(&mut rx, &mut buf);
                    flush_ack = Some(ack);
                    stopping = true;
                    break;
                }
            }
        }
        flush_buffered(&pool, &mut buf).await;
        if let Some(ack) = flush_ack {
            let _ = ack.send(());
        }
    }
    flush_buffered(&pool, &mut buf).await;
    let mut map = USAGE_WRITERS.lock().unwrap_or_else(|e| e.into_inner());
    if map
        .get(&addr)
        .is_some_and(|entry| entry.tx.same_channel(&sender))
    {
        map.remove(&addr);
    }
}
pub async fn usage_ingest(pool: &engine::SharedState, row: UsageRow) -> Result<(), sqlx::Error> {
    let writer = usage_writer_for(pool);
    match writer.try_send(UsageWriterMsg::Row(Box::new(row))) {
        Ok(()) => Ok(()),
        Err(TrySendError::Full(_)) => {
            // The request path must never wait for the accounting writer. A
            // full channel means the database is behind; shed the row and
            // expose the loss through the metric.
            note_accounting_dropped();
            Ok(())
        }
        Err(TrySendError::Closed(msg)) => match msg {
            UsageWriterMsg::Row(row) => {
                tracing::debug!("usage writer unreachable, inserting directly");
                insert_usage_row(pool, &row).await
            }
            #[cfg(any(test, feature = "test-support"))]
            UsageWriterMsg::Flush(ack) => {
                let _ = ack.send(());
                Ok(())
            }
            UsageWriterMsg::Close(ack) => {
                let _ = ack.send(());
                Ok(())
            }
        },
    }
}
#[cfg(any(test, feature = "test-support"))]
pub async fn usage_flush(pool: &engine::SharedState) {
    let tx = live_writer(
        pool,
        &mut USAGE_WRITERS.lock().unwrap_or_else(|e| e.into_inner()),
    );
    if let Some(tx) = tx {
        let (ack, done) = tokio::sync::oneshot::channel();
        if tx.send(UsageWriterMsg::Flush(ack)).await.is_ok() {
            let _ = done.await;
        }
    }
}

/// Flushes everything buffered and stops the writer. Called during shutdown,
/// before the runtime and the pool are dropped, so queued usage rows survive a
/// SIGTERM instead of vanishing with the process.
pub async fn usage_close(pool: &engine::SharedState) {
    let weak = Arc::downgrade(pool);
    let addr = Arc::as_ptr(pool) as usize;
    let tx = {
        let mut map = USAGE_WRITERS.lock().unwrap_or_else(|e| e.into_inner());
        match map.get(&addr) {
            Some(entry) if entry.pool.ptr_eq(&weak) => map.remove(&addr).map(|entry| entry.tx),
            _ => None,
        }
    };
    let Some(tx) = tx else { return };
    let (ack, done) = tokio::sync::oneshot::channel();
    if tx.send(UsageWriterMsg::Close(ack)).await.is_ok() {
        let _ = done.await;
    }
}
async fn insert_usage_row(pool: &engine::SharedState, row: &UsageRow) -> Result<(), sqlx::Error> {
    let key_id = if row.key_id.is_some() {
        row.key_id.clone()
    } else {
        sqlx::query_scalar::<_, String>("SELECT id FROM api_keys WHERE name = ? LIMIT 1")
            .bind(&row.client_name)
            .fetch_one(&**pool)
            .await
            .ok()
    };
    let mut row_mut = row.clone();
    row_mut.key_id = key_id;
    bind_usage_row(&row_mut).execute(&**pool).await?;
    let day = row_mut
        .timestamp
        .get(..10)
        .unwrap_or(row_mut.timestamp.as_str());
    let key_id = row_mut.key_id.as_deref().unwrap_or("");
    let _ = sqlx::query(
        "INSERT INTO usage_daily \
         (day, key_id, provider_name, model, requests, prompt_tokens, completion_tokens, cached_tokens, cost_micro_usd) \
         VALUES (?, ?, ?, ?, 1, ?, ?, ?, ?) \
         ON CONFLICT(day, key_id, provider_name, model) DO UPDATE SET \
           requests = requests + 1, \
           prompt_tokens = prompt_tokens + excluded.prompt_tokens, \
           completion_tokens = completion_tokens + excluded.completion_tokens, \
           cached_tokens = cached_tokens + excluded.cached_tokens, \
           cost_micro_usd = cost_micro_usd + excluded.cost_micro_usd",
    )
    .bind(day)
    .bind(key_id)
    .bind(&row_mut.provider_name)
    .bind(&row_mut.model_actual)
    .bind(row_mut.prompt_tokens)
    .bind(row_mut.completion_tokens)
    .bind(row_mut.cached_tokens)
    .bind(row_mut.cost_micro_usd)
    .execute(&**pool)
    .await;
    if let Some(kid) = row_mut.key_id.as_deref() {
        engine::auth::invalidate_request_count(kid);
        engine::auth::invalidate_token_total(kid).await;
    }
    if let Some(lease) = &row.quota_lease {
        lease.release().await;
    }
    Ok(())
}
pub async fn usage_retention_days(pool: &SqlitePool) -> i64 {
    crate::gateway_settings::resolve_i64(&Arc::new(pool.clone()), "usage_retention_days").await
}
/// Raw rows go in bounded chunks so a large backlog never holds the write
/// connection for a long transaction.
const USAGE_PRUNE_CHUNK: i64 = 5_000;
/// Daily rollups are the long-term history (13 months per the product spec)
/// and outlive the raw rows by far.
const USAGE_DAILY_RETENTION_DAYS: i64 = 395;

pub async fn prune_usage_logs(pool: &SqlitePool, days: i64) -> Result<u64, sqlx::Error> {
    if days <= 0 {
        return Ok(0);
    }
    let mut deleted = 0u64;
    loop {
        let res = sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM usage_logs WHERE rowid IN \
             (SELECT rowid FROM usage_logs WHERE timestamp < datetime({}, '-{days} days') \
              LIMIT {USAGE_PRUNE_CHUNK})",
            engine::domain::time::WIB_NOW
        )))
        .execute(pool)
        .await?;
        deleted += res.rows_affected();
        if res.rows_affected() == 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM usage_daily WHERE day < date({}, '-{USAGE_DAILY_RETENTION_DAYS} days')",
        engine::domain::time::WIB_NOW
    )))
    .execute(pool)
    .await?;
    Ok(deleted)
}
pub fn spawn_usage_retention(pool: SqlitePool) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
        loop {
            interval.tick().await;
            let days = usage_retention_days(&pool).await;
            if days <= 0 {
                continue;
            }
            match prune_usage_logs(&pool, days).await {
                Ok(n) if n > 0 => {
                    tracing::info!("Usage retention: dropped {n} rows older than {days} days");
                }
                Ok(_) => {}
                Err(e) => tracing::error!("Usage retention sweep failed: {e}"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn temp_pool(tag: &str) -> (std::path::PathBuf, SqlitePool) {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-usage-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = crate::db::init_db(dir.join("test.db").to_str().unwrap())
            .await
            .unwrap();
        (dir, pool)
    }

    fn sample_row(id: &str, timestamp: &str) -> UsageRow {
        UsageRow {
            id: id.to_string(),
            timestamp: timestamp.to_string(),
            model_requested: "m1".to_string(),
            model_actual: "m1".to_string(),
            provider_name: "openai".to_string(),
            provider_id: Some("p1".to_string()),
            prompt_tokens: 1_000_000,
            completion_tokens: 0,
            cached_tokens: 0,
            reasoning_tokens: 0,
            cost_micro_usd: 0,
            usage_estimated: 0,
            quota_lease: None,
            latency_ms: 1,
            ttft_ms: None,
            status_code: 200,
            error_message: None,
            client_name: None,
            key_id: None,
            client_ip: None,
            user_ip: None,
            connection: None,
            is_stream: 0,
            client_region: None,
            tag: None,
            attempts: None,
        }
    }

    #[tokio::test]
    async fn usage_commit_releases_daily_quota_lease() {
        use engine::auth::{KeyInfo, admit_request, count_requests_today};
        let (dir, pool) = temp_pool("quota-lease").await;
        let shared: engine::SharedState = Arc::new(pool.clone());
        let key = KeyInfo {
            id: format!("quota-usage-{}", std::process::id()),
            name: "quota-usage".to_string(),
            daily_quota: Some(1),
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: vec![],
            models: vec![],
            key_prefix: None,
            sealed: true,
        };
        let lease = admit_request(&key, 0, 0)
            .await
            .expect("first request must be admitted")
            .expect("daily quota must return a lease");
        let today = engine::domain::time::wib_today();
        let mut row = sample_row("quota-lease-row", &format!("{today} 00:00:00"));
        row.key_id = Some(key.id.clone());
        row.quota_lease = Some(lease);
        usage_ingest(&shared, row).await.unwrap();
        assert!(
            admit_request(&key, 0, 0).await.is_err(),
            "buffered usage must keep its quota slot reserved"
        );
        usage_flush(&shared).await;
        let committed = count_requests_today(&pool, key.id.clone()).await;
        assert_eq!(committed, 1, "the usage row must be counted after commit");
        assert!(
            admit_request(&key, committed, 0).await.is_err(),
            "the committed row must still enforce the daily quota"
        );
        let next = admit_request(&key, 0, 0)
            .await
            .expect("the committed slot must be released");
        if let Some(next) = next {
            next.release().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn flush_retries_instead_of_losing_rows() {
        let (dir, pool) = temp_pool("retry").await;
        let shared: engine::SharedState = Arc::new(pool.clone());
        // Force the first transaction to fail: a locked database is the
        // realistic case (maintenance task, backup, writer retry).
        sqlx::query(
            "CREATE TRIGGER fail_insert BEFORE INSERT ON usage_logs \
             BEGIN SELECT RAISE(ABORT, 'boom'); END;",
        )
        .execute(&pool)
        .await
        .unwrap();

        usage_ingest(&shared, sample_row("lost", "2026-01-01 00:00:00"))
            .await
            .unwrap();
        usage_flush(&shared).await;

        let still: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs WHERE id = 'lost'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(still, 0, "the trigger still rejects the row");

        sqlx::query("DROP TRIGGER fail_insert")
            .execute(&pool)
            .await
            .unwrap();
        usage_flush(&shared).await;

        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs WHERE id = 'lost'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, 1, "retry after the transient failure must persist");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn flush_keeps_buffered_rows_after_permanent_failure() {
        let (dir, pool) = temp_pool("permanently-failing").await;
        let shared: engine::SharedState = Arc::new(pool.clone());
        sqlx::query(
            "CREATE TRIGGER fail_insert BEFORE INSERT ON usage_logs \
             BEGIN SELECT RAISE(ABORT, 'boom'); END;",
        )
        .execute(&pool)
        .await
        .unwrap();

        usage_ingest(&shared, sample_row("row", "2026-01-01 00:00:00"))
            .await
            .unwrap();
        usage_flush(&shared).await;
        usage_flush(&shared).await;

        // The row is still buffered, not dropped: a later flush after the
        // trigger is dropped must deliver it.
        sqlx::query("DROP TRIGGER fail_insert")
            .execute(&pool)
            .await
            .unwrap();
        usage_flush(&shared).await;
        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs WHERE id = 'row'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, 1, "permanent failure must retain the row");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn retention_deletes_logs_in_bounded_chunks() {
        let (dir, pool) = temp_pool("chunks").await;
        let victims = USAGE_PRUNE_CHUNK + 1;
        sqlx::query(
            "INSERT INTO usage_logs (id, timestamp, prompt_tokens, completion_tokens) \
             WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < ?) \
             SELECT 'old-' || n, '2020-01-01 00:00:00', 1, 1 FROM c",
        )
        .bind(victims)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO usage_logs (id, timestamp, prompt_tokens, completion_tokens) \
             VALUES ('new', ?, 1, 1)",
        )
        .bind(engine::domain::time::now_wib())
        .execute(&pool)
        .await
        .unwrap();
        let deleted = prune_usage_logs(&pool, 30).await.unwrap();
        assert_eq!(deleted, victims as u64, "every expired chunk must be swept");
        let left: Vec<String> = sqlx::query_scalar("SELECT id FROM usage_logs")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(left, vec!["new".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn daily_rollups_outlive_raw_logs_by_thirteen_months() {
        let (dir, pool) = temp_pool("daily").await;
        sqlx::query(
            "INSERT INTO usage_daily (day, key_id, provider_name, model, requests) VALUES \
             (date('now', '+7 hours', '-400 days'), 'k', 'p', 'm', 1), \
             (date('now', '+7 hours', '-100 days'), 'k', 'p', 'm', 1), \
             (date('now', '+7 hours', '-30 days'), 'k', 'p', 'm', 1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        prune_usage_logs(&pool, 30).await.unwrap();
        let days: Vec<String> = sqlx::query_scalar("SELECT day FROM usage_daily ORDER BY day")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(
            days.len(),
            2,
            "only the rollup past the 13-month window goes: {days:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_full_accounting_channel_drops_without_blocking() {
        let (dir, pool) = temp_pool("full-channel").await;
        let shared: engine::SharedState = Arc::new(pool.clone());
        let (tx, rx) = tokio::sync::mpsc::channel::<UsageWriterMsg>(1);
        tx.send(UsageWriterMsg::Row(Box::new(sample_row(
            "blocker",
            "2026-01-01 00:00:00",
        ))))
        .await
        .unwrap();
        {
            let mut map = USAGE_WRITERS.lock().unwrap_or_else(|e| e.into_inner());
            map.insert(
                Arc::as_ptr(&shared) as usize,
                UsageWriterEntry {
                    pool: Arc::downgrade(&shared),
                    tx,
                },
            );
        }
        let before = accounting_dropped_total();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            usage_ingest(&shared, sample_row("dropped", "2026-01-01 00:00:00")),
        )
        .await;
        {
            let mut map = USAGE_WRITERS.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(&(Arc::as_ptr(&shared) as usize));
        }
        assert!(
            result.is_ok(),
            "usage_ingest must not wait for accounting channel capacity"
        );
        result.unwrap().unwrap();
        assert!(
            accounting_dropped_total() > before,
            "a full channel must increment the dropped-row metric"
        );
        drop(rx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn recreated_pool_never_writes_through_a_dead_writer() {
        let (dir_a, pool_a) = temp_pool("stale-a").await;
        let (dir_b, pool_b) = temp_pool("stale-b").await;
        let first: engine::SharedState = Arc::new(pool_a.clone());
        usage_ingest(&first, sample_row("first", "2026-01-01 00:00:00"))
            .await
            .unwrap();
        usage_flush(&first).await;
        let dead = Arc::downgrade(&first);
        drop(first);

        let second: engine::SharedState = Arc::new(pool_b.clone());
        // Park the dead entry on the new pool's address, which is what an
        // allocator reuse of the address used to look like.
        {
            let mut map = USAGE_WRITERS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = map.remove(&(std::sync::Weak::as_ptr(&dead) as usize)) {
                map.insert(Arc::as_ptr(&second) as usize, entry);
            }
        }

        usage_ingest(&second, sample_row("second", "2026-01-02 00:00:00"))
            .await
            .unwrap();
        usage_flush(&second).await;

        let in_old: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs WHERE id = 'second'")
            .fetch_one(&pool_a)
            .await
            .unwrap();
        let in_new: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs WHERE id = 'second'")
            .fetch_one(&pool_b)
            .await
            .unwrap();
        assert_eq!(
            in_old, 0,
            "a dead writer must never take rows for a new pool"
        );
        assert_eq!(in_new, 1, "the fresh pool gets its own writer");
        usage_close(&second).await;
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[tokio::test]
    async fn close_flushes_rows_still_buffered() {
        let (dir, pool) = temp_pool("close").await;
        let shared: engine::SharedState = Arc::new(pool.clone());
        usage_ingest(&shared, sample_row("buffered", "2026-01-01 00:00:00"))
            .await
            .unwrap();
        usage_close(&shared).await;
        let stored: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs WHERE id = 'buffered'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored, 1, "shutdown must flush the buffered row");

        usage_ingest(&shared, sample_row("after", "2026-01-01 00:01:00"))
            .await
            .unwrap();
        usage_flush(&shared).await;
        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, 2, "ingest still works after the writer was closed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn attempts_json_is_bound_into_the_usage_row() {
        let (dir, pool) = temp_pool("attempts").await;
        let shared: engine::SharedState = Arc::new(pool.clone());
        let mut row = sample_row("chain", "2026-01-01 00:00:00");
        row.attempts = Some(
            r#"[{"provider":"openai","outcome":"retryable","status":500},{"provider":"anthropic","outcome":"ok","status":200}]"#
                .to_string(),
        );
        usage_ingest(&shared, row).await.unwrap();
        usage_flush(&shared).await;
        let stored: Option<String> =
            sqlx::query_scalar("SELECT attempts FROM usage_logs WHERE id = 'chain'")
                .fetch_one(&pool)
                .await
                .unwrap();
        let stored = stored.expect("attempts column must be populated");
        let parsed: serde_json::Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(parsed.as_array().map(Vec::len), Some(2));
        assert_eq!(parsed[0]["provider"], "openai");
        assert_eq!(parsed[1]["outcome"], "ok");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trim_usage_buffer_keeps_newest_rows_and_counts_drops() {
        let mut buf = vec![
            sample_row("oldest", "2026-01-01 00:00:00"),
            sample_row("middle", "2026-01-01 00:01:00"),
            sample_row("newest", "2026-01-01 00:02:00"),
        ];
        let before = accounting_dropped_total();
        let dropped = trim_usage_buffer(&mut buf, 2);
        note_accounting_dropped_n(dropped as u64);
        assert_eq!(dropped, 1);
        assert_eq!(buf.len(), 2);
        assert_eq!(buf[0].id, "middle");
        assert_eq!(buf[1].id, "newest");
        // Other tests in this binary bump the global counter concurrently, so
        // only the delta direction is asserted.
        assert!(accounting_dropped_total() > before);
        assert_eq!(
            trim_usage_buffer(&mut buf, 2),
            0,
            "under the cap is a no-op"
        );
        assert_eq!(buf.len(), 2);
    }
}
