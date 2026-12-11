use crate::logs;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

pub const SEV_INFO: &str = "info";
pub const SEV_SUCCESS: &str = "success";
pub const SEV_WARN: &str = "warn";
pub const SEV_ALERT: &str = "alert";

/// Notifications are an activity feed, not an audit trail, so the oldest rows
/// are trimmed on write. The audit log keeps the permanent record.
pub const MAX_KEPT: i64 = 2000;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Notification {
    pub id: String,
    pub ts: String,
    pub kind: String,
    pub severity: String,
    pub title: String,
    pub body: String,
    pub link: Option<String>,
    pub meta_json: String,
    pub read_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewNotification {
    pub kind: String,
    pub severity: String,
    pub title: String,
    pub body: String,
    pub link: Option<String>,
    pub meta: Value,
}

impl NewNotification {
    pub fn new(
        kind: &str,
        severity: &str,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.to_string(),
            severity: severity.to_string(),
            title: title.into(),
            body: body.into(),
            link: None,
            meta: json!({}),
        }
    }
    pub fn link(mut self, link: &str) -> Self {
        self.link = Some(link.to_string());
        self
    }
    pub fn meta(mut self, meta: Value) -> Self {
        self.meta = meta;
        self
    }
}

pub async fn create(pool: &SqlitePool, new: &NewNotification) -> Result<Notification, sqlx::Error> {
    let row = Notification {
        id: engine::domain::ids::new_id(),
        ts: engine::domain::time::now_wib(),
        kind: new.kind.clone(),
        severity: new.severity.clone(),
        title: new.title.clone(),
        body: new.body.clone(),
        link: new.link.clone(),
        meta_json: serde_json::to_string(&new.meta).unwrap_or_else(|_| "{}".to_string()),
        read_at: None,
    };
    sqlx::query(
        "INSERT INTO notifications (id, ts, kind, severity, title, body, link, meta_json) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&row.id)
    .bind(&row.ts)
    .bind(&row.kind)
    .bind(&row.severity)
    .bind(&row.title)
    .bind(&row.body)
    .bind(&row.link)
    .bind(&row.meta_json)
    .execute(pool)
    .await?;
    let _ = sqlx::query(
        "DELETE FROM notifications WHERE id IN \
         (SELECT id FROM notifications ORDER BY ts DESC, rowid DESC LIMIT -1 OFFSET ?)",
    )
    .bind(MAX_KEPT)
    .execute(pool)
    .await;
    engine::domain::events::publish_notification(engine::domain::events::NotificationEvent {
        id: row.id.clone(),
        ts: row.ts.clone(),
        kind: row.kind.clone(),
        severity: row.severity.clone(),
        title: row.title.clone(),
        body: row.body.clone(),
        link: row.link.clone(),
        meta_json: row.meta_json.clone(),
        read_at: None,
    });
    Ok(row)
}

#[derive(Debug, Clone)]
pub struct ListQuery {
    pub limit: i64,
    pub offset: i64,
    pub unread_only: bool,
    pub kind: Option<String>,
}

pub async fn list(pool: &SqlitePool, query: &ListQuery) -> (Vec<Notification>, i64) {
    let mut rows: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT id, ts, kind, severity, title, body, link, meta_json, read_at \
                           FROM notifications WHERE 1=1",
    );
    let mut total: QueryBuilder<Sqlite> =
        QueryBuilder::new("SELECT COUNT(*) FROM notifications WHERE 1=1");
    for builder in [&mut rows, &mut total] {
        if query.unread_only {
            builder.push(" AND read_at IS NULL");
        }
        if let Some(kind) = query.kind.as_deref() {
            builder.push(" AND kind = ").push_bind(kind);
        }
    }
    rows.push(" ORDER BY ts DESC, rowid DESC LIMIT ")
        .push_bind(query.limit)
        .push(" OFFSET ")
        .push_bind(query.offset);
    let rows = rows
        .build_query_as::<Notification>()
        .fetch_all(pool)
        .await
        .unwrap_or_default();
    let total = total
        .build_query_scalar::<i64>()
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    (rows, total)
}

pub async fn unread_count(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM notifications WHERE read_at IS NULL")
        .fetch_one(pool)
        .await
        .unwrap_or(0)
}

pub async fn mark_read(pool: &SqlitePool, id: &str) -> Result<u64, sqlx::Error> {
    let result =
        sqlx::query("UPDATE notifications SET read_at = ? WHERE id = ? AND read_at IS NULL")
            .bind(engine::domain::time::now_wib())
            .bind(id)
            .execute(pool)
            .await?;
    Ok(result.rows_affected())
}

