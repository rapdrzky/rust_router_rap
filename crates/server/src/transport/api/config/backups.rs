use axum::extract::State;
use axum::response::{IntoResponse, Json, Response};
use engine::SharedState;
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
const BACKUP_DIR: &str = "backups";
const PENDING_RESTORE_FILE: &str = "pending-restore.json";
fn backup_dir_in(dir: &Path) -> PathBuf {
    dir.join(BACKUP_DIR)
}
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct PendingRestore {
    pub name: String,
    pub requested_at: i64,
}
fn pending_restore_in(dir: &Path) -> Option<PendingRestore> {
    let text = std::fs::read_to_string(dir.join(PENDING_RESTORE_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}
pub fn apply_pending_restore() {
    apply_pending_restore_in_with_db(
        crate::infra::paths::state(),
        crate::infra::paths::database(),
    );
}

/// Test/helper form: restore the conventional `data.db` inside `dir`.
pub fn apply_pending_restore_in(dir: &Path) {
    apply_pending_restore_in_with_db(dir, &dir.join("data.db"));
}

fn apply_pending_restore_in_with_db(dir: &Path, live: &Path) {
    let Some(entry) = pending_restore_in(dir) else {
        return;
    };
    let backups = backup_dir_in(dir);
    let src = backups.join(&entry.name);
    if !src.is_file() {
        tracing::error!("Staged restore skipped: snapshot {} is gone", src.display());
        let _ = std::fs::remove_file(dir.join(PENDING_RESTORE_FILE));
        return;
    }
    let live_name = live
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("data.db");
    let tmp = live.with_file_name(format!("{live_name}.restoring"));
    let pre_restore = live.with_file_name(format!("{live_name}.pre-restore"));
    let _ = std::fs::remove_file(&tmp);
    // Boot restores before `init_master_key` runs, so a node keyed by
    // `RAPROUTER_MASTER_KEY` has no loaded key and no `secret.key` for
    // `key_fingerprint` to fall back on. Only the env path is loaded here: it
    // writes nothing, whereas loading a keyless node would generate a
    // `secret.key` and make it refuse its keyless legacy snapshots.
    if std::env::var("RAPROUTER_MASTER_KEY").is_ok_and(|raw| !raw.trim().is_empty())
        && let Err(e) = crypto::secrets::init_master_key(dir)
    {
        tracing::error!("Staged restore refused: this node's master key is unusable: {e}");
        return;
    }
    if let Err(reason) = verify_backup_key(dir, &backups, &entry.name) {
        tracing::error!("Staged restore refused: {reason}");
        return;
    }
    if let Err(e) = std::fs::copy(&src, &tmp) {
        tracing::error!("Staged restore failed: could not stage the snapshot: {e}");
        return;
    }
    if let Err(e) = store::db::backup::integrity_check(&tmp) {
        tracing::error!(
            "Staged restore refused: snapshot {} is corrupt: {e}",
            entry.name
        );
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(dir.join(PENDING_RESTORE_FILE));
        return;
    }
    let had_live = live.exists();
    if had_live && let Err(e) = std::fs::copy(live, &pre_restore) {
        tracing::error!("Staged restore failed: could not save the live database: {e}");
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    if let Err(e) = std::fs::rename(&tmp, live) {
        tracing::error!("Staged restore failed: could not put the snapshot in place: {e}");
        let _ = std::fs::remove_file(&tmp);
        if had_live {
            match std::fs::copy(&pre_restore, live) {
                Ok(_) => {
                    let _ = std::fs::remove_file(&pre_restore);
                }
                Err(rollback) => tracing::error!(
                    "Staged restore rollback failed: live database preserved at {}: {rollback}",
                    pre_restore.display()
                ),
            }
        }
        return;
    }
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(live.with_file_name(format!("{live_name}{suffix}")));
    }
    let _ = std::fs::remove_file(&pre_restore);
    let _ = std::fs::remove_file(dir.join(PENDING_RESTORE_FILE));
    tracing::warn!(
        "Restored {} from backup {}; the gateway is starting on the restored state",
        live.display(),
        entry.name
    );
}
/// What a snapshot says about the key that wrote it.
enum BackupKeyMeta {
    /// No manifest (legacy snapshot).
    Missing,
    /// Manifest present and written without a `secret.key` file (env master key).
    EnvMasterKey,
    /// Fingerprint recorded from the writer's `secret.key`.
    Fingerprint(String),
}

fn manifest_key_meta(backups: &Path, name: &str) -> Result<BackupKeyMeta, String> {
    let path = backups.join(format!("{}.manifest.json", name.trim_end_matches(".db")));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BackupKeyMeta::Missing),
        Err(e) => {
            return Err(format!(
                "backup manifest {} is unreadable: {e}",
                path.display()
            ));
        }
    };
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("backup manifest {} is invalid: {e}", path.display()))?;
    match value.get("key_fingerprint") {
        Some(serde_json::Value::String(fingerprint)) if !fingerprint.is_empty() => {
            Ok(BackupKeyMeta::Fingerprint(fingerprint.clone()))
        }
        Some(serde_json::Value::Null) | None => Ok(BackupKeyMeta::EnvMasterKey),
        Some(_) => Err(format!(
            "backup manifest {} has an invalid key_fingerprint",
            path.display()
        )),
    }
}

