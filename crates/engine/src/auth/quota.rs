use super::keys::KeyInfo;
use super::ratelimit::{RATE_STATE, rate_shard};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
const REQ_COUNT_TTL: Duration = Duration::from_secs(1);
type ReqCountMap = HashMap<(String, String), (i64, Instant)>;
static REQ_COUNT_CACHE: LazyLock<Mutex<ReqCountMap>> = LazyLock::new(|| Mutex::new(HashMap::new()));
fn wib_day() -> String {
    crate::domain::time::wib_today()
}
pub async fn count_requests_today(pool: &SqlitePool, key_id: String) -> i64 {
    let day = crate::domain::time::wib_today();
    let cache_key = (key_id.clone(), day.clone());
    if let Ok(map) = REQ_COUNT_CACHE.lock()
        && let Some((count, at)) = map.get(&cache_key)
        && at.elapsed() < REQ_COUNT_TTL
    {
        return *count;
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM usage_logs \
             WHERE key_id = ? AND timestamp >= ? AND provider_name != 'cache'",
    )
    .bind(&key_id)
    .bind(&day)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    if let Ok(mut map) = REQ_COUNT_CACHE.lock() {
        map.retain(|(_, d), (_, at)| d == &day && at.elapsed() < REQ_COUNT_TTL);
        map.insert(cache_key, (count, Instant::now()));
    }
    count
}
pub fn invalidate_request_count(key_id: &str) {
    if let Ok(mut map) = REQ_COUNT_CACHE.lock() {
        map.retain(|(id, _), _| id != key_id);
    }
}
pub async fn admit_request(
    k: &KeyInfo,
    db_used: i64,
    tokens_used: i64,
) -> Result<Option<Arc<QuotaLease>>, String> {
    let kid = k.id.clone();
    let idx = rate_shard(&kid);
    let mut guard = RATE_STATE[idx].write().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    if let Some(rpm) = k.rpm {
        if rpm <= 0 {
            return Err("rpm policy is zero".into());
        }
        let w = guard.window.entry(kid.clone()).or_default();
        w.retain(|&t| now - t < 60);
        if w.len() as i64 >= rpm {
            return Err(format!("RPM limit exceeded (max {})", rpm));
        }
    }
    if let Some(cc) = k.concurrency {
        if cc <= 0 {
            return Err("concurrency policy is zero".into());
        }
        let inf = guard.inflight.entry(kid.clone()).or_insert(0);
        if *inf >= cc {
            return Err(format!("Concurrency limit exceeded (max {})", cc));
        }
    }
    if let Some(q) = k.daily_quota {
        let d = wib_day();
        let r = guard
            .reserved
            .entry(kid.clone())
            .or_insert_with(|| (d.clone(), 0));
        if r.0 != d {
            *r = (d, 0);
        }
        if db_used + r.1 >= q {
            return Err(format!("Daily quota exhausted (max {})", q));
        }
    }
    if let Some(limit) = k.token_limit
        && tokens_used >= limit
    {
        return Err(format!(
            "Lifetime token budget reached: {tokens_used}/{limit} tokens."
        ));
    }
    if let Some(rpm) = k.rpm
        && rpm > 0
    {
        guard.window.entry(kid.clone()).or_default().push(now);
    }
    if let Some(cc) = k.concurrency
        && cc > 0
    {
        *guard.inflight.entry(kid.clone()).or_insert(0) += 1;
    }
    let mut quota_lease = None;
    if let Some(q) = k.daily_quota
        && q > 0
    {
        let d = wib_day();
        let r = guard
            .reserved
            .entry(kid.clone())
            .or_insert_with(|| (d.clone(), 0));
        if r.0 != d {
            *r = (d, 0);
        }
        r.1 += 1;
        quota_lease = Some(Arc::new(QuotaLease::new(kid.clone(), r.0.clone())));
    }
    Ok(quota_lease)
}

/// A daily-quota slot held from admission until its usage row commits. While
/// the row is buffered the slot stays reserved, so a second request cannot be
/// admitted against the same uncommitted usage.
#[derive(Debug)]
pub struct QuotaLease {
    key_id: String,
    day: String,
    released: AtomicBool,
}

impl QuotaLease {
    fn new(key_id: String, day: String) -> Self {
        Self {
            key_id,
            day,
            released: AtomicBool::new(false),
        }
    }

    pub async fn release(&self) {
        if self.released.swap(true, Ordering::SeqCst) {
            return;
        }
        release_quota_for_day(&self.key_id, &self.day).await;
    }
}

