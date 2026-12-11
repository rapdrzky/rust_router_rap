use serde::Serialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::sync::OnceLock;
use tokio::sync::mpsc;
pub const SEV_ALERT: &str = "alert";
pub const SEV_WARN: &str = "warn";
pub const SEV_NOTICE: &str = "notice";
pub const CAT_ACCESS: &str = "access";
pub const CAT_RATE: &str = "rate";
pub const CAT_KEY: &str = "key";
pub const CAT_PROVIDER: &str = "provider";
pub const CAT_CONFIG: &str = "config";
pub const OUT_ALLOW: &str = "allow";
pub const OUT_DENY: &str = "deny";
pub const OUT_ERROR: &str = "error";
#[derive(Clone, Debug)]
pub struct SecurityEvent {
    pub severity: String,
    pub category: String,
    pub action: String,
    pub outcome: String,
    pub message: String,
    pub reason: Option<String>,
    pub key_name: Option<String>,
    pub client_ip: Option<String>,
    pub client_region: Option<String>,
    pub method: Option<String>,
    pub path: Option<String>,
    pub details: Value,
}
impl Default for SecurityEvent {
    fn default() -> Self {
        Self {
            severity: String::new(),
            category: String::new(),
            action: String::new(),
            outcome: String::new(),
            message: String::new(),
            reason: None,
            key_name: None,
            client_ip: None,
            client_region: None,
            method: None,
            path: None,
            details: json!({}),
        }
    }
}
impl SecurityEvent {
    pub fn new(
        severity: &str,
        category: &str,
        action: &str,
        outcome: &str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: severity.to_string(),
            category: category.to_string(),
            action: action.to_string(),
            outcome: outcome.to_string(),
            message: message.into(),
            ..Self::default()
        }
    }
    pub fn reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }
    pub fn key(mut self, name: impl Into<String>) -> Self {
        self.key_name = Some(name.into());
        self
    }
    pub fn client(mut self, ip: Option<String>, region: Option<String>) -> Self {
        self.client_ip = ip;
        self.client_region = region;
        self
    }
    pub fn request(mut self, method: &str, path: &str) -> Self {
        self.method = Some(method.to_string());
        self.path = Some(path.to_string());
        self
    }
    pub fn detail(mut self, key: &str, value: Value) -> Self {
        if let Value::Object(map) = &mut self.details {
            map.insert(key.to_string(), value);
        }
        self
    }
    pub fn line(&self) -> String {
        let mut out = format!(
            "{} [{}] {} {}",
            self.action, self.category, self.outcome, self.message
        );
        if let Some(reason) = &self.reason {
            out.push_str(&format!(" (reason: {reason})"));
        }
        if let Some(name) = &self.key_name {
            out.push_str(&format!(" key={name}"));
        }
        if let Some(ip) = &self.client_ip {
            out.push_str(&format!(" ip={ip}"));
        }
        if let Some(region) = &self.client_region {
            out.push_str(&format!(" region={region}"));
        }
        if let (Some(method), Some(path)) = (&self.method, &self.path) {
            out.push_str(&format!(" {method} {path}"));
        }
        if let Value::Object(map) = &self.details {
            for (k, v) in map {
                if v.is_null() {
                    continue;
                }
                let rendered = v
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| v.to_string());
                out.push_str(&format!(" {k}={rendered}"));
            }
        }
        out
    }
}
pub fn audit(ev: SecurityEvent) {
    match ev.severity.as_str() {
        SEV_ALERT | SEV_WARN => tracing::warn!(target: "audit", "{}", ev.line()),
        _ => tracing::info!(target: "audit", "{}", ev.line()),
    }
    if let Some(tx) = AUDIT_TX.get()
        && let Err(e) = tx.try_send(AuditMessage::Row(Box::new(ev)))
    {
        tracing::warn!("audit persistence queue unavailable; event kept in tracing only: {e}");
    }
}

enum AuditMessage {
    Row(Box<SecurityEvent>),
    Close(tokio::sync::oneshot::Sender<()>),
}

static AUDIT_TX: OnceLock<mpsc::Sender<AuditMessage>> = OnceLock::new();

