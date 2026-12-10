use sqlx::SqlitePool;
use std::sync::Arc;
use tokio::time::{Duration, Instant};
pub async fn backup_interval_hours(pool: &SqlitePool) -> u64 {
    crate::gateway_settings::resolve_i64(&Arc::new(pool.clone()), "backup_interval_hours").await
        as u64
}
pub async fn backup_keep(pool: &SqlitePool) -> usize {
    crate::gateway_settings::resolve_i64(&Arc::new(pool.clone()), "backup_keep")
        .await
        .max(1) as usize
}
#[cfg(any(test, feature = "test-support"))]
static TEST_BACKUP_WAIT_MILLIS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(any(test, feature = "test-support"))]
pub fn set_test_backup_wait_millis(ms: u64) {
    TEST_BACKUP_WAIT_MILLIS.store(ms, std::sync::atomic::Ordering::SeqCst);
}
pub(super) fn due_from_interval(interval_hours: u64, anchor: Instant, now: Instant) -> Instant {
    if interval_hours == 0 {
        // Stay wakeable by a settings change instead of sleeping for a day.
        now + Duration::from_secs(3600)
    } else {
        anchor + Duration::from_secs(interval_hours * 3600)
    }
}
async fn next_backup_due(pool: &SqlitePool, anchor: Instant) -> Instant {
    #[cfg(any(test, feature = "test-support"))]
    {
        let ms = TEST_BACKUP_WAIT_MILLIS.load(std::sync::atomic::Ordering::SeqCst);
        if ms > 0 {
            return anchor + Duration::from_millis(ms);
        }
    }
    let hours = backup_interval_hours(pool).await;
    due_from_interval(hours, anchor, Instant::now())
}
pub fn spawn_backups(pool: SqlitePool, dir: std::path::PathBuf, db_path: std::path::PathBuf) {
    tokio::spawn(async move {
        let backups = dir.join("backups");
        if let Err(e) = std::fs::create_dir_all(&backups) {
            tracing::error!("Could not create backups dir {}: {e}", backups.display());
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(e) =
                std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o700))
            {
                tracing::warn!(
                    "Could not restrict backups dir {} to 0700: {e}",
                    backups.display()
                );
            }
        }
        let started = Instant::now();
        let mut last_backup: Option<Instant> = None;
        let mut due = next_backup_due(&pool, started).await;
        loop {
            let sleep = tokio::time::sleep_until(due);
            tokio::pin!(sleep);
            let changed = crate::gateway_settings::settings_changed();
            tokio::pin!(changed);
            tokio::select! {
                _ = &mut sleep => {}
                _ = &mut changed => {}
            }
            // Recompute from the last completed backup, not from the old
            // sleep. Shortening the interval can therefore make the next
            // backup due immediately; lengthening it delays the next one.
            due = next_backup_due(&pool, last_backup.unwrap_or(started)).await;
            if Instant::now() < due {
                continue;
            }
            if backup_interval_hours(&pool).await == 0 {
                tracing::debug!("Automated backups paused (backup_interval_hours=0)");
                continue;
            }
            if let Err(e) = run_backup(&pool, &backups, &db_path).await {
                tracing::error!("Backup failed: {e}");
            }
            let completed = Instant::now();
            last_backup = Some(completed);
            due = next_backup_due(&pool, completed).await;
        }
    });
}
pub async fn run_backup(
    pool: &SqlitePool,
    backups: &std::path::Path,
    db_path: &std::path::Path,
) -> anyhow::Result<()> {
    let stamp = engine::domain::time::now_wib().replace([' ', ':'], "-");
    let db_name = format!("data-{stamp}.db");
    let db_copy = backups.join(&db_name);
    let src = db_path.to_path_buf();
    let dst = db_copy.clone();
    // A snapshot only counts once it is complete and verified. If any step
    // fails, remove both the destination and its manifest so a partial file
    // can never be listed as a restorable backup.
    let written: anyhow::Result<()> = async {
        tokio::task::spawn_blocking(move || {
            sqlite_backup_sync(&src, &dst)?;
            integrity_check(&dst)
        })
        .await
        .map_err(|e| anyhow::anyhow!("backup task panicked: {e}"))??;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&db_copy, std::fs::Permissions::from_mode(0o600));
        }
        // A backup must never contain the key that decrypts it. The manifest
        // records only a fingerprint so restore can refuse a mismatched key.
        let state_dir = backups.parent().unwrap_or(std::path::Path::new("."));
        write_manifest(backups, state_dir, &db_name)
    }
    .await;
    if let Err(e) = written {
        let _ = std::fs::remove_file(&db_copy);
        let _ = std::fs::remove_file(backups.join(manifest_name(&db_name)));
        return Err(e);
    }
    prune_backups(backups, backup_keep(pool).await).await;
    tracing::info!("Backup written: {}", db_copy.display());
    Ok(())
}
pub fn sqlite_backup_sync(src: &std::path::Path, dst: &std::path::Path) -> anyhow::Result<()> {
    sqlite_backup_sync_opts(src, dst, 5000, 6, 250)
}