impl Drop for QuotaLease {
    fn drop(&mut self) {
        if self.released.swap(true, Ordering::SeqCst) {
            return;
        }
        let key_id = self.key_id.clone();
        let day = self.day.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                release_quota_for_day(&key_id, &day).await;
            });
        }
    }
}

async fn release_quota_for_day(key_id: &str, day: &str) {
    let mut guard = RATE_STATE[rate_shard(key_id)].write().await;
    if let Some(entry) = guard.reserved.get_mut(key_id)
        && entry.0 == day
    {
        entry.1 = (entry.1 - 1).max(0);
    }
}
#[derive(Debug, Default, Clone, Copy)]
pub struct RateSnapshot {
    pub rpm_limit: Option<i64>,
    pub rpm_remaining: Option<i64>,
    pub rpm_reset_secs: Option<i64>,
    pub token_limit: Option<i64>,
    pub tokens_used: Option<i64>,
}

/// Read-only view for response headers. It never waits for admission locks
/// beyond a shard read and never queries SQLite.
pub async fn rate_snapshot(k: &KeyInfo) -> RateSnapshot {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let guard = RATE_STATE[rate_shard(&k.id)].read().await;
    let mut snapshot = RateSnapshot {
        rpm_limit: k.rpm.filter(|value| *value > 0),
        token_limit: k.token_limit.filter(|value| *value > 0),
        tokens_used: guard.token_total.get(&k.id).copied(),
        ..Default::default()
    };
    if let Some(window) = guard.window.get(&k.id) {
        let oldest = window
            .iter()
            .copied()
            .filter(|stamp| now - *stamp < 60)
            .min();
        if let Some(limit) = snapshot.rpm_limit {
            let used = window.iter().filter(|stamp| now - **stamp < 60).count() as i64;
            snapshot.rpm_remaining = Some((limit - used).max(0));
            snapshot.rpm_reset_secs = oldest.map(|stamp| (60 - (now - stamp)).max(0));
        }
    }
    snapshot
}
pub async fn token_total_used(pool: &SqlitePool, key_id: String) -> i64 {
    let idx = rate_shard(&key_id);
    let mut guard = RATE_STATE[idx].write().await;
    if let Some(&v) = guard.token_total.get(&key_id) {
        return v;
    }
    // usage_daily outlives usage_logs, so it carries the lifetime total once
    // retention prunes the raw rows. The usage writer commits a raw row and its
    // rollup together, so a raw row counts only when its day has no rollup for
    // the key: never rolled up, or older than the rollup retention.
    let sum: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(tokens), 0) FROM ( \
         SELECT prompt_tokens + completion_tokens AS tokens FROM usage_daily \
             WHERE key_id = ? AND provider_name != 'cache' \
         UNION ALL \
         SELECT prompt_tokens + completion_tokens FROM usage_logs AS l \
             WHERE l.key_id = ? AND l.provider_name != 'cache' \
               AND NOT EXISTS (SELECT 1 FROM usage_daily AS d \
                               WHERE d.day = substr(l.timestamp, 1, 10) AND d.key_id = l.key_id))",
    )
    .bind(&key_id)
    .bind(&key_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    guard.token_total.insert(key_id, sum);
    sum
}
pub async fn add_token_usage(_pool: &SqlitePool, key_id: String, tokens: i64) {
    if tokens <= 0 {
        return;
    }
    let idx = rate_shard(&key_id);
    let mut guard = RATE_STATE[idx].write().await;
    // Only an already-loaded total can be incremented safely. Reloading from
    // usage_logs here would race the async usage writer: if the row was still
    // buffered the total is too low, and if it had just committed the delta is
    // added twice. A missing entry is initialized by token_total_used(), which
    // admission calls for every key that has a token limit.
    if let Some(total) = guard.token_total.get_mut(&key_id) {
        *total += tokens;
    }
}

/// Drop the cached lifetime total after a usage batch commits, so the next
/// admission reloads it from rows that are now durably written.
pub async fn invalidate_token_total(key_id: &str) {
    let mut guard = RATE_STATE[rate_shard(key_id)].write().await;
    guard.token_total.remove(key_id);
}
pub async fn release_request(id: String) {
    let mut guard = RATE_STATE[rate_shard(&id)].write().await;
    if let Some(v) = guard.inflight.get_mut(&id) {
        *v = (*v - 1).max(0);
    }
}
pub async fn invalidate() {
    super::keys::invalidate_key_cache().await;
}