/// Starts the single audit writer. Called once after SQLite is initialised.
/// The queue is bounded and `audit` uses `try_send`, so security logging can
/// never block a request.
pub fn init_audit_writer(pool: SqlitePool) {
    let (tx, mut rx) = mpsc::channel(1024);
    if AUDIT_TX.set(tx).is_err() {
        return;
    }
    tokio::spawn(async move {
        while let Some(message) = rx.recv().await {
            match message {
                AuditMessage::Row(event) => {
                    if let Err(e) = record_audit(&pool, &event).await {
                        tracing::error!("audit persistence failed: {e}");
                    }
                    let notification = crate::notifications::from_security_event(&event);
                    if let Err(e) = crate::notifications::create(&pool, &notification).await {
                        tracing::warn!("notification persistence failed: {e}");
                    }
                }
                AuditMessage::Close(ack) => {
                    let _ = ack.send(());
                    break;
                }
            }
        }
    });
}

/// Flushes queued audit rows before the process exits.
pub async fn audit_close() {
    let Some(tx) = AUDIT_TX.get() else {
        return;
    };
    let (ack, done) = tokio::sync::oneshot::channel();
    if tx.send(AuditMessage::Close(ack)).await.is_ok() {
        let _ = done.await;
    }
}

/// Append-only insert. There is deliberately no update or delete path here.
pub async fn record_audit(pool: &SqlitePool, ev: &SecurityEvent) -> Result<(), sqlx::Error> {
    let details_json = serde_json::to_string(&ev.details).unwrap_or_else(|_| "{}".to_string());
    sqlx::query(
        "INSERT INTO audit_logs \
         (id, ts, severity, category, action, outcome, message, reason, key_name, \
          client_ip, client_region, method, path, details_json) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(engine::domain::ids::new_id())
    .bind(engine::domain::time::now_wib())
    .bind(&ev.severity)
    .bind(&ev.category)
    .bind(&ev.action)
    .bind(&ev.outcome)
    .bind(&ev.message)
    .bind(&ev.reason)
    .bind(&ev.key_name)
    .bind(&ev.client_ip)
    .bind(&ev.client_region)
    .bind(&ev.method)
    .bind(&ev.path)
    .bind(details_json)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AuditLogRow {
    pub id: String,
    pub ts: String,
    pub severity: String,
    pub category: String,
    pub action: String,
    pub outcome: String,
    pub message: String,
    pub reason: Option<String>,
    pub key_name: Option<String>,
    pub client_ip: Option<String>,
    pub client_region: Option<String>,
    pub method: Option<String>,
    pub path: Option<String>,
    pub details_json: String,
}

pub struct AuditQuery {
    pub limit: u64,
    pub offset: u64,
    pub severity: Option<String>,
    pub category: Option<String>,
    pub outcome: Option<String>,
    pub q: Option<String>,
}

pub async fn list_audit_logs(pool: &SqlitePool, query: AuditQuery) -> (Vec<AuditLogRow>, i64) {
    let mut where_sql = String::from(" WHERE 1=1");
    let mut binds: Vec<String> = Vec::new();
    for (column, value) in [
        ("severity", query.severity),
        ("category", query.category),
        ("outcome", query.outcome),
    ] {
        if let Some(value) = value
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        {
            where_sql.push_str(&format!(" AND {column} = ?"));
            binds.push(value);
        }
    }
    if let Some(q) = query
        .q
        .map(|v| v.trim().chars().take(120).collect::<String>())
        .filter(|v| !v.is_empty())
    {
        where_sql.push_str(
            " AND (action LIKE ? ESCAPE '\\' OR message LIKE ? ESCAPE '\\' \
             OR key_name LIKE ? ESCAPE '\\' OR path LIKE ? ESCAPE '\\' \
             OR details_json LIKE ? ESCAPE '\\')",
        );
        // Escape LIKE wildcards so a user typing `%` or `_` searches for them
        // literally instead of matching everything.
        let escaped: String = q
            .chars()
            .flat_map(|ch| {
                if matches!(ch, '\\' | '%' | '_') {
                    vec!['\\', ch]
                } else {
                    vec![ch]
                }
            })
            .collect();
        let pattern = format!("%{escaped}%");
        for _ in 0..5 {
            binds.push(pattern.clone());
        }
    }
    let rows_sql = format!(
        "SELECT id, ts, severity, category, action, outcome, message, reason, key_name, \
                client_ip, client_region, method, path, details_json \
         FROM audit_logs{where_sql} ORDER BY ts DESC, id DESC LIMIT ? OFFSET ?"
    );
    let count_sql = format!("SELECT COUNT(*) FROM audit_logs{where_sql}");

    let mut rows_query = sqlx::query_as::<_, AuditLogRow>(sqlx::AssertSqlSafe(rows_sql));
    for bind in &binds {
        rows_query = rows_query.bind(bind);
    }
    let rows = rows_query
        .bind(query.limit.min(500) as i64)
        .bind(query.offset.min(1_000_000) as i64)
        .fetch_all(pool)
        .await
        .unwrap_or_default();

    let mut count_query = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(count_sql));
    for bind in &binds {
        count_query = count_query.bind(bind);
    }
    let total = count_query.fetch_one(pool).await.unwrap_or(0);
    (rows, total)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn audit_rows_are_appended_with_details() {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-audit-{}-{}",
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
        let event = SecurityEvent::new(
            SEV_WARN,
            CAT_CONFIG,
            "provider_updated",
            OUT_ALLOW,
            "provider settings changed",
        )
        .reason("admin request")
        .key("primary")
        .client(Some("10.0.0.2".into()), Some("Local".into()))
        .request("PUT", "/api/providers/1")
        .detail("provider", json!("p1"));
        record_audit(&pool, &event).await.unwrap();
        record_audit(
            &pool,
            &SecurityEvent::new(SEV_NOTICE, CAT_KEY, "key_revoked", OUT_ALLOW, "key revoked"),
        )
        .await
        .unwrap();

        let (severity, category, action, outcome, key_name, path, details): (
            String,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            String,
        ) = sqlx::query_as(
            "SELECT severity, category, action, outcome, key_name, path, details_json \
             FROM audit_logs WHERE action = 'provider_updated' LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            (
                severity.as_str(),
                category.as_str(),
                action.as_str(),
                outcome.as_str()
            ),
            (SEV_WARN, CAT_CONFIG, "provider_updated", OUT_ALLOW)
        );
        assert_eq!(key_name.as_deref(), Some("primary"));
        assert_eq!(path.as_deref(), Some("/api/providers/1"));
        assert!(details.contains("\"provider\":\"p1\""), "{details}");

        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_logs")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 2, "audit rows must be appended, never replaced");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn audit_query_filters_and_reports_total() {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-audit-query-{}-{}",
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
        for (severity, category, action) in [
            (SEV_WARN, CAT_CONFIG, "provider_updated"),
            (SEV_NOTICE, CAT_KEY, "key_created"),
            (SEV_WARN, CAT_ACCESS, "login_rejected"),
        ] {
            record_audit(
                &pool,
                &SecurityEvent::new(severity, category, action, OUT_ALLOW, action),
            )
            .await
            .unwrap();
        }
        let (rows, total) = list_audit_logs(
            &pool,
            AuditQuery {
                limit: 50,
                offset: 0,
                severity: Some(SEV_WARN.to_string()),
                category: None,
                outcome: None,
                q: None,
            },
        )
        .await;
        assert_eq!(total, 2);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.severity == SEV_WARN));

        let (rows, total) = list_audit_logs(
            &pool,
            AuditQuery {
                limit: 1,
                offset: 0,
                severity: None,
                category: None,
                outcome: None,
                q: Some("key_created".to_string()),
            },
        )
        .await;
        assert_eq!(total, 1);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].action, "key_created");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audit_line_carries_the_verdict_and_actor() {
        let ev = SecurityEvent::new(SEV_WARN, CAT_KEY, "api_key_missing", OUT_DENY, "no key")
            .client(Some("10.0.0.2".into()), Some("Local".into()))
            .request("GET", "/v1/models");
        let line = ev.line();
        assert!(line.starts_with("api_key_missing [key] deny no key"));
        assert!(line.contains("ip=10.0.0.2"));
        assert!(line.contains("GET /v1/models"));
    }
}