pub async fn mark_all_read(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("UPDATE notifications SET read_at = ? WHERE read_at IS NULL")
        .bind(engine::domain::time::now_wib())
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

pub async fn clear_read(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM notifications WHERE read_at IS NOT NULL")
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

pub async fn delete(pool: &SqlitePool, id: &str) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("DELETE FROM notifications WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

/// Audit events are the server's own "something happened" channel: logins,
/// key and provider changes, config imports, sync runs, and blocked requests.
pub fn from_security_event(ev: &logs::SecurityEvent) -> NewNotification {
    let severity = match ev.severity.as_str() {
        logs::SEV_ALERT => SEV_ALERT,
        logs::SEV_WARN => SEV_WARN,
        _ if ev.outcome == logs::OUT_ALLOW => SEV_SUCCESS,
        _ => SEV_INFO,
    };
    let (kind, link) = match ev.category.as_str() {
        logs::CAT_ACCESS => ("security", "audit"),
        logs::CAT_RATE => ("limit", "audit"),
        logs::CAT_KEY => ("key", "api-keys"),
        logs::CAT_PROVIDER => ("provider", "providers"),
        logs::CAT_CONFIG => ("config", "settings"),
        _ => ("system", "overview"),
    };
    let mut body = ev.message.clone();
    if let Some(reason) = ev.reason.as_deref().filter(|v| !v.is_empty()) {
        body.push_str(". ");
        body.push_str(reason);
    }
    if let Some(key) = ev.key_name.as_deref().filter(|v| !v.is_empty()) {
        body.push_str(". Key: ");
        body.push_str(key);
    }
    if let Some(ip) = ev.client_ip.as_deref().filter(|v| !v.is_empty()) {
        body.push_str(". IP: ");
        body.push_str(ip);
    }
    NewNotification::new(kind, severity, action_label(&ev.action), body)
        .link(link)
        .meta(json!({
            "action": ev.action,
            "category": ev.category,
            "outcome": ev.outcome,
            "audit_severity": ev.severity,
        }))
}

/// One-time backfill: dashboards before the English switch stored Indonesian
/// event titles. Renaming them in place keeps notification history readable
/// after the UI moved to English; the update is idempotent.
pub async fn localize_legacy_titles(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
    const LEGACY: &[(&str, &str)] = &[
        ("Gateway aktif", "Gateway online"),
        ("Login dasbor berhasil", "Dashboard login succeeded"),
        ("Login dasbor ditolak", "Dashboard login rejected"),
        ("Sesi dasbor dipulihkan", "Dashboard session restored"),
        ("Token sesi ditolak", "Session token rejected"),
        ("Login pengguna berhasil", "User login succeeded"),
        ("Login pengguna ditolak", "User login rejected"),
        ("Permintaan diblokir limit", "Request rate limited"),
        ("Permintaan kena limit", "Request rate limited"),
        ("Permintaan ditolak", "Request rejected"),
        ("Permintaan gagal", "Request failed"),
        ("Upstream gagal", "Upstream failed"),
        ("Kunci API dibuat", "API key created"),
        ("Kunci API dihapus", "API key deleted"),
        ("Aksi massal kunci API", "API key bulk action"),
        ("Secret kunci API diputar", "API key secret rotated"),
        ("Kunci API diaktifkan", "API key enabled"),
        ("Kunci API dinonaktifkan", "API key disabled"),
        ("Kunci API diperbarui", "API key updated"),
        ("Default kunci API diubah", "API key defaults updated"),
        ("Provider dihapus", "Provider deleted"),
        ("Kunci provider ditambahkan", "Provider key added"),
        ("Kunci provider dihapus", "Provider key deleted"),
        ("Kunci provider diperbarui", "Provider key updated"),
        (
            "Kunci utama provider diganti",
            "Provider primary key replaced",
        ),
        (
            "Kunci utama provider dibersihkan",
            "Provider primary key cleared",
        ),
        ("Konfigurasi diekspor", "Configuration exported"),
        ("Konfigurasi diimpor", "Configuration imported"),
        ("Riwayat usage dipangkas", "Usage history pruned"),
        ("Cache respons dibersihkan", "Response cache purged"),
        ("Sinkronisasi ditolak", "Sync rejected"),
        ("Sinkronisasi diterima", "Sync accepted"),
        ("Target sinkronisasi ditambahkan", "Sync target added"),
        ("Sinkronisasi berhasil", "Sync completed"),
        ("Sinkronisasi gagal", "Sync failed"),
        ("Sinkronisasi massal", "Bulk sync"),
        ("Token sinkronisasi diperbarui", "Sync token updated"),
        ("Provider berhenti sementara", "Provider paused"),
        ("Provider pulih", "Provider recovered"),
        ("Peristiwa tercatat", "Event recorded"),
    ];
    let mut total = 0;
    for (old, new) in LEGACY {
        total += sqlx::query("UPDATE notifications SET title = ? WHERE title = ?")
            .bind(new)
            .bind(old)
            .execute(pool)
            .await?
            .rows_affected();
    }
    Ok(total)
}

fn action_label(action: &str) -> &'static str {
    match action {
        "login_succeeded" => "Dashboard login succeeded",
        "login_rejected" => "Dashboard login rejected",
        "token_exchange_succeeded" => "Dashboard session restored",
        "token_exchange_rejected" => "Session token rejected",
        "user_session_succeeded" => "User login succeeded",
        "user_session_rejected" => "User login rejected",
        "rate_limit_blocked" => "Request rate limited",
        "api_key_created" => "API key created",
        "api_key_deleted" => "API key deleted",
        "api_key_bulk_action" => "API key bulk action",
        "api_key_secret_rotated" => "API key secret rotated",
        "api_key_enabled" => "API key enabled",
        "api_key_disabled" => "API key disabled",
        "api_key_updated" => "API key updated",
        "api_key_bansos_published" => "API key put on bansos page",
        "api_key_bansos_unpublished" => "API key taken off bansos page",
        "key_defaults_updated" => "API key defaults updated",
        "provider_deleted" => "Provider deleted",
        "provider_key_added" => "Provider key added",
        "provider_key_deleted" => "Provider key deleted",
        "provider_key_updated" => "Provider key updated",
        "provider_primary_key_updated" => "Provider primary key replaced",
        "provider_primary_key_cleared" => "Provider primary key cleared",
        "config_exported" => "Configuration exported",
        "config_imported" => "Configuration imported",
        "usage_pruned" => "Usage history pruned",
        "response_cache_purged" => "Response cache purged",
        "sync_apply_rejected" => "Sync rejected",
        "sync_apply_accepted" => "Sync accepted",
        "sync_target_created" => "Sync target added",
        "sync_run_succeeded" => "Sync completed",
        "sync_run_failed" => "Sync failed",
        "sync_run_all" => "Bulk sync",
        "sync_token_updated" => "Sync token updated",
        "provider_breaker_open" => "Provider paused",
        "provider_breaker_closed" => "Provider recovered",
        "request_failed" => "Request failed",
        "gateway_started" => "Gateway online",
        _ => "Event recorded",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> (std::path::PathBuf, SqlitePool) {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-notifications-{}-{}",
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

    #[tokio::test]
    async fn creates_lists_and_marks_read() {
        let (dir, pool) = pool().await;
        let first = create(
            &pool,
            &NewNotification::new("key", SEV_SUCCESS, "API key created", "Test key")
                .link("api-keys"),
        )
        .await
        .unwrap();
        create(
            &pool,
            &NewNotification::new("request", SEV_WARN, "Request failed", "HTTP 500"),
        )
        .await
        .unwrap();

        let (rows, total) = list(
            &pool,
            &ListQuery {
                limit: 20,
                offset: 0,
                unread_only: false,
                kind: None,
            },
        )
        .await;
        assert_eq!(total, 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(unread_count(&pool).await, 2);
        assert!(rows.iter().any(|row| row.id == first.id));

        let (unread_rows, unread_total) = list(
            &pool,
            &ListQuery {
                limit: 20,
                offset: 0,
                unread_only: true,
                kind: Some("request".into()),
            },
        )
        .await;
        assert_eq!(unread_total, 1);
        assert_eq!(unread_rows.len(), 1);
        assert_eq!(unread_rows[0].kind, "request");

        assert_eq!(mark_read(&pool, &first.id).await.unwrap(), 1);
        assert_eq!(mark_read(&pool, &first.id).await.unwrap(), 0);
        assert_eq!(unread_count(&pool).await, 1);
        assert_eq!(mark_all_read(&pool).await.unwrap(), 1);
        assert_eq!(unread_count(&pool).await, 0);
        assert_eq!(clear_read(&pool).await.unwrap(), 2);
        assert_eq!(delete(&pool, "missing").await.unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn security_events_map_to_indonesian_notifications() {
        let event = logs::SecurityEvent::new(
            logs::SEV_WARN,
            logs::CAT_ACCESS,
            "login_rejected",
            logs::OUT_DENY,
            "Dashboard login rejected: wrong password",
        )
        .reason("throttled")
        .client(Some("10.0.0.2".into()), None);
        let new = from_security_event(&event);
        assert_eq!(new.kind, "security");
        assert_eq!(new.severity, SEV_WARN);
        assert_eq!(new.title, "Dashboard login rejected");
        assert_eq!(new.link.as_deref(), Some("audit"));
        assert!(new.body.contains("throttled"));
        assert!(new.body.contains("10.0.0.2"));

        let success = logs::SecurityEvent::new(
            logs::SEV_NOTICE,
            logs::CAT_KEY,
            "api_key_created",
            logs::OUT_ALLOW,
            "Created secret key",
        );
        let new = from_security_event(&success);
        assert_eq!(new.severity, SEV_SUCCESS);
        assert_eq!(new.link.as_deref(), Some("api-keys"));
    }
}
