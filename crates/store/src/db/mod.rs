pub mod backup;
pub mod cache;
pub mod prices;
pub mod schema;
#[cfg(test)]
pub mod tests;
pub mod usage;
pub use backup::spawn_backups;
pub use cache::{
    cache_expiry_at, purge_response_cache, response_cache_bytes, response_cache_key_max_bytes,
    response_cache_max_bytes, response_cache_ttl_secs, spawn_cache_cleanup, spawn_wal_checkpoint,
};
pub use prices::{PriceEntry, delete_price, list_prices, price_at, set_price};
pub use schema::init_db;
#[cfg(any(test, feature = "test-support"))]
pub use usage::usage_flush;
pub use usage::usage_ingest;
pub use usage::{
    UsageRow, accounting_dropped_total, prune_usage_logs, spawn_usage_retention,
    usage_retention_days,
};

pub fn spawn_sqlite_maintenance(pool: sqlx::SqlitePool) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(24 * 3600));
        loop {
            tick.tick().await;
            let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
                .execute(&pool)
                .await;
            let _ = sqlx::query("PRAGMA optimize").execute(&pool).await;
            tracing::debug!("SQLite maintenance: checkpoint and optimize complete");
        }
    });
}

pub fn spawn_run_heartbeat(pool: sqlx::SqlitePool, run_id: String) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            tick.tick().await;
            if let Err(e) = crate::uptime::heartbeat(&pool, &run_id).await {
                tracing::warn!("uptime heartbeat failed: {e}");
            }
        }
    });
}
