#[cfg(test)]
use super::*;
#[cfg(any(test, feature = "test-support"))]
mod unit {
    #[cfg(test)]
    use super::backup::{
        due_from_interval, prune_backups, run_backup, set_test_backup_wait_millis, spawn_backups,
    };
    #[cfg(test)]
    use super::cache::{evict_response_cache_over_cap, purge_expired_response_cache};
    #[cfg(test)]
    use super::*;
    #[cfg(test)]
    use sqlx::SqlitePool;
    #[cfg(test)]
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    #[cfg(test)]
    use std::str::FromStr;
    #[cfg(test)]
    async fn temp_db(tag: &str) -> (std::path::PathBuf, SqlitePool) {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-db-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.db");
        let options = SqliteConnectOptions::from_str(&format!(
            "sqlite://{}?mode=rwc",
            db_path.to_str().unwrap()
        ))
        .unwrap()
        .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        (db_path, pool)
    }
    #[tokio::test]
    async fn pragmas_apply_to_every_pooled_connection() {
        let _guard = crate::ENV_LOCK.lock().await;
        let (db_path, _raw) = temp_db("pragmas").await;
        let pool = init_db(db_path.to_str().unwrap()).await.unwrap();
        let mut held = Vec::new();
        for _ in 0..5 {
            held.push(pool.acquire().await.unwrap());
        }
        for (i, conn) in held.iter_mut().enumerate() {
            let sync: i64 = sqlx::query_scalar("PRAGMA synchronous")
                .fetch_one(&mut **conn)
                .await
                .unwrap();
            assert_eq!(sync, 1, "connection {i} has synchronous={sync}, not NORMAL");
            let journal: String = sqlx::query_scalar("PRAGMA journal_mode")
                .fetch_one(&mut **conn)
                .await
                .unwrap();
            assert_eq!(
                journal.to_lowercase(),
                "wal",
                "connection {i} is not in WAL mode"
            );
            let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
                .fetch_one(&mut **conn)
                .await
                .unwrap();
            assert_eq!(fk, 1, "connection {i} has foreign_keys off");
            let profile = crate::profile::get();
            let cache: i64 = sqlx::query_scalar("PRAGMA cache_size")
                .fetch_one(&mut **conn)
                .await
                .unwrap();
            assert_eq!(
                cache,
                -i64::from(profile.db_cache_mb) * 1024,
                "connection {i} must use the profile page cache"
            );
            let mmap: i64 = sqlx::query_scalar("PRAGMA mmap_size")
                .fetch_one(&mut **conn)
                .await
                .unwrap();
            assert_eq!(
                mmap,
                i64::from(profile.db_mmap_mb) * 1024 * 1024,
                "connection {i} must use the profile mmap window"
            );
            let wal_limit: i64 = sqlx::query_scalar("PRAGMA journal_size_limit")
                .fetch_one(&mut **conn)
                .await
                .unwrap();
            assert_eq!(
                wal_limit,
                64 * 1024 * 1024,
                "connection {i} must cap the WAL file at 64 MiB"
            );
            let auto_vacuum: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
                .fetch_one(&mut **conn)
                .await
                .unwrap();
            assert_eq!(
                auto_vacuum, 2,
                "connection {i} must use incremental auto-vacuum on a fresh database"
            );
            let trusted: i64 = sqlx::query_scalar("PRAGMA trusted_schema")
                .fetch_one(&mut **conn)
                .await
                .unwrap();
            assert_eq!(
                trusted, 0,
                "connection {i} must not trust schema-embedded functions"
            );
            let app_id: i64 = sqlx::query_scalar("PRAGMA application_id")
                .fetch_one(&mut **conn)
                .await
                .unwrap();
            assert_eq!(app_id, 0x5252_5054, "connection {i} lost the database id");
        }
        drop(held);
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
    #[tokio::test]
    async fn begin_write_commits_and_rolls_back() {
        let _guard = crate::ENV_LOCK.lock().await;
        let (db_path, _raw) = temp_db("begin-write").await;
        let pool = init_db(db_path.to_str().unwrap()).await.unwrap();
        let mut tx = crate::db::begin_write(&pool).await.unwrap();
        sqlx::query("INSERT INTO gateway_settings (key, value) VALUES ('tx_commit', 'v')")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let committed: Option<String> =
            sqlx::query_scalar("SELECT value FROM gateway_settings WHERE key = 'tx_commit'")
                .fetch_optional(&pool)
                .await
                .unwrap();
        assert_eq!(committed.as_deref(), Some("v"));
        let mut tx = crate::db::begin_write(&pool).await.unwrap();
        sqlx::query("INSERT INTO gateway_settings (key, value) VALUES ('tx_rollback', 'v')")
            .execute(&mut *tx)
            .await
            .unwrap();
        drop(tx);
        let rolled_back: Option<String> =
            sqlx::query_scalar("SELECT value FROM gateway_settings WHERE key = 'tx_rollback'")
                .fetch_optional(&pool)
                .await
                .unwrap();
        assert_eq!(rolled_back, None);
        drop(pool);
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }

    #[tokio::test]
    async fn adopts_a_database_written_before_the_application_id() {
        let _guard = crate::ENV_LOCK.lock().await;
        let (db_path, _raw) = temp_db("legacy-app").await;
        let pool = init_db(db_path.to_str().unwrap()).await.unwrap();
        sqlx::query("PRAGMA application_id = 0")
            .execute(&pool)
            .await
            .unwrap();
        drop(pool);
        let pool = init_db(db_path.to_str().unwrap()).await.unwrap();
        let app_id: i64 = sqlx::query_scalar("PRAGMA application_id")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(app_id, 0x5252_5054);
        drop(pool);
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }

    #[tokio::test]
    async fn refuses_database_from_another_application() {
        let _guard = crate::ENV_LOCK.lock().await;
        let (db_path, raw) = temp_db("foreign-app").await;
        sqlx::query("PRAGMA application_id = 12345")
            .execute(&raw)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE foreign_data (x INTEGER)")
            .execute(&raw)
            .await
            .unwrap();
        drop(raw);
        let err = init_db(db_path.to_str().unwrap()).await.unwrap_err();
        assert!(
            err.to_string().contains("not a Rap Router database"),
            "unexpected error: {err}"
        );
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }

    #[tokio::test]
    async fn pragma_env_overrides_win_and_clamp() {
        let _guard = crate::ENV_LOCK.lock().await;
        let old_cache = std::env::var_os("RAPROUTER_DB_CACHE_MB");
        let old_mmap = std::env::var_os("RAPROUTER_DB_MMAP_MB");
        unsafe {
            std::env::set_var("RAPROUTER_DB_CACHE_MB", "32");
            std::env::set_var("RAPROUTER_DB_MMAP_MB", "0");
        }
        let (db_path, _raw) = temp_db("pragma-env").await;
        let pool = init_db(db_path.to_str().unwrap()).await.unwrap();
        let mut conn = pool.acquire().await.unwrap();
        let cache: i64 = sqlx::query_scalar("PRAGMA cache_size")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        let mmap: i64 = sqlx::query_scalar("PRAGMA mmap_size")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        drop(conn);
        drop(pool);
        unsafe {
            match old_cache {
                Some(v) => std::env::set_var("RAPROUTER_DB_CACHE_MB", v),
                None => std::env::remove_var("RAPROUTER_DB_CACHE_MB"),
            }
            match old_mmap {
                Some(v) => std::env::set_var("RAPROUTER_DB_MMAP_MB", v),
                None => std::env::remove_var("RAPROUTER_DB_MMAP_MB"),
            }
        }
        assert_eq!(cache, -32768, "cache_size follows RAPROUTER_DB_CACHE_MB");
        assert_eq!(mmap, 0, "mmap_size 0 disables the mmap window");
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
    #[tokio::test]
    async fn fresh_db_migrates() {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-db-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.db");
        let pool = init_db(db_path.to_str().unwrap()).await.unwrap();
        for table in [
            "providers",
            "provider_models",
            "usage_logs",
            "response_cache",
            "api_keys",
            "oauth_connections",
            "oauth_pending",
        ] {
            let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='{}'",
                table
            )))
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(n, 1, "table {table} missing");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn legacy_db_converges() {
        let (db_path, raw) = temp_db("legacy").await;
        sqlx::query(
            r#"CREATE TABLE providers (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE,
            type TEXT NOT NULL,
            api_key TEXT NOT NULL,
            base_url TEXT,
            priority_weight INTEGER DEFAULT 1,
            is_active BOOLEAN DEFAULT 1,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP
        );"#,
        )
        .execute(&raw)
        .await
        .unwrap();
        let pool = init_db(db_path.to_str().unwrap()).await.unwrap();
        let cols: Vec<(String,)> =
            sqlx::query_as("SELECT name FROM pragma_table_info('providers')")
                .fetch_all(&pool)
                .await
                .unwrap();
        let names: Vec<&str> = cols.iter().map(|(n,)| n.as_str()).collect();
        assert!(names.contains(&"is_valid"), "is_valid not converged");
        assert!(
            names.contains(&"validated_at"),
            "validated_at not converged"
        );
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
    #[tokio::test]
    async fn idempotent_reinit() {
        let (db_path, _raw) = temp_db("idem").await;
        let path_s = db_path.to_str().unwrap().to_string();
        let _p1 = init_db(&path_s).await.unwrap();
        let _p2 = init_db(&path_s).await.unwrap();
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
    async fn column_names(pool: &SqlitePool, table: &str) -> Vec<String> {
        sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
            .bind(table)
            .fetch_all(pool)
            .await
            .unwrap()
    }
    #[tokio::test]
    async fn legacy_db_generic_convergence_adds_missing_columns() {
        let (db_path, raw) = temp_db("legacy-generic").await;
        sqlx::raw_sql(
            r#"CREATE TABLE providers (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                type TEXT NOT NULL,
                api_key TEXT NOT NULL,
                base_url TEXT,
                priority_weight INTEGER DEFAULT 1,
                is_active BOOLEAN DEFAULT 1,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE oauth_connections (
                id TEXT PRIMARY KEY,
                provider TEXT NOT NULL,
                name TEXT NOT NULL,
                email TEXT,
                project_id TEXT,
                access_token TEXT NOT NULL,
                refresh_token TEXT,
                id_token TEXT,
                expires_at DATETIME,
                is_active BOOLEAN DEFAULT 1,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE oauth_pending (
                id TEXT PRIMARY KEY,
                provider TEXT NOT NULL,
                device_code TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );"#,
        )
        .execute(&raw)
        .await
        .unwrap();
        let path = db_path.to_str().unwrap().to_string();
        let pool = init_db(&path).await.unwrap();

        let providers = column_names(&pool, "providers").await;
        assert!(providers.iter().any(|n| n == "proxy_id"));
        assert!(providers.iter().any(|n| n == "system_prompt"));

        let connections = column_names(&pool, "oauth_connections").await;
        assert!(
            connections.iter().any(|n| n == "tokens_json"),
            "tokens_json missing: {connections:?}"
        );
        assert!(connections.iter().any(|n| n == "refreshed_at"));

        let pending = column_names(&pool, "oauth_pending").await;
        for col in ["session_hash", "tokens_json", "status", "state"] {
            assert!(
                pending.iter().any(|n| n == col),
                "{col} missing: {pending:?}"
            );
        }
        // NOT NULL DEFAULT columns added by the generic pass take their default.
        sqlx::query(
            "INSERT INTO oauth_pending (id, provider, device_code, session_hash) \
             VALUES ('p1', 'claude', 'dev', 'hash')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let (status,): (String,) =
            sqlx::query_as("SELECT status FROM oauth_pending WHERE id = 'p1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "pending");
        let default: Option<String> = sqlx::query_scalar(
            "SELECT dflt_value FROM pragma_table_info('oauth_connections') WHERE name = 'tokens_json'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(default.as_deref(), Some("'{}'"));

        pool.close().await;
        let again = init_db(&path).await.unwrap();
        let repending = column_names(&again, "oauth_pending").await;
        assert_eq!(
            repending.iter().filter(|n| *n == "session_hash").count(),
            1,
            "re-init must be idempotent: {repending:?}"
        );
        again.close().await;
        let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
    }
    #[test]
    fn schema_parser_honors_commas_in_types_and_skips_constraints() {
        let tables = super::super::schema::schema_tables(
            r#"CREATE TABLE IF NOT EXISTS orders (
                id INTEGER PRIMARY KEY,
                amount DECIMAL(10,2) NOT NULL DEFAULT 0,
                label TEXT DEFAULT 'a,b(c)',
                PRIMARY KEY (id),
                UNIQUE(label),
                CHECK (amount >= 0),
                FOREIGN KEY (id) REFERENCES other(id)
            );"#,
        );
        assert_eq!(tables.len(), 1, "parser lost the table");
        let (name, columns) = &tables[0];
        assert_eq!(name, "orders");
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["id", "amount", "label"]);
        let amount = columns.iter().find(|c| c.name == "amount").unwrap();
        assert_eq!(amount.sql, "amount DECIMAL(10,2) NOT NULL DEFAULT 0");
        assert!(amount.alterable);
        let label = columns.iter().find(|c| c.name == "label").unwrap();
        assert_eq!(label.sql, "label TEXT DEFAULT 'a,b(c)'");
        let id = columns.iter().find(|c| c.name == "id").unwrap();
        assert!(!id.alterable, "PRIMARY KEY column cannot be altered in");
    }
    #[tokio::test]
    async fn eviction_reclaims_to_per_key_cap_by_lru() {
        let (_db_path, pool) = temp_db("evict").await;
        sqlx::query(
            "CREATE TABLE response_cache (
                key TEXT PRIMARY KEY,
                model TEXT NOT NULL,
                response_json TEXT NOT NULL,
                prompt_tokens INTEGER NOT NULL,
                completion_tokens INTEGER NOT NULL,
                key_id TEXT,
                last_used_at DATETIME,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                expires_at DATETIME
            )",
        )
        .execute(&pool)
        .await
        .unwrap();
        let blob = "x".repeat(1024);
        let mut tx = pool.begin().await.unwrap();
        for i in 0..1200 {
            sqlx::query(
                "INSERT INTO response_cache (key, model, response_json, prompt_tokens, completion_tokens, key_id, last_used_at, created_at) \
                 VALUES (?, 'm', ?, 0, 0, 'k7', datetime('now', ?), datetime('now', ?))",
            )
            .bind(format!("k{i:04}"))
            .bind(&blob)
            .bind(format!("+{} seconds", i))
            .bind(format!("+{} seconds", i))
            .execute(&mut *tx).await.unwrap();
        }
        for i in 0..10 {
            sqlx::query(
                "INSERT INTO response_cache (key, model, response_json, prompt_tokens, completion_tokens, key_id, last_used_at, created_at) \
                 VALUES (?, 'm', ?, 0, 0, 'k9', datetime('now', ?), datetime('now', ?))",
            )
            .bind(format!("o{i:04}"))
            .bind(&blob)
            .bind(format!("+{} seconds", i))
            .bind(format!("+{} seconds", i))
            .execute(&mut *tx).await.unwrap();
        }
        tx.commit().await.unwrap();
        let _env = crate::ENV_LOCK.lock().await;
        unsafe { std::env::set_var("RAPROUTER_CACHE_KEY_MAX_MB", "1") };
        unsafe { std::env::set_var("RAPROUTER_CACHE_MAX_MB", "16") };
        evict_response_cache_over_cap(&pool).await;
        unsafe { std::env::remove_var("RAPROUTER_CACHE_KEY_MAX_MB") };
        unsafe { std::env::remove_var("RAPROUTER_CACHE_MAX_MB") };
        let bytes: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(LENGTH(response_json)), 0) FROM response_cache WHERE key_id = 'k7'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let other: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(LENGTH(response_json)), 0) FROM response_cache WHERE key_id = 'k9'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            bytes <= 1024 * 1024,
            "over-cap key's post-eviction bytes must fit the per-key cap, got {bytes}"
        );
        assert_eq!(
            other,
            10 * 1024,
            "under-cap key's share must survive untouched, got {other}"
        );
        let newest: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM response_cache WHERE key = 'k1199'")
                .fetch_one(&pool)
                .await
                .unwrap();
        let oldest: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM response_cache WHERE key = 'k0000'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(newest, 1, "most-recently-used row must survive");
        assert_eq!(oldest, 0, "least-recently-used row must be evicted first");
    }
    #[tokio::test]
    async fn expired_rows_are_purged_and_kept_rows_survive() {
        let (_db_path, pool) = temp_db("ttl").await;
        sqlx::query(
            "CREATE TABLE response_cache (
                key TEXT PRIMARY KEY,
                model TEXT NOT NULL,
                response_json TEXT NOT NULL,
                prompt_tokens INTEGER NOT NULL,
                completion_tokens INTEGER NOT NULL,
                key_id TEXT,
                last_used_at DATETIME,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                expires_at DATETIME
            )",
        )
        .execute(&pool)
        .await
        .unwrap();
        for (key, expires) in [
            ("gone", "datetime('now', '-1 seconds')"),
            ("fresh", "datetime('now', '+1 hour')"),
            ("forever", "NULL"),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "INSERT INTO response_cache (key, model, response_json, prompt_tokens, completion_tokens, key_id, expires_at) \
                 VALUES (?, 'm', 'x', 0, 0, 'k1', {expires})"
            )))
            .bind(key)
            .execute(&pool)
            .await
            .unwrap();
        }
        let purged = purge_expired_response_cache(&pool).await;
        assert_eq!(purged, 1, "only the expired row must be purged");
        let left: Vec<String> = sqlx::query_scalar("SELECT key FROM response_cache ORDER BY key")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(left, vec!["forever".to_string(), "fresh".to_string()]);
    }
    #[tokio::test]
    async fn backup_produces_restorable_snapshot_and_prunes() {
        let (db_path, _raw) = temp_db("backup").await;
        let dir = db_path.parent().unwrap().to_path_buf();
        let pool = init_db(db_path.to_str().unwrap()).await.unwrap();
        let pid = engine::domain::ids::new_id();
        sqlx::query("INSERT INTO providers (id, name, type, api_key) VALUES (?, ?, ?, ?)")
            .bind(&pid)
            .bind("p1")
            .bind("mock")
            .bind("k")
            .execute(&pool)
            .await
            .unwrap();
        let backups = dir.join("backups");
        std::fs::create_dir_all(&backups).unwrap();
        for _ in 0..3 {
            run_backup(&pool, &backups, &db_path).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        }
        let dbs: Vec<_> = std::fs::read_dir(&backups)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("data-") && n.ends_with(".db"))
                    .unwrap_or(false)
            })
            .collect();
        assert_eq!(dbs.len(), 3, "three distinct snapshots expected");
        let copy_path = dbs.last().unwrap().to_str().unwrap().to_string();
        let restored = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(SqliteConnectOptions::from_str(&format!("sqlite://{copy_path}")).unwrap())
            .await
            .unwrap();
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM providers WHERE name = 'p1'")
            .fetch_one(&restored)
            .await
            .unwrap();
        assert_eq!(n, 1, "backup must contain the seeded row");
        prune_backups(&backups, 1).await;
        let left: usize = std::fs::read_dir(&backups)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().map(|x| x == "db").unwrap_or(false))
            .count();
        assert_eq!(left, 1, "prune must keep exactly `keep` generations");
    }
    #[test]
    fn shorter_interval_pulls_an_overdue_backup_forward() {
        let now = tokio::time::Instant::now();
        let anchor = now - std::time::Duration::from_secs(3 * 3600);
        assert!(
            due_from_interval(2, anchor, now) <= now,
            "a two-hour interval with a three-hour-old backup is already due"
        );
        assert!(
            due_from_interval(4, anchor, now) > now,
            "a longer interval must keep the next backup in the future"
        );
        assert_eq!(
            due_from_interval(0, anchor, now),
            now + std::time::Duration::from_secs(3600),
            "a paused scheduler still wakes hourly to notice a setting change"
        );
    }

    #[tokio::test]
    async fn spawn_backups_runs_on_cadence_and_writes_snapshots() {
        set_test_backup_wait_millis(120);
        let (db_path, _raw) = temp_db("backups-spawn").await;
        let dir = db_path.parent().unwrap().to_path_buf();
        let pool = init_db(db_path.to_str().unwrap()).await.unwrap();
        spawn_backups(pool, dir.clone(), db_path.clone());

        let backups = dir.join("backups");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        loop {
            let snapshots = std::fs::read_dir(&backups)
                .map(|entries| {
                    entries
                        .flatten()
                        .filter(|e| {
                            e.path()
                                .file_name()
                                .and_then(|n| n.to_str())
                                .map(|n| n.starts_with("data-") && n.ends_with(".db"))
                                .unwrap_or(false)
                        })
                        .count()
                })
                .unwrap_or(0);
            if snapshots >= 2 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for cadence snapshots (saw {snapshots})"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        set_test_backup_wait_millis(0);
    }
}
#[cfg(any(test, feature = "test-support"))]
mod backup_ffi_tests {
    #[cfg(test)]
    use sqlx::Connection;
    #[tokio::test]
    async fn online_backup_produces_live_copy() {
        use std::str::FromStr;
        let dir = std::env::temp_dir().join(format!(
            "raprouter-backup-ffi-{}",
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.db");
        let dst = dir.join("dst.db");
        let opts = sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
            "sqlite://{}?mode=rwc",
            src.display()
        ))
        .unwrap()
        .create_if_missing(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO t (v) VALUES ('a'), ('b'), ('c')")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        crate::db::backup::sqlite_backup_sync(&src, &dst).unwrap();
        let opts2 = sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
            "sqlite://{}?mode=ro",
            dst.display()
        ))
        .unwrap();
        let pool2 = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts2)
            .await
            .unwrap();
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM t")
            .fetch_one(&pool2)
            .await
            .unwrap();
        assert_eq!(n, 3, "online backup must contain all rows");
        pool2.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn online_backup_reads_live_uncheckpointed_wal() {
        use std::str::FromStr;
        let dir = std::env::temp_dir().join(format!(
            "raprouter-backup-wal-live-{}",
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("live.db");
        let dst = dir.join("dst.db");
        let opts = sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
            "sqlite://{}?mode=rwc",
            src.display()
        ))
        .unwrap()
        .create_if_missing(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO t (v) VALUES ('a'), ('b'), ('c')")
            .execute(&pool)
            .await
            .unwrap();

        // Keep the pool OPEN and skip any checkpoint: the commits must still sit
        // only in the WAL when the backup runs below. Prove that precondition by
        // reading the bare main db file (no -wal copy) and expecting zero rows.
        let bare = dir.join("bare.db");
        std::fs::copy(&src, &bare).unwrap();
        let bare_pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
                    "sqlite://{}?mode=ro",
                    bare.display()
                ))
                .unwrap(),
            )
            .await
            .unwrap();
        let n_bare: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='t'",
        )
        .fetch_one(&bare_pool)
        .await
        .unwrap();
        bare_pool.close().await;
        assert_eq!(
            n_bare, 0,
            "precondition failed: rows must live only in the uncheckpointed WAL"
        );

        crate::db::backup::sqlite_backup_sync(&src, &dst).unwrap();

        let opts2 = sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
            "sqlite://{}?mode=ro",
            dst.display()
        ))
        .unwrap();
        let pool2 = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts2)
            .await
            .unwrap();
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM t")
            .fetch_one(&pool2)
            .await
            .unwrap();
        assert_eq!(
            n, 3,
            "online backup must capture commits that are still in the WAL"
        );
        pool2.close().await;
        pool.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn online_backup_reads_wal_without_a_shm_sidecar() {
        use std::str::FromStr;
        let dir = std::env::temp_dir().join(format!(
            "raprouter-backup-wal-no-shm-{}",
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("live.db");
        let opts = sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
            "sqlite://{}?mode=rwc",
            src.display()
        ))
        .unwrap()
        .create_if_missing(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO t (v) VALUES ('a'), ('b'), ('c')")
            .execute(&pool)
            .await
            .unwrap();

        // A crash can leave the main db and -wal behind without the -shm
        // shared-memory file. Copy those two files to a fresh name and prove
        // the backup can still read the uncheckpointed commits.
        let crash = dir.join("crashed.db");
        std::fs::copy(&src, &crash).unwrap();
        std::fs::copy(dir.join("live.db-wal"), dir.join("crashed.db-wal")).unwrap();
        assert!(
            !dir.join("crashed.db-shm").exists(),
            "precondition: the crashed copy must not have a -shm sidecar"
        );

        let dst = dir.join("dst.db");
        crate::db::backup::sqlite_backup_sync(&crash, &dst).unwrap();

        let ro = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
                    "sqlite://{}?mode=ro",
                    dst.display()
                ))
                .unwrap(),
            )
            .await
            .unwrap();
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM t")
            .fetch_one(&ro)
            .await
            .unwrap();
        assert_eq!(
            n, 3,
            "backup must read an uncheckpointed WAL even without -shm"
        );
        ro.close().await;
        pool.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn online_backup_wal_passive_checkpoint_matches_live() {
        use std::str::FromStr;
        let dir = std::env::temp_dir().join(format!(
            "raprouter-backup-wal-passive-{}",
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        async fn make_db(dir: &std::path::Path, name: &str) -> sqlx::SqlitePool {
            let path = dir.join(name);
            let opts = sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
                "sqlite://{}?mode=rwc",
                path.display()
            ))
            .unwrap()
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(opts)
                .await
                .unwrap();
            sqlx::query("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO t (v) VALUES ('a'), ('b'), ('c')")
                .execute(&pool)
                .await
                .unwrap();
            pool
        }

        let live_pool = make_db(&dir, "live.db").await;
        let passive_pool = make_db(&dir, "passive.db").await;

        // Variant B: fold the WAL into the main file first via a passive
        // checkpoint — the same statement spawn_wal_checkpoint runs every 300s.
        sqlx::query("PRAGMA wal_checkpoint(PASSIVE)")
            .execute(&passive_pool)
            .await
            .unwrap();

        // Contrast the main-file state: the live WAL still holds the schema,
        // while the passive checkpoint folded it into its main file.
        let bare_live = dir.join("bare-live.db");
        let bare_passive = dir.join("bare-passive.db");
        std::fs::copy(dir.join("live.db"), &bare_live).unwrap();
        std::fs::copy(dir.join("passive.db"), &bare_passive).unwrap();
        let schema_in = |path: std::path::PathBuf| async move {
            let opts = sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
                "sqlite://{}?mode=ro",
                path.display()
            ))
            .unwrap();
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(opts)
                .await
                .unwrap();
            let n: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='t'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            pool.close().await;
            n
        };
        assert_eq!(
            schema_in(bare_live).await,
            0,
            "live: schema must still be in the WAL"
        );
        assert_eq!(
            schema_in(bare_passive).await,
            1,
            "passive: schema must be folded into the main file"
        );

        crate::db::backup::sqlite_backup_sync(&dir.join("live.db"), &dir.join("dst-live.db"))
            .unwrap();
        crate::db::backup::sqlite_backup_sync(&dir.join("passive.db"), &dir.join("dst-passive.db"))
            .unwrap();

        let count_rows = |path: std::path::PathBuf| async move {
            let opts = sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
                "sqlite://{}?mode=ro",
                path.display()
            ))
            .unwrap();
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(opts)
                .await
                .unwrap();
            let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM t")
                .fetch_one(&pool)
                .await
                .unwrap();
            pool.close().await;
            n
        };
        assert_eq!(count_rows(dir.join("dst-live.db")).await, 3);
        assert_eq!(count_rows(dir.join("dst-passive.db")).await, 3);

        live_pool.close().await;
        passive_pool.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn backup_retries_on_busy_and_recovers() {
        use std::str::FromStr;
        let dir = std::env::temp_dir().join(format!(
            "raprouter-backup-busy-recover-{}",
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.db");
        let dst = dir.join("dst.db");

        let src_opts = sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
            "sqlite://{}?mode=rwc",
            src.display()
        ))
        .unwrap()
        .create_if_missing(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(src_opts)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO t (v) VALUES ('a'), ('b'), ('c')")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;

        // Hold the destination write lock briefly, then release it. The backup
        // must retry through SQLITE_BUSY and still succeed.
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&format!(
            "sqlite://{}?mode=rwc",
            dst.display()
        ))
        .await
        .unwrap();
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut conn)
            .await
            .unwrap();
        let holder = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(700));
            drop(conn); // rollback on drop releases the write lock
        });

        crate::db::backup::sqlite_backup_sync_opts(&src, &dst, 50, 40, 25).unwrap();
        holder.join().unwrap();

        let ro_opts = sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
            "sqlite://{}?mode=ro",
            dst.display()
        ))
        .unwrap();
        let ro = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(ro_opts)
            .await
            .unwrap();
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM t")
            .fetch_one(&ro)
            .await
            .unwrap();
        assert_eq!(n, 3, "backup must succeed after busy retries");
        ro.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn backup_gives_up_after_max_busy_retries() {
        use std::str::FromStr;
        let dir = std::env::temp_dir().join(format!(
            "raprouter-backup-busy-exhaust-{}",
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.db");
        let dst = dir.join("dst.db");

        let src_opts = sqlx::sqlite::SqliteConnectOptions::from_str(&format!(
            "sqlite://{}?mode=rwc",
            src.display()
        ))
        .unwrap()
        .create_if_missing(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(src_opts)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO t (v) VALUES ('a')")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;

        // Hold the destination lock for longer than all retries combined.
        let mut conn = sqlx::sqlite::SqliteConnection::connect(&format!(
            "sqlite://{}?mode=rwc",
            dst.display()
        ))
        .await
        .unwrap();
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut conn)
            .await
            .unwrap();
        let holder = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            drop(conn);
        });

        let result = crate::db::backup::sqlite_backup_sync_opts(&src, &dst, 100, 3, 50);
        assert!(
            result.is_err(),
            "backup must fail after exhausting busy retries"
        );
        holder.join().unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }
}
