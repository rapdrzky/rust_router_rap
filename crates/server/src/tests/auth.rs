use engine::SharedState;
use engine::auth::{
    KeyInfo, add_token_usage, admit_request, hash_key, invalidate, key_creation_allowed,
    lookup_key, release_request, token_total_used,
};
use sqlx::SqlitePool;
use std::sync::Arc;
async fn test_db(tag: &str) -> SqlitePool {
    let dir = std::env::temp_dir().join(format!(
        "raprouter-auth-it-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let _ = crypto::secrets::init_master_key(&dir);
    let path = dir.join("test.db");
    store::db::init_db(path.to_str().unwrap()).await.unwrap()
}
async fn seed_key_row(
    pool: &SqlitePool,
    id: i64,
    name: &str,
    key_hash: &str,
    rpm: Option<i64>,
    concurrency: Option<i64>,
) {
    sqlx::query(
        "INSERT INTO api_keys (id, name, key_hash, is_active, rpm, concurrency) \
         VALUES (?, ?, ?, 1, ?, ?)",
    )
    .bind(id)
    .bind(name)
    .bind(key_hash)
    .bind(rpm)
    .bind(concurrency)
    .execute(pool)
    .await
    .unwrap();
}
#[tokio::test]
async fn test_hash_key_consistent() {
    let h1 = hash_key("sk-test-12345");
    let h2 = hash_key("sk-test-12345");
    assert_eq!(h1, h2, "same input must produce the same SHA256 hash");
}
#[tokio::test]
async fn test_hash_key_different() {
    let h1 = hash_key("key-alpha");
    let h2 = hash_key("key-beta");
    assert_ne!(h1, h2, "different inputs must produce different hashes");
}
#[tokio::test]
async fn test_lookup_key_unknown() {
    let pool = test_db("lookup-unknown").await;
    let shared: SharedState = Arc::new(pool);
    let result = lookup_key(&shared, "nonexistent-hash").await.unwrap();
    assert!(result.is_none(), "unknown hash must return Ok(None)");
}
#[tokio::test]
async fn test_lookup_key_after_insert() {
    let pool = test_db("lookup-after-insert").await;
    let shared: SharedState = Arc::new(pool.clone());
    let raw_key = "sk-test-abc123";
    let hash = hash_key(raw_key);
    seed_key_row(&pool, 1, "test-key", &hash, None, None).await;
    invalidate().await;
    let result = lookup_key(&shared, &hash).await.unwrap();
    assert!(result.is_some(), "inserted key must be found by its hash");
    let info = result.unwrap();
    assert_eq!(info.name, "test-key");
    assert_eq!(info.id, "1");
}
#[tokio::test]
async fn test_admit_request_unlimited() {
    let key = KeyInfo {
        id: "99".into(),
        name: "unlimited".into(),
        daily_quota: None,
        expires_at: None,
        token_limit: None,
        rpm: None,
        concurrency: None,
        providers: vec![],
        models: vec![],
        key_prefix: None,
        sealed: true,
    };
    for _ in 0..10 {
        admit_request(&key, 0, 0).await.unwrap();
    }
    release_request("99".into()).await;
}
#[tokio::test]
async fn test_rate_limit_exceeded() {
    let key = KeyInfo {
        id: "98".into(),
        name: "limited".into(),
        daily_quota: None,
        expires_at: None,
        token_limit: None,
        rpm: Some(2),
        concurrency: None,
        providers: vec![],
        models: vec![],
        key_prefix: None,
        sealed: true,
    };
    admit_request(&key, 0, 0).await.unwrap();
    admit_request(&key, 0, 0).await.unwrap();
    let result = admit_request(&key, 0, 0).await;
    assert!(
        result.is_err(),
        "third request must be rejected when RPM limit is hit"
    );
    assert!(
        result.unwrap_err().contains("RPM limit exceeded"),
        "error message should mention RPM limit"
    );
    release_request("98".into()).await;
}
#[tokio::test]
async fn rejected_requests_do_not_leak_concurrency_slots() {
    let key = KeyInfo {
        id: "97".into(),
        name: "quota-limited".into(),
        daily_quota: Some(1),
        expires_at: None,
        token_limit: None,
        rpm: None,
        concurrency: Some(2),
        providers: vec![],
        models: vec![],
        key_prefix: None,
        sealed: true,
    };
    const DB_USED: i64 = 1;
    for _ in 0..10 {
        let err = admit_request(&key, DB_USED, 0).await.unwrap_err();
        assert!(err.contains("Daily quota exhausted"), "{err}");
    }
    admit_request(&key, 0, 0)
        .await
        .expect("key must still be admissible");
    release_request("97".into()).await;
}
#[tokio::test]
async fn daily_quota_slot_waits_for_usage_commit() {
    let key = KeyInfo {
        id: "quota-lease-test".into(),
        name: "quota-lease".into(),
        daily_quota: Some(1),
        expires_at: None,
        token_limit: None,
        rpm: None,
        concurrency: None,
        providers: vec![],
        models: vec![],
        key_prefix: None,
        sealed: true,
    };
    let lease = admit_request(&key, 0, 0)
        .await
        .expect("first request must be admitted")
        .expect("daily quota must return a lease");
    let blocked = admit_request(&key, 0, 0).await;
    assert!(
        blocked.is_err(),
        "the slot must stay reserved while its usage row is uncommitted"
    );
    assert!(
        blocked.unwrap_err().contains("Daily quota exhausted"),
        "the second request must be rejected by the daily quota"
    );
    lease.release().await;
    let committed = admit_request(&key, 1, 0).await;
    assert!(
        committed.is_err(),
        "a committed row must continue to count after the lease is released"
    );
    let next = admit_request(&key, 0, 0)
        .await
        .expect("the slot is free once its usage row is committed");
    if let Some(next) = next {
        next.release().await;
    }
}

#[tokio::test]
async fn token_usage_delta_requires_a_loaded_total() {
    let pool = test_db("token-delta").await;
    let key = format!("token-delta-{}", std::process::id());
    // A delta must not reload from usage_logs: before the total is loaded that
    // would read zero and then persist the delta as if it were usage history.
    add_token_usage(&pool, key.clone(), 42).await;
    assert_eq!(
        token_total_used(&pool, key.clone()).await,
        0,
        "an un-loaded total must stay anchored to committed usage"
    );
    assert_eq!(token_total_used(&pool, key.clone()).await, 0);
    add_token_usage(&pool, key.clone(), 7).await;
    assert_eq!(token_total_used(&pool, key.clone()).await, 7);
    engine::auth::invalidate_token_total(&key).await;
    assert_eq!(
        token_total_used(&pool, key).await,
        0,
        "dropping the cache must fall back to committed rows, not stale deltas"
    );
}

#[tokio::test]
async fn token_total_survives_usage_retention() {
    let pool = test_db("token-retention").await;
    let key = format!("token-retention-{}", std::process::id());
    sqlx::query(
        "INSERT INTO usage_logs (id, timestamp, model_actual, provider_name, prompt_tokens, completion_tokens, key_id) \
         VALUES ('old', datetime('now', '+7 hours', '-100 days'), 'm', 'prov', 1000, 500, ?), \
                ('old-cache', datetime('now', '+7 hours', '-100 days'), 'm', 'cache', 9000, 9000, ?), \
                ('yesterday', datetime('now', '+7 hours', '-1 day'), 'm', 'prov', 2, 1, ?), \
                ('loose', datetime('now', '+7 hours'), 'm', 'prov', 7, 3, ?)",
    )
    .bind(&key)
    .bind(&key)
    .bind(&key)
    .bind(&key)
    .execute(&pool)
    .await
    .unwrap();
    // The usage writer commits a raw row together with its usage_daily rollup,
    // so `yesterday` lives in both tables and `loose` has no rollup for its day.
    sqlx::query(
        "INSERT INTO usage_daily (day, key_id, provider_name, model, requests, prompt_tokens, completion_tokens) \
         SELECT substr(timestamp, 1, 10), key_id, provider_name, model_actual, 1, prompt_tokens, completion_tokens \
         FROM usage_logs WHERE id != 'loose'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(token_total_used(&pool, key.clone()).await, 1513);
    engine::auth::invalidate_token_total(&key).await;
    let deleted = store::db::prune_usage_logs(&pool, 30).await.unwrap();
    assert_eq!(
        deleted, 2,
        "retention must remove only the expired raw rows"
    );
    assert_eq!(
        token_total_used(&pool, key).await,
        1513,
        "pruning raw rows must not lower the lifetime token total"
    );
}

#[test]
fn loopback_key_creation_is_never_throttled() {
    use std::net::IpAddr;
    assert!(key_creation_allowed(IpAddr::from([127, 0, 0, 1])));
    assert!(key_creation_allowed("::1".parse().unwrap()));
}
#[test]
fn remote_key_creation_is_throttled_after_five() {
    use std::net::IpAddr;
    let ip: IpAddr = "203.0.113.7".parse().unwrap();
    for _ in 0..5 {
        assert!(
            key_creation_allowed(ip),
            "first five creations must be allowed"
        );
    }
    assert!(
        !key_creation_allowed(ip),
        "the sixth creation from the same remote address must be refused"
    );
}
#[test]
fn forwarded_client_ip_ignores_forged_headers_on_public_peer() {
    use axum::http::HeaderMap;
    use std::net::SocketAddr;
    let public: SocketAddr = "203.0.113.9:5000".parse().unwrap();
    let mut h = HeaderMap::new();
    h.insert("cf-connecting-ip", "9.9.9.9".parse().unwrap());
    h.insert("x-forwarded-for", "8.8.8.8".parse().unwrap());
    assert_eq!(engine::forwarded_client_ip(&h, &public), None);
    assert_eq!(engine::resolve_client_ip(&h, &public), "203.0.113.9");
    let loopback: SocketAddr = "127.0.0.1:5000".parse().unwrap();
    h.remove("cf-connecting-ip");
    h.insert("x-forwarded-for", "10.0.0.5".parse().unwrap());
    assert_eq!(
        engine::forwarded_client_ip(&h, &loopback),
        Some("10.0.0.5".to_string())
    );
}