/// A backup must be restored under the same master key that wrote it. New
/// backups carry the key fingerprint in a manifest; legacy backups carry a
/// `secret-*.key` copy, which is read for verification but never written over
/// the live key. A snapshot whose key cannot be established is refused rather
/// than restored blindly.
fn verify_backup_key(dir: &Path, backups: &Path, name: &str) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let live = store::db::backup::key_fingerprint(dir);
    let manifest = manifest_key_meta(backups, name)?;
    let legacy = backups.join(name.replacen("data-", "secret-", 1).replace(".db", ".key"));
    let legacy_fp = std::fs::read(&legacy)
        .ok()
        .map(|raw| hex::encode(Sha256::digest(raw)));
    let mismatch = || {
        format!(
            "backup {name} was written with a different master key; run this node on the key that wrote it (secret.key or RAPROUTER_MASTER_KEY)"
        )
    };
    let written_without_key = || {
        format!(
            "backup {name} was written without a master key, but this node has one; refusing to mix key material"
        )
    };
    match (live, manifest, legacy_fp) {
        (Some(actual), BackupKeyMeta::Fingerprint(want), _) if actual != want => Err(mismatch()),
        (Some(_), BackupKeyMeta::Fingerprint(_), _) => Ok(()),
        (Some(_), BackupKeyMeta::EnvMasterKey, _) => Err(written_without_key()),
        (Some(actual), BackupKeyMeta::Missing, Some(want)) if actual != want => Err(mismatch()),
        (Some(_), BackupKeyMeta::Missing, Some(_)) => Ok(()),
        (Some(_), BackupKeyMeta::Missing, None) => Err(format!(
            "backup {name} has no key fingerprint and no paired secret key; refusing an unverifiable restore"
        )),
        (None, _, Some(_)) => Err(format!(
            "this node has no secret.key; restore needs the key that wrote {name}"
        )),
        (None, BackupKeyMeta::Fingerprint(_), None) => Err(format!(
            "this node has no secret.key; restore needs the key that wrote {name}"
        )),
        // Both sides use the environment master key, or a legacy snapshot
        // predates key material entirely: there is no file key that a restore
        // could silently mismatch.
        (None, BackupKeyMeta::EnvMasterKey, None) | (None, BackupKeyMeta::Missing, None) => Ok(()),
    }
}
pub async fn cancel_pending_restore() -> Response {
    cancel_pending_restore_in(Path::new(".")).await
}
pub async fn cancel_pending_restore_in(dir: &Path) -> Response {
    let existed = std::fs::remove_file(dir.join(PENDING_RESTORE_FILE)).is_ok();
    Json(json!({ "ok": true, "cancelled": existed })).into_response()
}
#[derive(Debug, serde::Serialize)]
struct BackupEntry {
    name: String,
    size_bytes: u64,
    modified_at: i64,
    has_key: bool,
}

fn backup_entries(dir: &Path) -> Vec<BackupEntry> {
    let backups = backup_dir_in(dir);
    let Ok(read) = std::fs::read_dir(&backups) else {
        return Vec::new();
    };
    let mut out: Vec<BackupEntry> = read
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("data-") || !name.ends_with(".db") {
                return None;
            }
            let meta = entry.metadata().ok()?;
            let modified_at = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let key_name = name.replacen("data-", "secret-", 1).replace(".db", ".key");
            Some(BackupEntry {
                name,
                size_bytes: meta.len(),
                modified_at,
                has_key: backups.join(key_name).is_file(),
            })
        })
        .collect();
    out.sort_by(|a, b| b.modified_at.cmp(&a.modified_at).then(b.name.cmp(&a.name)));
    out
}

pub async fn list_backups() -> Response {
    Json(json!({ "data": backup_entries(Path::new(".")) })).into_response()
}

