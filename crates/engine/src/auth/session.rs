use super::keys::hash_key;
use base64::Engine;
use sha2::Sha256;
use sqlx::SqlitePool;
pub const DASHBOARD_COOKIE: &str = "rap_dash";
pub const SESSION_COOKIE_MAX_AGE_SECS: i64 = 7 * 24 * 3600;
pub const SESSION_IDLE_MAX_AGE_SECS: i64 = 12 * 3600;
pub const SESSION_ABSOLUTE_MAX_AGE_SECS: i64 = 7 * 24 * 3600;
pub const SESSION_LAST_SEEN_THROTTLE_SECS: i64 = 60;
pub fn now_utc_text() -> String {
    chrono::Utc::now()
        .naive_utc()
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}
fn seconds_from_now(secs: i64) -> String {
    (chrono::Utc::now().naive_utc() + chrono::Duration::seconds(secs))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}
pub async fn create_session_token(
    pool: &SqlitePool,
    ip: Option<String>,
    user_agent: Option<String>,
    role: &str,
    key_id: Option<String>,
) -> Result<String, sqlx::Error> {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let token = hex::encode(bytes);
    let hash = hash_key(&token);
    let created = now_utc_text();
    let expires = seconds_from_now(SESSION_ABSOLUTE_MAX_AGE_SECS);
    let id = crate::domain::ids::new_id();
    sqlx::query(
        "INSERT INTO dashboard_sessions \
         (id, token_hash, created_at, last_seen_at, expires_at, ip, user_agent, role, key_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&hash)
    .bind(&created)
    .bind(&created)
    .bind(&expires)
    .bind(ip)
    .bind(user_agent)
    .bind(role)
    .bind(key_id)
    .execute(pool)
    .await?;
    Ok(token)
}
pub async fn session_identity(
    pool: &SqlitePool,
    token: &str,
) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
    let hash = hash_key(token);
    let row = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT role, key_id FROM dashboard_sessions WHERE token_hash = ?",
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?;
    let Some(_) = row else {
        return Ok(None);
    };
    if !session_token_is_valid(pool, token).await? {
        return Ok(None);
    }
    Ok(row)
}
/// Role/key scope of a live dashboard session. Validity is enforced here
/// (revocation, absolute expiry, idle timeout); key liveness is enforced by
/// the callers that spend the key's policy, so a session whose key was
/// disabled stays restricted to the `user` role instead of inheriting admin.
pub async fn session_scope(
    pool: &SqlitePool,
    token: &str,
) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
    let hash = hash_key(token);
    sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT s.role, s.key_id FROM dashboard_sessions s \
         WHERE s.token_hash = ? \
           AND s.revoked_at IS NULL \
           AND s.expires_at > ? \
           AND s.last_seen_at > ?",
    )
    .bind(&hash)
    .bind(now_utc_text())
    .bind(seconds_from_now(-SESSION_IDLE_MAX_AGE_SECS))
    .fetch_optional(pool)
    .await
}
pub fn user_path_allowed(path: &str) -> bool {
    path == "/session/me"
        || path == "/keycheck"
        || path.starts_with("/user/")
        || path.starts_with("/playground/")
}
pub async fn session_token_is_valid(pool: &SqlitePool, token: &str) -> Result<bool, sqlx::Error> {
    let hash = hash_key(token);
    let row = sqlx::query_as::<_, (Option<String>, Option<String>, Option<String>)>(
        "SELECT expires_at, revoked_at, last_seen_at FROM dashboard_sessions WHERE token_hash = ?",
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?;
    let Some((expires, revoked, last_seen)) = row else {
        return Ok(false);
    };
    if revoked.is_some() {
        return Ok(false);
    }
    let now = now_utc_text();
    if let Some(exp) = expires
        && exp.as_str() <= now.as_str()
    {
        return Ok(false);
    }
    if let Some(ls) = last_seen
        && ls.as_str() <= seconds_from_now(-SESSION_IDLE_MAX_AGE_SECS).as_str()
    {
        return Ok(false);
    }
    let cutoff = seconds_from_now(-SESSION_LAST_SEEN_THROTTLE_SECS);
    let _ = sqlx::query(
        "UPDATE dashboard_sessions SET last_seen_at = ? WHERE token_hash = ? AND last_seen_at < ?",
    )
    .bind(now)
    .bind(&hash)
    .bind(cutoff)
    .execute(pool)
    .await?;
    Ok(true)
}
pub async fn revoke_session_token(pool: &SqlitePool, token: &str) -> Result<bool, sqlx::Error> {
    let hash = hash_key(token);
    let res = sqlx::query("UPDATE dashboard_sessions SET revoked_at = ? WHERE token_hash = ?")
        .bind(now_utc_text())
        .bind(&hash)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}
pub fn spawn_session_sweep(pool: SqlitePool) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            tick.tick().await;
            let _ = sqlx::query(
                "DELETE FROM dashboard_sessions \
                 WHERE expires_at < datetime('now') \
                    OR (revoked_at IS NOT NULL AND revoked_at < datetime('now', '-7 days'))",
            )
            .execute(&pool)
            .await;
        }
    });
}
pub fn remote_dashboard_allowed() -> bool {
    std::env::var("RAPROUTER_DASHBOARD_ALLOW_REMOTE")
        .map(|v| v == "1")
        .unwrap_or(false)
}
pub fn allow_loopback_no_auth() -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if TEST_LOOPBACK_NO_AUTH.load(std::sync::atomic::Ordering::SeqCst) {
        return true;
    }
    std::env::var("RAPROUTER_ALLOW_LOOPBACK_NO_AUTH")
        .map(|v| v == "1")
        .unwrap_or(false)
}
/// Test builds read the loopback opt-in from a shared atomic: tests run under
/// ENV_LOCK, so a shared flag cannot leak between parallel tests. It defaults to
/// open because most integration tests call the dashboard without a session.
#[cfg(any(test, feature = "test-support"))]
static TEST_LOOPBACK_NO_AUTH: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);
#[cfg(any(test, feature = "test-support"))]
pub fn set_test_loopback_no_auth(value: bool) {
    TEST_LOOPBACK_NO_AUTH.store(value, std::sync::atomic::Ordering::SeqCst);
}
/// Test-only credential overrides. Integration tests run in parallel threads, so
/// a process-wide `set_var` would leak into unrelated tests; these cells are
/// scoped by the test's ENV_LOCK instead.
#[cfg(any(test, feature = "test-support"))]
static TEST_DASHBOARD_PASSWORD: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);
#[cfg(any(test, feature = "test-support"))]
static TEST_DASHBOARD_TOKEN: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);
#[cfg(any(test, feature = "test-support"))]
pub fn set_test_dashboard_password(value: Option<String>) {
    // Store it the way production does, as a verifier; the minimum iteration
    // count keeps a debug test run from paying for 600k rounds per sign-in.
    *TEST_DASHBOARD_PASSWORD.write().unwrap() =
        value.map(|p| hash_password_with(&p, MIN_PASSWORD_ITERATIONS));
}
#[cfg(any(test, feature = "test-support"))]
pub fn set_test_dashboard_token(value: Option<String>) {
    *TEST_DASHBOARD_TOKEN.write().unwrap() = value;
}
#[cfg(any(test, feature = "test-support"))]
fn test_dashboard_password() -> Option<String> {
    TEST_DASHBOARD_PASSWORD.read().ok().and_then(|c| c.clone())
}
#[cfg(any(test, feature = "test-support"))]
fn test_dashboard_token() -> Option<String> {
    TEST_DASHBOARD_TOKEN.read().ok().and_then(|c| c.clone())
}
/// The stored dashboard password from `RR_DASHBOARD_PASSWORD`: either the
/// password itself (compared with `ct_eq`) or a `pbkdf2-sha256:` envelope from
/// `hash_password`.
pub fn dashboard_password() -> Option<String> {
    #[cfg(any(test, feature = "test-support"))]
    {
        // Test builds read only the scoped cell: an ambient RR_DASHBOARD_PASSWORD
        // in the developer's shell must not gate every integration test.
        test_dashboard_password()
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        let password = std::env::var("RR_DASHBOARD_PASSWORD").ok()?;
        (!password.is_empty()).then_some(password)
    }
}
pub fn dashboard_login_enabled() -> bool {
    dashboard_password().is_some()
}
#[cfg(any(test, feature = "test-support"))]
pub fn dashboard_token_override() -> Option<String> {
    test_dashboard_token()
}
pub fn ct_eq(actual: &str, given: &str) -> bool {
    let a = actual.as_bytes();
    let b = given.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
/// PBKDF2 verifier for a dashboard password: the form `RR_DASHBOARD_PASSWORD`
/// should hold (see `password_matches`).
pub fn hash_password(password: &str) -> String {
    hash_password_with(password, PASSWORD_ITERATIONS)
}

const PASSWORD_ITERATIONS: u32 = 600_000;
const MIN_PASSWORD_ITERATIONS: u32 = 10_000;
const MAX_PASSWORD_ITERATIONS: u32 = 10_000_000;

fn hash_password_with(password: &str, iterations: u32) -> String {
    use rand::RngCore;
    let mut salt = [0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    let mut dk = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, iterations, &mut dk);
    let eng = base64::engine::general_purpose::STANDARD;
    format!(
        "pbkdf2-sha256:{iterations}:{}:{}",
        eng.encode(salt),
        eng.encode(dk)
    )
}

/// `password_matches` on a blocking thread: PBKDF2 burns a full core for a few
/// hundred milliseconds, and the same runtime serves gateway traffic. The
/// semaphore keeps a burst of guesses from stacking up CPU-bound threads.
pub async fn password_matches_blocking(provided: &str, stored: &str) -> bool {
    static HASH_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    // The permit must outlive the blocking task, so hold it in this scope.
    let _slot = HASH_SLOTS.acquire().await;
    let provided = provided.to_owned();
    let stored = stored.to_owned();
    tokio::task::spawn_blocking(move || password_matches(&provided, &stored))
        .await
        .unwrap_or(false)
}

pub fn password_matches(provided: &str, stored: &str) -> bool {
    let mut parts = stored.splitn(4, ':');
    if parts.next() != Some("pbkdf2-sha256") {
        return ct_eq(stored, provided);
    }
    let Some(iters) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
        return false;
    };
    if !(MIN_PASSWORD_ITERATIONS..=MAX_PASSWORD_ITERATIONS).contains(&iters) {
        return false;
    }
    let (Some(salt_b64), Some(dk_b64)) = (parts.next(), parts.next()) else {
        return false;
    };
    let eng = base64::engine::general_purpose::STANDARD;
    let (Ok(salt), Ok(dk)) = (eng.decode(salt_b64), eng.decode(dk_b64)) else {
        return false;
    };
    if salt.len() != 16 || dk.len() != 32 {
        return false;
    }
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(provided.as_bytes(), &salt, iters, &mut out);
    let mut diff = 0u8;
    for (a, b) in out.iter().zip(dk.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}
pub fn expiry_passed(exp: &str) -> bool {
    let now = crate::domain::time::now_wib();
    if exp.len() > 10 {
        now.as_str() >= exp
    } else {
        crate::domain::time::wib_today().as_str() >= exp
    }
}
