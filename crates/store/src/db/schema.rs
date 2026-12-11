use super::cache::{evict_response_cache_over_cap, purge_orphan_response_cache};
use anyhow::Result;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use std::str::FromStr;
/// Stamped into the database header so a `RAPROUTER_DATABASE_PATH` pointing at
/// some other application's SQLite file is refused instead of migrated in place.
const APPLICATION_ID: i64 = 0x5252_5054; // "RRPT"

const RETIRED_TABLES: &[&str] = &[
    "playground_memories",
    "playground_assistant",
    "playground_personas",
    "security_events",
    "builder_prds",
    "builder_plans",
    "builder_plan_turns",
    "rapmes_settings",
    "rapmes_channels",
    "saver_strategies",
    "_sqlx_migrations",
];
const LATE_COLUMNS: &[(&str, &str)] = &[
    ("providers", "is_valid BOOLEAN"),
    ("providers", "validated_at DATETIME"),
    ("usage_logs", "cached_tokens INTEGER DEFAULT 0"),
    ("usage_logs", "client_name TEXT"),
    ("usage_logs", "key_id TEXT"),
    ("usage_logs", "client_ip TEXT"),
    ("usage_logs", "client_region TEXT"),
    ("usage_logs", "is_stream INTEGER DEFAULT 0"),
    ("usage_logs", "connection TEXT"),
    ("api_keys", "daily_quota INTEGER"),
    ("api_keys", "expires_at DATETIME"),
    ("api_keys", "token_limit INTEGER"),
    ("api_keys", "rpm INTEGER"),
    ("api_keys", "concurrency INTEGER"),
    ("api_keys", "response_footer TEXT"),
    ("api_keys", "last_used_at DATETIME"),
    ("provider_api_keys", "is_active INTEGER NOT NULL DEFAULT 1"),
    ("usage_logs", "user_ip TEXT"),
    ("provider_models", "response_footer TEXT"),
    ("providers", "response_footer TEXT"),
    ("providers", "proxy_id TEXT"),
    ("providers", "proxy_pool_id TEXT"),
    ("proxies", "is_valid BOOLEAN"),
    ("proxies", "validated_at DATETIME"),
    ("proxies", "exit_ip TEXT"),
    ("proxies", "exit_country TEXT"),
    ("proxies", "latency_ms INTEGER"),
    ("proxies", "error_message TEXT"),
    ("proxies", "kind TEXT NOT NULL DEFAULT 'forward'"),
    ("proxies", "relay_token_sealed TEXT"),
    ("response_cache", "cached_tokens INTEGER NOT NULL DEFAULT 0"),
    (
        "response_cache",
        "response_kind TEXT NOT NULL DEFAULT 'json'",
    ),
    ("response_cache", "last_used_at DATETIME"),
    ("response_cache", "hit_count INTEGER NOT NULL DEFAULT 0"),
    ("response_cache", "model_actual TEXT"),
    ("provider_models", "alias TEXT"),
    ("provider_models", "clone_of TEXT"),
    ("provider_models", "system_prompt TEXT"),
    ("provider_models", "source TEXT NOT NULL DEFAULT 'fetch'"),
    ("provider_models", "context_length INTEGER"),
    ("provider_models", "enabled BOOLEAN NOT NULL DEFAULT 1"),
    ("providers", "system_prompt TEXT"),
    ("providers", "rpm INTEGER"),
    ("providers", "timeout_secs INTEGER"),
    ("providers", "custom_headers TEXT"),
    ("api_keys", "key_prefix TEXT"),
    ("api_keys", "key_sealed TEXT"),
    ("playground_messages", "attachments TEXT"),
    ("playground_messages", "tool_calls TEXT"),
    ("playground_messages", "tool_call_id TEXT"),
    ("playground_messages", "finish_reason TEXT"),
    ("playground_sessions", "top_p REAL"),
    ("playground_sessions", "max_tokens INTEGER"),
    ("playground_sessions", "project_id TEXT"),
    ("playground_sessions", "folder_id TEXT"),
    ("provider_models", "modality TEXT"),
    ("usage_logs", "ttft_ms INTEGER"),
    ("usage_logs", "reasoning_tokens INTEGER NOT NULL DEFAULT 0"),
    ("usage_logs", "cost_micro_usd INTEGER NOT NULL DEFAULT 0"),
    ("usage_logs", "usage_estimated INTEGER NOT NULL DEFAULT 0"),
    ("usage_logs", "tag TEXT"),
    ("usage_logs", "attempts TEXT"),
    ("usage_daily", "cost_micro_usd INTEGER NOT NULL DEFAULT 0"),
    ("dashboard_sessions", "role TEXT NOT NULL DEFAULT 'admin'"),
    ("dashboard_sessions", "key_id TEXT"),
    ("playground_sessions", "key_id TEXT"),
    ("playground_projects", "key_id TEXT"),
    ("playground_folders", "key_id TEXT"),
    ("response_cache", "expires_at DATETIME"),
];
const RETIRED_COLUMNS: &[(&str, &str)] = &[
    ("api_keys", "multiplier_input"),
    ("api_keys", "multiplier_output"),
    ("usage_logs", "multiplier_input"),
    ("usage_logs", "multiplier_output"),
];
async fn converge_columns(pool: &SqlitePool, cols: &[(&str, &str)]) -> Result<()> {
    for (table, col_def) in cols {
        let table_exists: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name = '{table}'"
        )))
        .fetch_one(pool)
        .await?;
        if table_exists == 0 {
            continue;
        }
        let col_name = col_def.split_whitespace().next().unwrap_or_default();
        const ALLOWED_TABLES: &[&str] = &[
            "api_keys",
            "provider_api_keys",
            "provider_models",
            "providers",
            "proxies",
            "response_cache",
            "usage_logs",
            "usage_daily",
            "dashboard_sessions",
            "playground_messages",
            "playground_sessions",
        ];
        if !ALLOWED_TABLES.contains(table) {
            tracing::warn!(
                "converge_columns: rejected table '{}' not in allowlist",
                table
            );
            continue;
        }
        let pragma_names: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
            .bind(table)
            .fetch_all(pool)
            .await
            .unwrap_or_default();
        let column_exists = pragma_names.iter().any(|r| r.as_str() == col_name);
        if !column_exists {
            match sqlx::query(sqlx::AssertSqlSafe(format!(
                "ALTER TABLE {} ADD COLUMN {}",
                table, col_def
            )))
            .execute(pool)
            .await
            {
                Err(e) => {
                    tracing::error!(
                        "converge_columns: failed to add column {}.{}: {}",
                        table,
                        col_def,
                        e
                    );
                }
                _ => {
                    tracing::info!("converged schema: added {}.{}", table, col_name);
                }
            }
        }
    }
    Ok(())
}
async fn converge_retired_columns(pool: &SqlitePool, cols: &[(&str, &str)]) {
    for (table, col) in cols {
        const ALLOWED_TABLES: &[&str] = &[
            "api_keys",
            "provider_api_keys",
            "provider_models",
            "providers",
            "proxies",
            "response_cache",
            "usage_logs",
            "dashboard_sessions",
            "playground_messages",
            "playground_sessions",
        ];
        if !ALLOWED_TABLES.contains(table) {
            tracing::warn!(
                "converge_retired_columns: rejected table '{}' not in allowlist",
                table
            );
            continue;
        }
        let pragma_names: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
            .bind(table)
            .fetch_all(pool)
            .await
            .unwrap_or_default();
        if !pragma_names.iter().any(|r| r.as_str() == *col) {
            continue;
        }
        match sqlx::query(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE {} DROP COLUMN {}",
            table, col
        )))
        .execute(pool)
        .await
        {
            Err(e) => {
                tracing::warn!("could not drop retired column {}.{}: {}", table, col, e);
            }
            _ => {
                tracing::info!("converged schema: dropped retired {}.{}", table, col);
            }
        }
    }
}
/// A column definition lifted from a `CREATE TABLE` body.
pub(super) struct ColumnDef {
    pub(super) name: String,
    pub(super) sql: String,
    /// False when `ALTER TABLE ... ADD COLUMN` cannot apply the definition.
    pub(super) alterable: bool,
}

