use std::sync::LazyLock;

#[derive(Debug, Clone, serde::Serialize)]
pub struct EffectiveLimit {
    pub key: &'static str,
    pub env_var: &'static str,
    pub value: i64,
    /// Where the effective value came from: `env`, `setting`, or `default`.
    pub source: &'static str,
    pub default: i64,
    pub min: i64,
    pub max: i64,
}
pub struct Limit {
    pub key: &'static str,
    pub env: &'static str,
    pub default: i64,
    pub min: i64,
    pub max: i64,
}
pub const LIMITS: &[Limit] = &[
    Limit {
        key: "request_timeout_secs",
        env: "RAPROUTER_REQUEST_TIMEOUT_SECS",
        default: 300,
        min: 10,
        max: 3600,
    },
    Limit {
        key: "stream_timeout_secs",
        env: "RAPROUTER_STREAM_TIMEOUT_SECS",
        default: 900,
        min: 0,
        max: 86400,
    },
    Limit {
        key: "breaker_threshold",
        env: "RAPROUTER_BREAKER_THRESHOLD",
        default: 3,
        min: 1,
        max: 10,
    },
    Limit {
        key: "breaker_cooldown_secs",
        env: "RAPROUTER_BREAKER_COOLDOWN_SECS",
        default: 30,
        min: 5,
        max: 600,
    },
    Limit {
        key: "cache_max_mb",
        env: "RAPROUTER_CACHE_MAX_MB",
        default: 1024,
        min: 1,
        max: 102400,
    },
    Limit {
        key: "cache_key_max_mb",
        env: "RAPROUTER_CACHE_KEY_MAX_MB",
        default: 64,
        min: 1,
        max: 102400,
    },
    Limit {
        key: "cache_ttl_secs",
        env: "RAPROUTER_CACHE_TTL_SECS",
        default: 86400,
        min: 0,
        max: 2592000,
    },
    Limit {
        key: "backup_interval_hours",
        env: "RAPROUTER_BACKUP_INTERVAL_HOURS",
        default: 6,
        min: 0,
        max: 168,
    },
    Limit {
        key: "backup_keep",
        env: "RAPROUTER_BACKUP_KEEP",
        default: 6,
        min: 1,
        max: 50,
    },
    Limit {
        key: "usage_retention_days",
        env: "RAPROUTER_USAGE_RETENTION_DAYS",
        default: 90,
        min: 0,
        max: 3650,
    },
];

static SETTINGS_CHANGED: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

/// Resolves when a runtime limit is written. The backup scheduler uses this
/// to recompute its next due time without waiting for the old interval.
pub(crate) async fn settings_changed() {
    SETTINGS_CHANGED.notified().await;
}

fn notify_settings_changed() {
    SETTINGS_CHANGED.notify_one();
}

