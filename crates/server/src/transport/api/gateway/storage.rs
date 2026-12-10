use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use engine::SharedState;
use serde_json::json;
fn file_size(path: &std::path::Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.len())
}
fn sidecar(path: &std::path::Path, suffix: &str) -> std::path::PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| "data.db".into());
    name.push(suffix);
    path.with_file_name(name)
}
pub async fn storage_stats(State(pool): State<SharedState>) -> Response {
    let (cache_bytes, cache_rows) = store::db::response_cache_bytes(&pool).await;
    let usage_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs")
        .fetch_one(&*pool)
        .await
        .unwrap_or(0);
    let oldest: Option<String> = sqlx::query_scalar("SELECT MIN(timestamp) FROM usage_logs")
        .fetch_one(&*pool)
        .await
        .unwrap_or(None);
    let newest: Option<String> = sqlx::query_scalar("SELECT MAX(timestamp) FROM usage_logs")
        .fetch_one(&*pool)
        .await
        .unwrap_or(None);
    let database = crate::infra::paths::database();
    let db_bytes = file_size(database);
    let wal_bytes = file_size(&sidecar(database, "-wal"));
    let shm_bytes = file_size(&sidecar(database, "-shm"));
    let total_bytes = db_bytes.unwrap_or(0) + wal_bytes.unwrap_or(0) + shm_bytes.unwrap_or(0);
    let retention_days = store::db::usage_retention_days(&pool).await;
    let cache_cap_mb = store::db::response_cache_max_bytes(&pool).await / (1024 * 1024);
    let cache_key_cap_mb = store::db::response_cache_key_max_bytes(&pool).await / (1024 * 1024);
    let cache_ttl_secs = store::db::response_cache_ttl_secs(&pool).await;
    let db_pool_max = pool.options().get_max_connections() as i64;
    Json(json!({
        "database_bytes": db_bytes,
        "wal_bytes": wal_bytes,
        "shm_bytes": shm_bytes,
        "total_bytes": total_bytes,
        "usage_rows": usage_rows,
        "usage_oldest": oldest,
        "usage_newest": newest,
        "retention_days": retention_days,
        "cache_bytes": cache_bytes,
        "cache_rows": cache_rows,
        "cache_cap_mb": cache_cap_mb,
        "cache_key_cap_mb": cache_key_cap_mb,
        "cache_ttl_secs": cache_ttl_secs,
        "db_pool_max": db_pool_max,
    }))
    .into_response()
}
pub async fn prune_usage(State(pool): State<SharedState>) -> Response {
    let days = store::db::usage_retention_days(&pool).await;
    if days <= 0 {
        return (
            StatusCode::CONFLICT,
            engine::errors::body(
                "storage_retention_keep_all",
                "usage retention is set to keep everything; raise the retention window first",
            ),
        )
            .into_response();
    }
    match store::db::prune_usage_logs(&pool, days).await {
        Ok(n) => {
            store::logs::audit(store::logs::SecurityEvent::new(
                store::logs::SEV_NOTICE,
                store::logs::CAT_CONFIG,
                "usage_pruned",
                store::logs::OUT_ALLOW,
                format!("Pruned {n} usage rows older than {days} days"),
            ));
            Json(json!({ "ok": true, "deleted": n, "retention_days": days })).into_response()
        }
        Err(e) => crate::transport::api::internal_error("prune usage logs", e),
    }
}
pub async fn purge_cache(State(pool): State<SharedState>) -> Response {
    match store::db::purge_response_cache(&pool).await {
        Ok(n) => {
            store::logs::audit(store::logs::SecurityEvent::new(
                store::logs::SEV_NOTICE,
                store::logs::CAT_CONFIG,
                "response_cache_purged",
                store::logs::OUT_ALLOW,
                format!("Purged {n} cached responses"),
            ));
            Json(json!({ "ok": true, "deleted": n })).into_response()
        }
        Err(e) => crate::transport::api::internal_error("purge response cache", e),
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn sidecar_appends_suffix_to_the_database_file_name() {
        use super::sidecar;
        use std::path::{Path, PathBuf};
        assert_eq!(
            sidecar(Path::new("/var/lib/rr/custom.db"), "-wal"),
            PathBuf::from("/var/lib/rr/custom.db-wal")
        );
        assert_eq!(
            sidecar(Path::new("/var/lib/rr/custom.db"), "-shm"),
            PathBuf::from("/var/lib/rr/custom.db-shm")
        );
    }
    #[tokio::test]
    async fn a_zero_retention_window_deletes_nothing() {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-storage-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = store::db::init_db(dir.join("test.db").to_str().unwrap())
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO usage_logs (id, timestamp, prompt_tokens, completion_tokens) \
             VALUES ('old', '2020-01-01 00:00:00', 1, 1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        let deleted = store::db::prune_usage_logs(&pool, 0).await.unwrap();
        assert_eq!(deleted, 0, "a zero retention must never delete");
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 1, "the row must survive a zero retention");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn pruning_drops_only_the_rows_past_the_window() {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-storage-window-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = store::db::init_db(dir.join("test.db").to_str().unwrap())
            .await
            .unwrap();
        let now = engine::domain::time::now_wib();
        let old = chrono::NaiveDateTime::parse_from_str(&now, "%Y-%m-%d %H:%M:%S").unwrap()
            - chrono::TimeDelta::days(200);
        sqlx::query(
            "INSERT INTO usage_logs (id, timestamp, prompt_tokens, completion_tokens) \
             VALUES ('old', ?, 1, 1), ('new', ?, 1, 1)",
        )
        .bind(old.format("%Y-%m-%d %H:%M:%S").to_string())
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        let deleted = store::db::prune_usage_logs(&pool, 90).await.unwrap();
        assert_eq!(deleted, 1, "only the row past the window goes");
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 1, "the recent row must survive");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