/// Prefix of a `CREATE TABLE` body segment that declares a table constraint
/// rather than a column.
const TABLE_CONSTRAINT_KEYWORDS: &[&str] = &["PRIMARY", "UNIQUE", "CHECK", "FOREIGN", "CONSTRAINT"];

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &s[prefix.len()..])
}

/// Drops `--` line comments while leaving quoted literals untouched.
fn strip_line_comments(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut closing: Option<char> = None;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(q) = closing {
            out.push(c);
            if c == q {
                if chars.peek() == Some(&q) {
                    out.push(chars.next().unwrap_or(q));
                } else {
                    closing = None;
                }
            }
            continue;
        }
        match c {
            '\'' | '"' | '`' => {
                closing = Some(c);
                out.push(c);
            }
            '[' => {
                closing = Some(']');
                out.push(c);
            }
            '-' if chars.peek() == Some(&'-') => {
                while chars.peek().is_some_and(|n| *n != '\n') {
                    chars.next();
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// Splits `s` on `sep` at nesting depth zero, honoring quote characters and
/// parentheses so separators inside `DECIMAL(10,2)` or `'a,b'` are ignored.
fn split_top_level(s: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut closing: Option<char> = None;
    let mut iter = s.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        if let Some(q) = closing {
            if c == q {
                if iter.peek().map(|(_, n)| *n) == Some(q) {
                    iter.next();
                } else {
                    closing = None;
                }
            }
            continue;
        }
        match c {
            '\'' | '"' | '`' => closing = Some(c),
            '[' => closing = Some(']'),
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if c == sep && depth == 0 => {
                parts.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

/// Returns the byte offset of the parenthesis closing the one at offset 0.
fn matching_paren(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut closing: Option<char> = None;
    for (i, c) in s.char_indices() {
        if let Some(q) = closing {
            if c == q {
                closing = None;
            }
            continue;
        }
        match c {
            '\'' | '"' | '`' => closing = Some(c),
            '[' => closing = Some(']'),
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn is_table_constraint(part: &str) -> bool {
    let first = part.split_whitespace().next().unwrap_or_default();
    let keyword = first.split('(').next().unwrap_or_default();
    TABLE_CONSTRAINT_KEYWORDS
        .iter()
        .any(|kw| keyword.eq_ignore_ascii_case(kw))
}

fn column_name(def: &str) -> &str {
    def.split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_matches(|c| matches!(c, '"' | '`' | '\'' | '[' | ']'))
}

fn is_alterable(def: &str) -> bool {
    let upper = def.to_ascii_uppercase();
    !(upper.contains("PRIMARY KEY")
        || upper.contains("UNIQUE")
        || upper.contains("GENERATED ALWAYS")
        || (upper.contains("NOT NULL") && !upper.contains("DEFAULT")))
}

fn create_table_body(stmt: &str) -> Option<(String, &str)> {
    let rest = strip_prefix_ci(stmt.trim(), "CREATE TABLE")?;
    let rest = rest.trim_start();
    let rest = strip_prefix_ci(rest, "IF NOT EXISTS")
        .unwrap_or(rest)
        .trim_start();
    let name_end = rest.find(|c: char| c.is_whitespace() || c == '(')?;
    let name = rest[..name_end]
        .trim_matches(|c| matches!(c, '"' | '`' | '\'' | '[' | ']'))
        .to_string();
    let open = rest[name_end..].find('(')? + name_end;
    let tail = &rest[open..];
    let close = matching_paren(tail)?;
    Some((name, &tail[1..close]))
}

/// Parses every `CREATE TABLE` statement in `sql` into its table name and
/// column definitions. Table-level constraints are omitted.
pub(super) fn schema_tables(sql: &str) -> Vec<(String, Vec<ColumnDef>)> {
    let stripped = strip_line_comments(sql);
    let mut tables = Vec::new();
    for stmt in split_top_level(&stripped, ';') {
        let Some((name, body)) = create_table_body(stmt) else {
            continue;
        };
        let columns = split_top_level(body, ',')
            .into_iter()
            .map(str::trim)
            .filter(|part| !part.is_empty() && !is_table_constraint(part))
            .map(|part| ColumnDef {
                name: column_name(part).to_string(),
                sql: part.to_string(),
                alterable: is_alterable(part),
            })
            .collect();
        tables.push((name, columns));
    }
    tables
}

/// Adds columns declared in `schema.sql` but absent from tables created by an
/// older release. `CREATE TABLE IF NOT EXISTS` never alters an existing table,
/// so this is the only pass that carries new columns to upgraded installs.
async fn converge_schema_columns(pool: &SqlitePool, schema_sql: &str) {
    let existing: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for (table, columns) in schema_tables(schema_sql) {
        if !existing.contains(&table) {
            continue;
        }
        let present: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
            .bind(&table)
            .fetch_all(pool)
            .await
            .unwrap_or_default();
        for column in columns {
            if present.contains(&column.name) {
                continue;
            }
            if !column.alterable {
                tracing::warn!(
                    "schema converge: cannot add {}.{} to an existing table (constraint in definition)",
                    table,
                    column.name
                );
                continue;
            }
            let stmt = format!(
                "ALTER TABLE \"{}\" ADD COLUMN {}",
                table.replace('"', "\"\""),
                column.sql
            );
            match sqlx::query(sqlx::AssertSqlSafe(stmt)).execute(pool).await {
                Ok(_) => tracing::info!("converged schema: added {}.{}", table, column.name),
                Err(e) => tracing::error!(
                    "schema converge: failed to add {}.{}: {e}",
                    table,
                    column.name
                ),
            }
        }
    }
}

/// Refuses a database file that belongs to another application. Databases
/// created before the id was introduced have 0 and are adopted in place.
async fn ensure_application_id(pool: &SqlitePool, path: &str) -> Result<()> {
    let current: i64 = sqlx::query_scalar("PRAGMA application_id")
        .fetch_one(pool)
        .await?;
    if current != 0 && current != APPLICATION_ID {
        anyhow::bail!(
            "refusing to use {path}: it is not a Rap Router database \
             (application_id 0x{current:08x})"
        );
    }
    if current == 0 {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "PRAGMA application_id = {APPLICATION_ID}"
        )))
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Reads a MiB-sized knob from the environment, clamped into range.
fn env_mb(name: &str, default: u32, min: u32, max: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(default)
        .clamp(min, max)
}
pub async fn init_db(path: &str) -> Result<SqlitePool> {
    // Per-connection SQLite page cache and mmap window. SQLite applies both
    // pragmas to every pooled connection, so the ceiling is mb × pool size.
    let profile = crate::profile::get();
    let cache_mb = env_mb("RAPROUTER_DB_CACHE_MB", profile.db_cache_mb, 1, 1024);
    let mmap_mb = env_mb("RAPROUTER_DB_MMAP_MB", profile.db_mmap_mb, 0, 4096);
    let options = SqliteConnectOptions::from_str(&format!("sqlite://{}?mode=rwc", path))?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(std::time::Duration::from_secs(10))
        .foreign_keys(true)
        .pragma("cache_size", format!("-{}", cache_mb * 1024))
        .pragma("mmap_size", (u64::from(mmap_mb) * 1024 * 1024).to_string())
        .pragma("wal_autocheckpoint", "1000")
        // A checkpoint cannot shrink the WAL while a reader holds a snapshot;
        // without a limit the file can stay at its worst-case size. 64 MiB is
        // several times the 100-page autocheckpoint threshold.
        .pragma("journal_size_limit", (64 * 1024 * 1024).to_string())
        // Fresh databases get incremental auto-vacuum, so pages freed by the
        // usage-retention sweep can be returned to the filesystem by the daily
        // maintenance job. Existing databases keep their current mode; this
        // pragma is a no-op there because auto_vacuum needs a VACUUM to change.
        .pragma("auto_vacuum", "incremental")
        // The schema is entirely owned by this binary; disabling trusted_schema
        // stops a planted view/trigger from invoking extension behaviour.
        .pragma("trusted_schema", "off")
        // Recommended for long-lived databases: retire connections with
        // `PRAGMA optimize` bounded to 400 rows per index instead of a full
        // ANALYZE scan.
        .optimize_on_close(true, Some(400));
    let pool_max = std::env::var("RAPROUTER_DB_POOL_MAX")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(profile.db_pool_max)
        .clamp(1, 64);
    let pool_min = std::env::var("RAPROUTER_DB_POOL_MIN")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(profile.db_pool_min)
        .clamp(1, pool_max);
    let pool = SqlitePoolOptions::new()
        .max_connections(pool_max)
        .min_connections(pool_min)
        .acquire_timeout(std::time::Duration::from_secs(10))
        .idle_timeout(std::time::Duration::from_secs(600))
        .max_lifetime(std::time::Duration::from_secs(3600))
        .connect_with(options)
        .await?;
    tracing::info!(
        "Connection pool initialized: max={pool_max}, min={pool_min}, page_cache={cache_mb}MiB, mmap={mmap_mb}MiB, acquire_timeout=10s, idle_timeout=10m, max_lifetime=1h"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                tracing::warn!(
                    "{} is group/world-accessible (mode {:o}); restrict it with e.g. chmod 640",
                    path,
                    mode
                );
            }
        }
    }
    ensure_application_id(&pool, path).await?;
    converge_columns(&pool, LATE_COLUMNS).await?;
    let schema_sql = include_str!("../../migrations/schema.sql");
    sqlx::raw_sql(schema_sql).execute(&pool).await?;
    converge_schema_columns(&pool, schema_sql).await;
    let daily_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_daily")
        .fetch_one(&pool)
        .await
        .unwrap_or(0);
    if daily_rows == 0 {
        sqlx::query(
            "INSERT INTO usage_daily \
             (day, key_id, provider_name, model, requests, prompt_tokens, completion_tokens, cached_tokens) \
             SELECT substr(timestamp, 1, 10), COALESCE(key_id, ''), provider_name, model_actual, \
                    COUNT(*), COALESCE(SUM(prompt_tokens), 0), \
                    COALESCE(SUM(completion_tokens), 0), COALESCE(SUM(cached_tokens), 0) \
             FROM usage_logs GROUP BY 1, 2, 3, 4",
        )
        .execute(&pool)
        .await
        .map(|_| ())
        .unwrap_or_else(|e| {
            tracing::warn!("usage_daily backfill failed: {e}");
        });
    }
    seed_prompt_library(&pool).await;
    for table in RETIRED_TABLES {
        let _ = sqlx::query(sqlx::AssertSqlSafe(format!("DROP TABLE IF EXISTS {table}")))
            .execute(&pool)
            .await;
    }
    converge_retired_columns(&pool, RETIRED_COLUMNS).await;
    purge_orphan_response_cache(&pool).await;
    evict_response_cache_over_cap(&pool).await;
    let _ = sqlx::query(
        "UPDATE usage_logs SET key_id = (SELECT id FROM api_keys WHERE name = usage_logs.client_name) \
         WHERE key_id IS NULL AND client_name IS NOT NULL",
    )
    .execute(&pool)
    .await;
    // Backfill the last-use stamp once, so `delete_unused` means "never used"
    // rather than "usage fell out of retention".
    let _ = sqlx::query(
        "UPDATE api_keys SET last_used_at = \
         (SELECT MAX(u.timestamp) FROM usage_logs u WHERE u.key_id = api_keys.id) \
         WHERE last_used_at IS NULL",
    )
    .execute(&pool)
    .await;
    tracing::info!("Database initialized at {}", path);
    Ok(pool)
}
async fn seed_prompt_library(pool: &SqlitePool) {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM prompt_library")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    if count > 0 {
        return;
    }
    let legacy: Option<String> =
        sqlx::query_scalar("SELECT value FROM gateway_settings WHERE key = 'global_system_prompt'")
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .filter(|v: &String| !v.trim().is_empty());
    let Some(text) = legacy else {
        return;
    };
    let id = engine::domain::ids::new_id();
    let _ =
        sqlx::query("INSERT INTO prompt_library (id, name, content, enabled) VALUES (?, ?, ?, 1)")
            .bind(&id)
            .bind("Global System Prompt")
            .bind(text.trim())
            .execute(pool)
            .await;
    let _ = sqlx::query("DELETE FROM gateway_settings WHERE key = 'global_system_prompt'")
        .execute(pool)
        .await;
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn init_db_drops_retired_tables() {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-retired-{}-{}",
            std::process::id(),
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        let pool = init_db(path.to_str().unwrap()).await.unwrap();
        for table in RETIRED_TABLES {
            let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='{table}'"
            )))
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(n, 0, "{table} must not survive init_db");
        }
        drop(pool);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