fn limit(key: &str) -> Option<&'static Limit> {
    LIMITS.iter().find(|l| l.key == key)
}
/// Defaults that follow the detected server envelope. Keys not listed here
/// keep their fixed table default.
fn profile_default(key: &str) -> Option<i64> {
    let profile = crate::profile::get();
    Some(match key {
        "cache_max_mb" => profile.cache_max_mb,
        "cache_key_max_mb" => profile.cache_key_max_mb,
        "backup_keep" => profile.backup_keep,
        "backup_interval_hours" => profile.backup_interval_hours,
        "usage_retention_days" => profile.usage_retention_days,
        _ => return None,
    })
}
pub fn effective_default(l: &Limit) -> i64 {
    profile_default(l.key)
        .unwrap_or(l.default)
        .clamp(l.min, l.max)
}
fn env_value(l: &Limit) -> Option<i64> {
    std::env::var(l.env)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|v| *v >= l.min && *v <= l.max)
}
fn resolve(l: &Limit, stored: Option<i64>) -> (i64, &'static str) {
    if let Some(v) = env_value(l) {
        return (v, "env");
    }
    match stored {
        Some(v) if v >= l.min && v <= l.max => (v, "setting"),
        _ => (effective_default(l), "default"),
    }
}
async fn stored_one(pool: &engine::SharedState, key: &str) -> Option<i64> {
    sqlx::query_scalar::<_, String>("SELECT value FROM gateway_settings WHERE key = ?")
        .bind(key)
        .fetch_optional(&**pool)
        .await
        .ok()
        .flatten()
        .and_then(|v| v.trim().parse::<i64>().ok())
}
pub async fn resolve_i64(pool: &engine::SharedState, key: &str) -> i64 {
    let Some(l) = limit(key) else { return 0 };
    let stored =
        sqlx::query_scalar::<_, String>("SELECT value FROM gateway_settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&**pool)
            .await
            .ok()
            .flatten()
            .and_then(|v| v.trim().parse::<i64>().ok());
    resolve(l, stored).0
}
fn effective_from(l: &'static Limit, stored: Option<i64>) -> EffectiveLimit {
    let (value, source) = resolve(l, stored);
    EffectiveLimit {
        key: l.key,
        env_var: l.env,
        value,
        source,
        default: effective_default(l),
        min: l.min,
        max: l.max,
    }
}
async fn stored_map(pool: &engine::SharedState) -> std::collections::HashMap<String, String> {
    sqlx::query_as::<_, (String, String)>("SELECT key, value FROM gateway_settings")
        .fetch_all(&**pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect()
}
fn parsed_stored(map: &std::collections::HashMap<String, String>, key: &str) -> Option<i64> {
    map.get(key).and_then(|v| v.trim().parse::<i64>().ok())
}
/// Every runtime-tunable limit with its effective value and where that value
/// came from. This is the operator-facing answer to "why is it ignoring my
/// setting": env beats the stored setting, which beats the profile default.
pub async fn effective_all(pool: &engine::SharedState) -> Vec<EffectiveLimit> {
    let stored = stored_map(pool).await;
    LIMITS
        .iter()
        .map(|l| effective_from(l, parsed_stored(&stored, l.key)))
        .collect()
}
pub async fn effective_one(pool: &engine::SharedState, key: &str) -> Option<EffectiveLimit> {
    let l = limit(key)?;
    let stored = stored_one(pool, key).await;
    Some(effective_from(l, stored))
}
/// Writes a runtime setting. Rejects unknown keys and out-of-range values
/// instead of silently falling back to the default at read time.
pub async fn set(
    pool: &engine::SharedState,
    key: &str,
    value: i64,
) -> Result<EffectiveLimit, String> {
    let l = limit(key).ok_or_else(|| format!("unknown setting '{key}'"))?;
    if value < l.min || value > l.max {
        return Err(format!(
            "{key} must be between {} and {}, got {value}",
            l.min, l.max
        ));
    }
    sqlx::query(
        "INSERT INTO gateway_settings (key, value) VALUES (?, ?)             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value.to_string())
    .execute(&**pool)
    .await
    .map_err(|e| format!("cannot store {key}: {e}"))?;
    notify_settings_changed();
    Ok(effective_from(l, Some(value)))
}
/// Removes the stored override; the effective value falls back to env/default.
pub async fn clear(pool: &engine::SharedState, key: &str) -> Result<EffectiveLimit, String> {
    let l = limit(key).ok_or_else(|| format!("unknown setting '{key}'"))?;
    sqlx::query("DELETE FROM gateway_settings WHERE key = ?")
        .bind(key)
        .execute(&**pool)
        .await
        .map_err(|e| format!("cannot clear {key}: {e}"))?;
    notify_settings_changed();
    Ok(effective_from(l, None))
}
/// The two timeouts the request path needs, in one round trip.
pub async fn timeouts(pool: &engine::SharedState) -> (u64, Option<u64>) {
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT key, value FROM gateway_settings          WHERE key IN ('request_timeout_secs', 'stream_timeout_secs')",
    )
    .fetch_all(&**pool)
    .await
    .unwrap_or_default();
    let mut stored = std::collections::HashMap::new();
    for (key, value) in rows {
        if let Ok(parsed) = value.trim().parse::<i64>() {
            stored.insert(key, parsed);
        }
    }
    let request = limit("request_timeout_secs").expect("timeout is a defined limit");
    let stream = limit("stream_timeout_secs").expect("stream timeout is a defined limit");
    let request_secs = resolve(request, stored.get("request_timeout_secs").copied())
        .0
        .max(1) as u64;
    let stream_secs = resolve(stream, stored.get("stream_timeout_secs").copied()).0;
    (
        request_secs,
        (stream_secs > 0).then_some(stream_secs as u64),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn resolve_falls_back_to_effective_default() {
        let _guard = crate::ENV_LOCK.lock().await;
        for l in LIMITS {
            unsafe { std::env::remove_var(l.env) };
            assert_eq!(
                resolve(l, None),
                (effective_default(l), "default"),
                "{}",
                l.key
            );
        }
    }
    #[tokio::test]
    async fn profile_drives_cache_and_backup_defaults() {
        let _guard = crate::ENV_LOCK.lock().await;
        let profile = crate::profile::get();
        let cache = limit("cache_max_mb").unwrap();
        unsafe { std::env::remove_var(cache.env) };
        assert_eq!(resolve(cache, None).0, profile.cache_max_mb);
        let keep = limit("backup_keep").unwrap();
        unsafe { std::env::remove_var(keep.env) };
        assert_eq!(resolve(keep, None).0, profile.backup_keep);
        let retention = limit("usage_retention_days").unwrap();
        unsafe { std::env::remove_var(retention.env) };
        assert_eq!(resolve(retention, None).0, profile.usage_retention_days);
    }
    #[tokio::test]
    async fn resolve_prefers_stored_value() {
        let _guard = crate::ENV_LOCK.lock().await;
        let l = limit("breaker_threshold").unwrap();
        unsafe { std::env::remove_var(l.env) };
        assert_eq!(resolve(l, Some(7)), (7, "setting"));
    }
    #[tokio::test]
    async fn resolve_ignores_out_of_range_stored_value() {
        let _guard = crate::ENV_LOCK.lock().await;
        let l = limit("breaker_threshold").unwrap();
        unsafe { std::env::remove_var(l.env) };
        assert_eq!(resolve(l, Some(999)), (3, "default"));
    }
    #[tokio::test]
    async fn resolve_prefers_environment() {
        let _guard = crate::ENV_LOCK.lock().await;
        let l = limit("cache_max_mb").unwrap();
        unsafe { std::env::set_var(l.env, "64") };
        assert_eq!(resolve(l, Some(2048)), (64, "env"));
        unsafe { std::env::remove_var(l.env) };
    }
    async fn temp_state(tag: &str) -> (std::path::PathBuf, engine::SharedState) {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-settings-{}-{}-{}",
            tag,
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
        (dir, std::sync::Arc::new(pool))
    }

    #[tokio::test]
    async fn set_is_validated_and_applies_to_the_next_read() {
        let (dir, pool) = temp_state("apply").await;
        let rejected = set(&pool, "request_timeout_secs", 1).await.unwrap_err();
        assert!(rejected.contains("between 10 and 3600"), "{rejected}");
        let rejected = set(&pool, "not_a_setting", 5).await.unwrap_err();
        assert!(rejected.contains("unknown setting"), "{rejected}");

        let effective = set(&pool, "request_timeout_secs", 42).await.unwrap();
        assert_eq!(effective.value, 42);
        assert_eq!(effective.source, "setting");
        let (request, _) = timeouts(&pool).await;
        assert_eq!(request, 42, "the next request sees the new value");

        let cleared = clear(&pool, "request_timeout_secs").await.unwrap();
        assert_eq!(cleared.source, "default");
        assert_eq!(cleared.value, effective.default);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn writing_a_limit_wakes_a_waiter() {
        let (dir, pool) = temp_state("wake").await;
        let waiter = tokio::spawn(settings_changed());
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        set(&pool, "backup_interval_hours", 2).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(1), waiter)
            .await
            .expect("writing a limit must wake the backup scheduler")
            .expect("settings waiter must not panic");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn env_overrides_the_stored_setting() {
        let _guard = crate::ENV_LOCK.lock().await;
        let (dir, pool) = temp_state("envwins").await;
        let previous = std::env::var_os("RAPROUTER_CACHE_TTL_SECS");
        unsafe { std::env::set_var("RAPROUTER_CACHE_TTL_SECS", "120") };
        set(&pool, "cache_ttl_secs", 300).await.unwrap();
        let effective = effective_one(&pool, "cache_ttl_secs").await.unwrap();
        assert_eq!(effective.value, 120);
        assert_eq!(effective.source, "env");
        unsafe {
            match previous {
                Some(v) => std::env::set_var("RAPROUTER_CACHE_TTL_SECS", v),
                None => std::env::remove_var("RAPROUTER_CACHE_TTL_SECS"),
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn effective_all_reports_a_source_for_every_limit() {
        let (dir, pool) = temp_state("sources").await;
        set(&pool, "breaker_threshold", 5).await.unwrap();
        let all = effective_all(&pool).await;
        assert_eq!(all.len(), LIMITS.len());
        let threshold = all.iter().find(|l| l.key == "breaker_threshold").unwrap();
        assert_eq!((threshold.value, threshold.source), (5, "setting"));
        let untouched = all.iter().find(|l| l.key == "cache_max_mb").unwrap();
        assert_eq!(untouched.source, "default");
        assert_eq!(untouched.value, untouched.default);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn limit_table_is_consistent() {
        let mut keys = std::collections::HashSet::new();
        let mut envs = std::collections::HashSet::new();
        for l in LIMITS {
            assert!(keys.insert(l.key), "duplicate key {}", l.key);
            assert!(envs.insert(l.env), "duplicate env {}", l.env);
            assert!(
                l.min <= effective_default(l) && effective_default(l) <= l.max,
                "{}",
                l.key
            );
        }
    }
}