/// SHA-256 of the live master key. Prefers the in-memory key so a node that
/// runs on `RAPROUTER_MASTER_KEY` still writes a verifiable fingerprint;
/// falls back to hashing `secret.key` before the key has been initialised.
pub fn key_fingerprint(state_dir: &std::path::Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let file_fingerprint = || {
        std::fs::read(state_dir.join("secret.key"))
            .ok()
            .map(|raw| hex::encode(Sha256::digest(raw)))
    };
    // Server test fixtures build independent nodes in one process, so the
    // process-wide key is not a property of their directory. Keep file keys
    // authoritative unless a test explicitly pins an env key.
    #[cfg(any(test, feature = "test-support"))]
    {
        if std::env::var_os("RAPROUTER_MASTER_KEY").is_none() {
            return file_fingerprint();
        }
    }
    crypto::secrets::master_key_fingerprint().or_else(file_fingerprint)
}

fn manifest_name(db_name: &str) -> String {
    format!("{}.manifest.json", db_name.trim_end_matches(".db"))
}

fn write_manifest(
    backups: &std::path::Path,
    state_dir: &std::path::Path,
    db_name: &str,
) -> anyhow::Result<()> {
    use std::io::Write;
    let manifest = serde_json::json!({
        "format": "raprouter-backup",
        "version": 1,
        "db": db_name,
        "key_fingerprint": key_fingerprint(state_dir),
    });
    let path = backups.join(manifest_name(db_name));
    let mut f = std::fs::File::create(&path)?;
    f.write_all(serde_json::to_string_pretty(&manifest)?.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn sqlite_backup_sync_opts(
    src: &std::path::Path,
    dst: &std::path::Path,
    busy_timeout_ms: i32,
    max_attempts: u32,
    retry_delay_ms: u64,
) -> anyhow::Result<()> {
    use libsqlite3_sys as ffi;
    use std::ptr;
    let src_c = std::ffi::CString::new(src.to_string_lossy().as_bytes())?;
    let dst_c = std::ffi::CString::new(dst.to_string_lossy().as_bytes())?;
    let mut src_db: *mut ffi::sqlite3 = ptr::null_mut();
    let rc = unsafe {
        ffi::sqlite3_open_v2(
            src_c.as_ptr(),
            &mut src_db,
            ffi::SQLITE_OPEN_READONLY,
            ptr::null(),
        )
    };
    if rc != ffi::SQLITE_OK {
        return Err(anyhow::anyhow!(
            "online backup: cannot open source {}: {}",
            src.display(),
            sqlite_err(src_db)
        ));
    }
    let mut dst_db: *mut ffi::sqlite3 = ptr::null_mut();
    let rc = unsafe {
        ffi::sqlite3_open_v2(
            dst_c.as_ptr(),
            &mut dst_db,
            ffi::SQLITE_OPEN_READWRITE | ffi::SQLITE_OPEN_CREATE,
            ptr::null(),
        )
    };
    if rc != ffi::SQLITE_OK {
        let msg = sqlite_err(dst_db);
        unsafe {
            ffi::sqlite3_close(src_db);
        }
        return Err(anyhow::anyhow!(
            "online backup: cannot open destination {}: {}",
            dst.display(),
            msg
        ));
    }
    unsafe {
        ffi::sqlite3_busy_timeout(dst_db, busy_timeout_ms);
    }
    let bk =
        unsafe { ffi::sqlite3_backup_init(dst_db, c"main".as_ptr(), src_db, c"main".as_ptr()) };
    if bk.is_null() {
        let msg = sqlite_err(dst_db);
        unsafe {
            ffi::sqlite3_close(src_db);
            ffi::sqlite3_close(dst_db);
        }
        return Err(anyhow::anyhow!("online backup init failed: {}", msg));
    }
    // One step copies the whole DB; SQLITE_BUSY/SQLITE_LOCKED mean a lock
    // conflict (e.g. a writer holding the destination). Retry a bounded number
    // of times instead of failing the whole snapshot.
    let mut attempts = 0u32;
    let rc = loop {
        attempts += 1;
        let rc = unsafe { ffi::sqlite3_backup_step(bk, -1) };
        if rc == ffi::SQLITE_BUSY || rc == ffi::SQLITE_LOCKED {
            if attempts >= max_attempts {
                break rc;
            }
            std::thread::sleep(std::time::Duration::from_millis(retry_delay_ms));
            continue;
        }
        break rc;
    };
    let fin = unsafe { ffi::sqlite3_backup_finish(bk) };
    unsafe {
        ffi::sqlite3_close(src_db);
        ffi::sqlite3_close(dst_db);
    }
    if rc != ffi::SQLITE_DONE || fin != ffi::SQLITE_OK {
        return Err(anyhow::anyhow!(
            "online backup step failed: rc={rc} finish={fin}"
        ));
    }
    Ok(())
}
fn sqlite_err(db: *mut libsqlite3_sys::sqlite3) -> String {
    use std::ffi::CStr;
    if db.is_null() {
        return "unknown sqlite error".to_string();
    }
    let p = unsafe { libsqlite3_sys::sqlite3_errmsg(db) };
    if p.is_null() {
        "unknown sqlite error".to_string()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// Run SQLite's `PRAGMA integrity_check` against `path` (opened read-only).
/// A snapshot is accepted only when the single result row is `ok`; truncated
/// or corrupt files must never replace the live database.
pub fn integrity_check(path: &std::path::Path) -> anyhow::Result<()> {
    use libsqlite3_sys as ffi;
    use std::ptr;
    let path_c = std::ffi::CString::new(path.to_string_lossy().as_bytes())?;
    let mut db: *mut ffi::sqlite3 = ptr::null_mut();
    let rc = unsafe {
        ffi::sqlite3_open_v2(
            path_c.as_ptr(),
            &mut db,
            ffi::SQLITE_OPEN_READONLY,
            ptr::null(),
        )
    };
    if rc != ffi::SQLITE_OK {
        let msg = sqlite_err(db);
        unsafe {
            ffi::sqlite3_close(db);
        }
        return Err(anyhow::anyhow!(
            "integrity check: cannot open {}: {msg}",
            path.display()
        ));
    }
    let mut stmt: *mut ffi::sqlite3_stmt = ptr::null_mut();
    let rc = unsafe {
        ffi::sqlite3_prepare_v2(
            db,
            c"PRAGMA integrity_check".as_ptr(),
            -1,
            &mut stmt,
            ptr::null_mut(),
        )
    };
    let mut messages: Vec<String> = Vec::new();
    let mut failure = (rc != ffi::SQLITE_OK).then(|| sqlite_err(db));
    if failure.is_none() {
        loop {
            let rc = unsafe { ffi::sqlite3_step(stmt) };
            if rc == ffi::SQLITE_ROW {
                let text = unsafe { ffi::sqlite3_column_text(stmt, 0) };
                let len = unsafe { ffi::sqlite3_column_bytes(stmt, 0) };
                if text.is_null() {
                    messages.push("integrity_check returned no text".to_string());
                } else {
                    let bytes = unsafe { std::slice::from_raw_parts(text, len as usize) };
                    messages.push(String::from_utf8_lossy(bytes).into_owned());
                }
            } else if rc == ffi::SQLITE_DONE {
                break;
            } else {
                failure = Some(sqlite_err(db));
                break;
            }
        }
    }
    unsafe {
        if !stmt.is_null() {
            ffi::sqlite3_finalize(stmt);
        }
        ffi::sqlite3_close(db);
    }
    if let Some(msg) = failure {
        return Err(anyhow::anyhow!(
            "integrity check on {} failed: {msg}",
            path.display()
        ));
    }
    if messages.len() == 1 && messages[0] == "ok" {
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            "integrity check on {} refused the snapshot: {}",
            path.display(),
            messages.join("; ")
        ))
    }
}
pub async fn prune_backups(backups: &std::path::Path, keep: usize) {
    let keep = keep.max(1);
    let Ok(mut entries) = std::fs::read_dir(backups) else {
        return;
    };
    let mut dbs: Vec<std::path::PathBuf> = Vec::new();
    for e in entries.by_ref().flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let is_backup = name.ends_with(".db")
            && (name.starts_with("data-") || name.starts_with("data.pre-sync-"));
        if is_backup {
            dbs.push(p);
        }
    }
    dbs.sort();
    if dbs.len() <= keep {
        return;
    }
    for old in &dbs[..dbs.len() - keep] {
        let _ = std::fs::remove_file(old);
        if let Some(name) = old.file_name().and_then(|n| n.to_str()) {
            let _ = std::fs::remove_file(backups.join(manifest_name(name)));
            let key_name = name.replacen("data-", "secret-", 1).replace(".db", ".key");
            let _ = std::fs::remove_file(backups.join(key_name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{integrity_check, run_backup};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use std::str::FromStr;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-backup-{tag}-{}",
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn seed_sqlite(path: &std::path::Path) {
        let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}?mode=rwc", path.display()))
            .unwrap()
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }

    #[tokio::test]
    async fn integrity_check_accepts_sqlite_and_refuses_garbage() {
        let dir = temp_dir("integrity");
        let good = dir.join("good.db");
        seed_sqlite(&good).await;
        assert!(integrity_check(&good).is_ok());

        let corrupt = dir.join("corrupt.db");
        std::fs::write(&corrupt, b"not a sqlite database").unwrap();
        assert!(
            integrity_check(&corrupt).is_err(),
            "a corrupt snapshot must not pass the integrity check"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn failed_backup_removes_partial_snapshot_and_manifest() {
        let dir = temp_dir("partial");
        let backups = dir.join("backups");
        std::fs::create_dir_all(&backups).unwrap();
        // Opening this as a SQLite source succeeds, but the backup step fails
        // after creating the destination, which is exactly the partial file
        // that must not stay listed as restorable.
        let db_path = dir.join("data.db");
        std::fs::write(&db_path, b"not a sqlite database").unwrap();
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();

        assert!(run_backup(&pool, &backups, &db_path).await.is_err());

        let left: Vec<String> = std::fs::read_dir(&backups)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            left.is_empty(),
            "a failed backup left partial files behind: {left:?}"
        );
        pool.close().await;
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
#[cfg(test)]
mod fingerprint_tests {
    #[test]
    fn key_fingerprint_prefers_active_env_key_to_stale_file() {
        const CHILD_DIR: &str = "RAPROUTER_BACKUP_FINGERPRINT_CHILD_DIR";
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            let dir = std::path::PathBuf::from(dir);
            let active_key = [0xa5; 32];
            crypto::secrets::init_master_key(&dir).unwrap();
            let expected = {
                use sha2::{Digest, Sha256};
                hex::encode(Sha256::digest(active_key))
            };
            assert_eq!(
                super::key_fingerprint(&dir).as_deref(),
                Some(expected.as_str())
            );
            return;
        }

        let dir = std::env::temp_dir().join(format!(
            "raprouter-backup-fingerprint-{}",
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let stale_key = [0x3c; 32];
        let active_key = [0xa5; 32];
        std::fs::write(dir.join("secret.key"), stale_key).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "db::backup::fingerprint_tests::key_fingerprint_prefers_active_env_key_to_stale_file",
                "--nocapture",
            ])
            .env(CHILD_DIR, &dir)
            .env("RAPROUTER_MASTER_KEY", hex::encode(active_key))
            .status();
        let cleanup = std::fs::remove_dir_all(&dir);
        assert!(
            cleanup.is_ok(),
            "failed to clean test directory: {cleanup:?}"
        );
        assert!(result.unwrap().success(), "child regression test failed");
    }
}