pub async fn create_backup(State(pool): State<SharedState>) -> Response {
    let dir = Path::new(".");
    let backups = backup_dir_in(dir);
    if let Err(e) = std::fs::create_dir_all(&backups) {
        return crate::transport::api::internal_error("backup directory", e);
    }
    match store::db::backup::run_backup(&pool, &backups, crate::infra::paths::database()).await {
        Ok(_) => (
            axum::http::StatusCode::OK,
            Json(json!({ "ok": true, "data": backup_entries(dir) })),
        )
            .into_response(),
        Err(e) => crate::transport::api::internal_error("backup", e),
    }
}

#[derive(Debug, Deserialize)]
pub struct RestoreInput {
    pub name: String,
}

fn valid_backup_name(name: &str) -> bool {
    name.starts_with("data-")
        && name.ends_with(".db")
        && !name.contains(['/', '\\'])
        && !name.contains("..")
        && name.len() <= 160
}

pub async fn stage_restore(Json(input): Json<RestoreInput>) -> Response {
    let name = input.name.trim();
    if !valid_backup_name(name) {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            engine::errors::body(
                "backup_name_invalid",
                "backup name must be a data-*.db file in the backups directory",
            ),
        )
            .into_response();
    }
    let dir = Path::new(".");
    let backups = backup_dir_in(dir);
    let src = backups.join(name);
    if !src.is_file() {
        return (
            axum::http::StatusCode::NOT_FOUND,
            engine::errors::body("backup_not_found", "backup not found"),
        )
            .into_response();
    }
    let check_path = src.clone();
    let integrity =
        tokio::task::spawn_blocking(move || store::db::backup::integrity_check(&check_path)).await;
    match integrity {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            tracing::warn!("Backup {name} refused: {e}");
            return (
                axum::http::StatusCode::BAD_REQUEST,
                engine::errors::body(
                    "backup_corrupt",
                    "backup failed its integrity check; refusing to stage a restore",
                ),
            )
                .into_response();
        }
        Err(e) => {
            return crate::transport::api::internal_error("backup integrity check", e);
        }
    }
    if let Err(reason) = verify_backup_key(dir, &backups, name) {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            engine::errors::body("backup_key_mismatch", reason),
        )
            .into_response();
    }
    let pending = PendingRestore {
        name: name.to_string(),
        requested_at: chrono::Utc::now().timestamp(),
    };
    match serde_json::to_vec(&pending)
        .map_err(|e| e.to_string())
        .and_then(|body| {
            std::fs::write(dir.join(PENDING_RESTORE_FILE), body).map_err(|e| e.to_string())
        }) {
        Ok(_) => (
            axum::http::StatusCode::OK,
            Json(json!({
                "ok": true,
                "staged": name,
                "restart_required": true
            })),
        )
            .into_response(),
        Err(e) => crate::transport::api::internal_error("stage restore", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use std::str::FromStr;

    async fn write_snapshot(path: &std::path::Path) {
        write_db(path, "restored").await;
    }

    async fn write_db(path: &std::path::Path, value: &str) {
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
        sqlx::query("INSERT INTO t (v) VALUES (?)")
            .bind(value)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }

    async fn rows(path: &std::path::Path) -> i64 {
        let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}?mode=ro", path.display()))
            .unwrap();
        let pool = SqlitePoolOptions::new()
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
    }

    async fn value(path: &std::path::Path) -> String {
        let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}?mode=ro", path.display()))
            .unwrap();
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        let v: String = sqlx::query_scalar("SELECT v FROM t LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        pool.close().await;
        v
    }

    fn write_manifest(dir: &std::path::Path, name: &str, fingerprint: Option<&str>) {
        let manifest = serde_json::json!({
            "format": "raprouter-backup",
            "version": 1,
            "db": name,
            "key_fingerprint": fingerprint,
        });
        let path = dir
            .join(BACKUP_DIR)
            .join(format!("{}.manifest.json", name.trim_end_matches(".db")));
        std::fs::write(path, manifest.to_string()).unwrap();
    }

    fn fingerprint(key: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(key))
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-restore-{tag}-{}",
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_pending(dir: &std::path::Path, name: &str) {
        let pending = serde_json::json!({ "name": name, "requested_at": 0 });
        std::fs::write(dir.join(PENDING_RESTORE_FILE), pending.to_string()).unwrap();
    }

    #[test]
    fn backup_names_are_confined_to_the_backup_directory() {
        assert!(valid_backup_name("data-2026-12-07-120000.db"));
        assert!(!valid_backup_name("../data-x.db"));
        assert!(!valid_backup_name("data-../../x.db"));
        assert!(!valid_backup_name("secret-x.key"));
        assert!(!valid_backup_name("data-x.db/evil"));
    }

    #[tokio::test]
    async fn no_pending_restore_is_a_noop() {
        let dir = temp_dir("noop");
        apply_pending_restore_in(&dir);
        assert!(!dir.join("data.db").exists());
        assert!(!dir.join(PENDING_RESTORE_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn restore_replaces_db_and_drops_wal() {
        let dir = temp_dir("happy");
        let backups = dir.join(BACKUP_DIR);
        std::fs::create_dir_all(&backups).unwrap();
        let snap = "data-2026-12-02T04-00-00.db";
        write_snapshot(&backups.join(snap)).await;
        std::fs::write(
            backups.join(snap.replacen("data-", "secret-", 1).replace(".db", ".key")),
            b"KEY123",
        )
        .unwrap();
        std::fs::write(dir.join("secret.key"), b"KEY123").unwrap();
        write_pending(&dir, snap);

        // stale WAL sidecars that must be dropped by the restore
        std::fs::write(dir.join("data.db-wal"), b"stale").unwrap();
        std::fs::write(dir.join("data.db-shm"), b"stale").unwrap();

        apply_pending_restore_in(&dir);

        assert_eq!(rows(&dir.join("data.db")).await, 1);
        assert_eq!(std::fs::read(dir.join("secret.key")).unwrap(), b"KEY123");
        assert!(!dir.join("data.db-wal").exists());
        assert!(!dir.join("data.db-shm").exists());
        assert!(!dir.join(PENDING_RESTORE_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn restore_refuses_a_mismatched_master_key() {
        let dir = temp_dir("mismatch");
        let backups = dir.join(BACKUP_DIR);
        std::fs::create_dir_all(&backups).unwrap();
        let snap = "data-2026-12-02T05-00-00.db";
        write_snapshot(&backups.join(snap)).await;
        std::fs::write(
            backups.join(snap.replacen("data-", "secret-", 1).replace(".db", ".key")),
            b"KEY123",
        )
        .unwrap();
        std::fs::write(dir.join("secret.key"), b"OTHERKEY").unwrap();
        write_pending(&dir, snap);

        apply_pending_restore_in(&dir);

        assert!(
            !dir.join("data.db").exists(),
            "a backup written under another key must not replace the live DB"
        );
        assert_eq!(std::fs::read(dir.join("secret.key")).unwrap(), b"OTHERKEY");
        assert!(dir.join(PENDING_RESTORE_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn restore_refuses_a_manifest_key_mismatch() {
        let dir = temp_dir("mismatch-manifest");
        let backups = dir.join(BACKUP_DIR);
        std::fs::create_dir_all(&backups).unwrap();
        let snap = "data-2026-12-02T05-30-00.db";
        write_snapshot(&backups.join(snap)).await;
        std::fs::write(dir.join("secret.key"), b"OTHERKEY").unwrap();
        write_manifest(&dir, snap, Some(&fingerprint(b"KEY123")));
        write_pending(&dir, snap);

        apply_pending_restore_in(&dir);

        assert!(
            !dir.join("data.db").exists(),
            "a snapshot whose manifest fingerprint does not match must be refused"
        );
        assert!(dir.join(PENDING_RESTORE_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    const RESTORE_CHILD_DIR: &str = "RAPROUTER_RESTORE_CHILD_DIR";

    #[tokio::test]
    async fn restore_on_boot_checks_the_env_master_key() {
        const CHILD: &str =
            "transport::api::config::backups::tests::restore_on_boot_checks_the_env_master_key";
        let env_key = [0x5a; 32];
        if let Some(dir) = std::env::var_os(RESTORE_CHILD_DIR) {
            let dir = std::path::PathBuf::from(dir);
            let backups = dir.join(BACKUP_DIR);
            std::fs::create_dir_all(&backups).unwrap();
            let foreign = "data-2026-12-10T01-00-00.db";
            let own = "data-2026-12-10T02-00-00.db";
            write_snapshot(&backups.join(foreign)).await;
            write_manifest(&dir, foreign, Some(&fingerprint(&[0x3c; 32])));
            write_pending(&dir, foreign);

            apply_pending_restore_in(&dir);

            assert!(
                !dir.join("data.db").exists(),
                "a snapshot written under another key must be refused on an env-keyed node"
            );
            assert!(dir.join(PENDING_RESTORE_FILE).exists());

            write_snapshot(&backups.join(own)).await;
            write_manifest(&dir, own, Some(&fingerprint(&env_key)));
            write_pending(&dir, own);

            apply_pending_restore_in(&dir);

            assert_eq!(
                rows(&dir.join("data.db")).await,
                1,
                "a snapshot written under this node's env key must be restored at boot"
            );
            assert!(!dir.join(PENDING_RESTORE_FILE).exists());
            assert!(
                !dir.join("secret.key").exists(),
                "an env-keyed node must not gain a secret.key from a restore"
            );
            return;
        }

        let dir = temp_dir("env-key");
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CHILD, "--test-threads=1"])
            .env(RESTORE_CHILD_DIR, &dir)
            .env("RAPROUTER_MASTER_KEY", hex::encode(env_key))
            .status();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(result.unwrap().success(), "child regression test failed");
    }

    #[tokio::test]
    async fn restore_refuses_an_unverifiable_snapshot() {
        let dir = temp_dir("unverifiable");
        let backups = dir.join(BACKUP_DIR);
        std::fs::create_dir_all(&backups).unwrap();
        let snap = "data-2026-12-02T06-00-00.db";
        write_snapshot(&backups.join(snap)).await;
        std::fs::write(dir.join("secret.key"), b"KEY123").unwrap();
        write_pending(&dir, snap);

        apply_pending_restore_in(&dir);

        assert!(
            !dir.join("data.db").exists(),
            "a snapshot with no fingerprint or paired key must not be restored blindly"
        );
        assert!(dir.join(PENDING_RESTORE_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn restore_refuses_a_corrupt_snapshot_and_keeps_the_live_db() {
        let dir = temp_dir("corrupt");
        let backups = dir.join(BACKUP_DIR);
        std::fs::create_dir_all(&backups).unwrap();
        let live = dir.join("data.db");
        write_db(&live, "live").await;
        let snap = "data-2026-12-02T06-30-00.db";
        std::fs::write(backups.join(snap), b"truncated snapshot").unwrap();
        std::fs::write(dir.join("secret.key"), b"KEY123").unwrap();
        write_manifest(&dir, snap, Some(&fingerprint(b"KEY123")));
        write_pending(&dir, snap);

        apply_pending_restore_in(&dir);

        assert_eq!(value(&live).await, "live", "the live DB must stay intact");
        assert!(!dir.join("data.db.restoring").exists());
        assert!(!dir.join("data.db.pre-restore").exists());
        assert!(!dir.join(PENDING_RESTORE_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn missing_snapshot_clears_pending_and_touches_nothing() {
        let dir = temp_dir("missing-snap");
        let backups = dir.join(BACKUP_DIR);
        std::fs::create_dir_all(&backups).unwrap();
        write_pending(&dir, "data-nonexistent.db");
        std::fs::write(dir.join("secret.key"), b"OLD").unwrap();

        apply_pending_restore_in(&dir);

        assert!(!dir.join("data.db").exists());
        assert_eq!(std::fs::read(dir.join("secret.key")).unwrap(), b"OLD");
        assert!(!dir.join(PENDING_RESTORE_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn missing_paired_key_restores_db_but_leaves_secret() {
        let dir = temp_dir("missing-key");
        let backups = dir.join(BACKUP_DIR);
        std::fs::create_dir_all(&backups).unwrap();
        write_snapshot(&backups.join("data-2026-12-02T04-00-00.db")).await;
        write_pending(&dir, "data-2026-12-02T04-00-00.db");

        apply_pending_restore_in(&dir);

        assert_eq!(rows(&dir.join("data.db")).await, 1);
        assert!(!dir.join("secret.key").exists());
        assert!(!dir.join(PENDING_RESTORE_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[tokio::test]
    async fn cancel_pending_restore_removes_file_and_reports_true() {
        let dir = temp_dir("cancel-exists");
        write_pending(&dir, "data-x.db");

        let res = cancel_pending_restore_in(&dir).await;

        assert_eq!(res.status(), axum::http::StatusCode::OK);
        let bytes = axum::body::to_bytes(res.into_body(), 4096).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["cancelled"], true);
        assert!(!dir.join(PENDING_RESTORE_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn cancel_pending_restore_without_file_reports_false() {
        let dir = temp_dir("cancel-absent");

        let res = cancel_pending_restore_in(&dir).await;

        assert_eq!(res.status(), axum::http::StatusCode::OK);
        let bytes = axum::body::to_bytes(res.into_body(), 4096).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["cancelled"], false);
        assert!(!dir.join(PENDING_RESTORE_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
