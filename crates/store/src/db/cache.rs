use sqlx::SqlitePool;
use std::sync::Arc;
pub async fn response_cache_max_bytes(pool: &SqlitePool) -> i64 {
    let mb = crate::gateway_settings::resolve_i64(&Arc::new(pool.clone()), "cache_max_mb").await;
    mb * 1024 * 1024
}
pub async fn response_cache_key_max_bytes(pool: &SqlitePool) -> i64 {
    let mb =
        crate::gateway_settings::resolve_i64(&Arc::new(pool.clone()), "cache_key_max_mb").await;
    mb * 1024 * 1024
}
pub async fn response_cache_ttl_secs(pool: &SqlitePool) -> i64 {
    crate::gateway_settings::resolve_i64(&Arc::new(pool.clone()), "cache_ttl_secs").await
}
pub fn cache_expiry_at(ttl_secs: i64) -> Option<String> {
    (ttl_secs > 0).then(|| {
        (chrono::Utc::now() + chrono::Duration::seconds(ttl_secs))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    })
}
pub async fn purge_expired_response_cache(pool: &SqlitePool) -> u64 {
    sqlx::query(
        "DELETE FROM response_cache \
         WHERE expires_at IS NOT NULL AND expires_at <= CURRENT_TIMESTAMP",
    )
    .execute(pool)
    .await
    .map(|r| r.rows_affected())
    .unwrap_or(0)
}
pub async fn purge_orphan_response_cache(pool: &SqlitePool) {
    let _ = sqlx::query("DELETE FROM response_cache WHERE key_id IS NULL")
        .execute(pool)
        .await;
}
async fn evict_lru_for_key(pool: &SqlitePool, key_id: &str, cap: i64) -> usize {
    let used: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(LENGTH(response_json)), 0) FROM response_cache WHERE key_id = ?",
    )
    .bind(key_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    if used <= cap {
        return 0;
    }
    let mut over = used;
    let mut doomed: Vec<String> = Vec::new();
    if let Ok(rows) = sqlx::query_as::<_, (String, i64)>(
        "SELECT key, LENGTH(response_json) FROM response_cache WHERE key_id = ? \
         ORDER BY COALESCE(last_used_at, created_at) ASC",
    )
    .bind(key_id)
    .fetch_all(pool)
    .await
    {
        for (key, size) in rows {
            if over <= cap {
                break;
            }
            doomed.push(key);
            over -= size;
        }
    }
    delete_rows(pool, &doomed).await
}
async fn delete_rows(pool: &SqlitePool, keys: &[String]) -> usize {
    let mut evicted = 0usize;
    for chunk in keys.chunks(500) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!("DELETE FROM response_cache WHERE key IN ({placeholders})");
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
        for key in chunk {
            q = q.bind(key);
        }
        match q.execute(pool).await {
            Ok(r) => evicted += r.rows_affected() as usize,
            Err(e) => tracing::error!("response-cache eviction batch failed: {e}"),
        }
    }
    evicted
}
pub async fn evict_response_cache_over_cap(pool: &SqlitePool) {
    let expired = purge_expired_response_cache(pool).await;
    if expired > 0 {
        tracing::info!("response-cache TTL purge removed {expired} expired rows");
    }
    let key_cap = response_cache_key_max_bytes(pool).await;
    let keys: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT key_id FROM response_cache WHERE key_id IS NOT NULL")
            .fetch_all(pool)
            .await
            .unwrap_or_default();
    for key_id in &keys {
        let evicted = evict_lru_for_key(pool, key_id, key_cap).await;
        if evicted > 0 {
            tracing::info!(
                "response-cache per-key cap exceeded for key {key_id} ({key_cap} bytes); evicted {evicted} least-recently-used rows"
            );
        }
    }
    let cap = response_cache_max_bytes(pool).await;
    let (used, _) = response_cache_bytes(pool).await;
    if used <= cap {
        return;
    }
    let mut over = used;
    let mut doomed: Vec<String> = Vec::new();
    if let Ok(rows) = sqlx::query_as::<_, (String, i64)>(
        "SELECT key, LENGTH(response_json) FROM response_cache \
         ORDER BY COALESCE(last_used_at, created_at) ASC",
    )
    .fetch_all(pool)
    .await
    {
        for (key, size) in rows {
            if over <= cap {
                break;
            }
            doomed.push(key);
            over -= size;
        }
    }
    let evicted = delete_rows(pool, &doomed).await;
    if evicted > 0 {
        tracing::info!(
            "response-cache global cap exceeded ({used} > {cap} bytes); evicted {evicted} least-recently-used rows"
        );
    }
}
pub fn spawn_cache_cleanup(pool: SqlitePool) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(15 * 60));
        loop {
            interval.tick().await;
            evict_response_cache_over_cap(&pool).await;
        }
    });
}
pub fn spawn_wal_checkpoint(pool: SqlitePool) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(300));
        loop {
            interval.tick().await;
            if let Err(e) = sqlx::query("PRAGMA wal_checkpoint(PASSIVE)")
                .execute(&pool)
                .await
            {
                tracing::error!("WAL checkpoint failed: {e}");
            }
        }
    });
}
pub async fn response_cache_bytes(pool: &SqlitePool) -> (i64, i64) {
    let (bytes, rows): (Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT COALESCE(SUM(LENGTH(response_json)), 0), COUNT(*) FROM response_cache",
    )
    .fetch_one(pool)
    .await
    .unwrap_or((Some(0), Some(0)));
    (bytes.unwrap_or(0), rows.unwrap_or(0))
}
pub async fn purge_response_cache(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
    let res = sqlx::query("DELETE FROM response_cache")
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}
