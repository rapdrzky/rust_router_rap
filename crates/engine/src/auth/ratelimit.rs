use super::guard::effective_peer_ip;
use super::session::ct_eq;
use axum::response::IntoResponse;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
const RATE_SHARDS: usize = 16;
#[derive(Default)]
pub struct RateState {
    pub window: HashMap<String, Vec<i64>>,
    pub inflight: HashMap<String, i64>,
    pub reserved: HashMap<String, (String, i64)>,
    pub token_total: HashMap<String, i64>,
}
pub static RATE_STATE: std::sync::LazyLock<Vec<tokio::sync::RwLock<RateState>>> =
    std::sync::LazyLock::new(|| {
        (0..RATE_SHARDS)
            .map(|_| tokio::sync::RwLock::new(RateState::default()))
            .collect()
    });
pub fn rate_shard(key_id: &str) -> usize {
    let mut h = 0usize;
    for b in key_id.bytes() {
        h = h.wrapping_mul(31).wrapping_add(b as usize);
    }
    h & (RATE_SHARDS - 1)
}
const THROTTLE_MAX_ENTRIES: usize = 4096;
fn sweep_throttle<K: Eq + std::hash::Hash + Clone>(
    map: &mut HashMap<K, Vec<Instant>>,
    window: Duration,
) {
    let now = Instant::now();
    map.retain(|_, hits| {
        hits.retain(|t| now.duration_since(*t) < window);
        !hits.is_empty()
    });
    if map.len() > THROTTLE_MAX_ENTRIES {
        // Drop the least-recently-active peers first. Bare HashMap iteration
        // order is arbitrary, so a plain `take(excess)` can evict exactly the
        // peer that is being locked out; sorting by newest timestamp makes the
        // eviction oldest-hit-first instead.
        let excess = map.len() - THROTTLE_MAX_ENTRIES;
        let mut victims: Vec<(K, Instant)> = map
            .iter()
            .map(|(key, hits)| {
                let last = hits.iter().max().copied().unwrap_or_else(Instant::now);
                (key.clone(), last)
            })
            .collect();
        victims.sort_unstable_by_key(|(_, last)| *last);
        for (key, _) in victims.into_iter().take(excess) {
            map.remove(&key);
        }
    }
}
static KEY_CREATE_LIMIT: LazyLock<Mutex<HashMap<std::net::IpAddr, Vec<Instant>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
pub fn key_creation_allowed(ip: std::net::IpAddr) -> bool {
    if ip.is_loopback() {
        return true;
    }
    let mut m = KEY_CREATE_LIMIT.lock().unwrap();
    let now = Instant::now();
    if m.len() > THROTTLE_MAX_ENTRIES {
        sweep_throttle(&mut m, Duration::from_secs(60));
    }
    let allowed = {
        let v = m.entry(ip).or_default();
        v.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
        v.len() < 5
    };
    if allowed {
        m.get_mut(&ip).unwrap().push(now);
    }
    if m.get(&ip).map(|v| v.is_empty()).unwrap_or(true) {
        m.remove(&ip);
    }
    allowed
}
const PROBE_LIMIT: usize = 20;
const PROBE_WINDOW: Duration = Duration::from_secs(60);
static PROBE_LIMITS: LazyLock<Mutex<HashMap<Option<std::net::IpAddr>, Vec<Instant>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
pub fn probe_fetch_allowed(peer: Option<std::net::IpAddr>) -> bool {
    if let Some(ip) = peer
        && ip.is_loopback()
    {
        return true;
    }
    let mut m = PROBE_LIMITS.lock().unwrap();
    let now = Instant::now();
    if m.len() > THROTTLE_MAX_ENTRIES {
        sweep_throttle(&mut m, PROBE_WINDOW);
    }
    let peer_key = peer;
    let allowed = {
        let v = m.entry(peer_key).or_default();
        v.retain(|t| now.duration_since(*t) < PROBE_WINDOW);
        v.len() < PROBE_LIMIT
    };
    if allowed {
        m.get_mut(&peer_key).unwrap().push(now);
    }
    if m.get(&peer_key).map(|v| v.is_empty()).unwrap_or(true) {
        m.remove(&peer_key);
    }
    allowed
}
pub async fn probe_rate_limit(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let peer = effective_peer_ip(&req);
    if !probe_fetch_allowed(peer) {
        return (
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            axum::Json(json!({ "error": {
                "code": "probe_throttled",
                "message": "Too many provider probes from this address; wait a minute"
            } })),
        )
            .into_response();
    }
    next.run(req).await
}
/// Failed sign-in attempts stop counting after this many seconds; it is also
/// the wait sent as `Retry-After`.
pub const TOKEN_ATTEMPT_WINDOW_SECS: u64 = 600;
const TOKEN_ATTEMPT_WINDOW: Duration = Duration::from_secs(TOKEN_ATTEMPT_WINDOW_SECS);
pub const TOKEN_MAX_FAILURES: usize = 5;
const TOKEN_MAX_ATTEMPTS: usize = TOKEN_MAX_FAILURES;
static TOKEN_ATTEMPTS: LazyLock<Mutex<HashMap<Option<std::net::IpAddr>, Vec<Instant>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
pub fn token_attempts_left(peer: Option<std::net::IpAddr>) -> bool {
    let mut m = TOKEN_ATTEMPTS.lock().unwrap();
    let now = Instant::now();
    if m.len() > THROTTLE_MAX_ENTRIES {
        sweep_throttle(&mut m, TOKEN_ATTEMPT_WINDOW);
    }
    let peer_key = peer;
    let allowed = {
        let v = m.entry(peer_key).or_default();
        v.retain(|t| now.duration_since(*t) < TOKEN_ATTEMPT_WINDOW);
        v.len() < TOKEN_MAX_ATTEMPTS
    };
    if m.get(&peer_key).map(|v| v.is_empty()).unwrap_or(true) {
        m.remove(&peer_key);
    }
    allowed
}
pub fn note_token_failure(peer: Option<std::net::IpAddr>) {
    let mut m = TOKEN_ATTEMPTS.lock().unwrap();
    let peer_key = peer;
    m.entry(peer_key).or_default().push(Instant::now());
    if m.get(&peer_key).map(|v| v.is_empty()).unwrap_or(true) {
        m.remove(&peer_key);
    }
}
pub fn note_token_accepted(peer: Option<std::net::IpAddr>, _method: &str, _path: &str) {
    let mut m = TOKEN_ATTEMPTS.lock().unwrap();
    m.remove(&peer);
}
pub fn token_is_valid(token: &str) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    {
        // Test builds read only the scoped cell: an ambient RR_DASHBOARD_TOKEN in
        // the developer's shell must not open the dashboard for every test.
        crate::auth::session::dashboard_token_override()
            .map(|expected| ct_eq(&expected, token))
            .unwrap_or(false)
    }
    #[cfg(not(any(test, feature = "test-support")))]
    match crypto::secrets::dashboard_token() {
        Some(expected) => ct_eq(&expected, token),
        None => false,
    }
}
static LOGIN_ATTEMPTS: LazyLock<Mutex<HashMap<Option<std::net::IpAddr>, Vec<Instant>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
pub fn login_attempts_left(peer: Option<std::net::IpAddr>) -> bool {
    let mut m = LOGIN_ATTEMPTS.lock().unwrap();
    let now = Instant::now();
    if m.len() > THROTTLE_MAX_ENTRIES {
        sweep_throttle(&mut m, TOKEN_ATTEMPT_WINDOW);
    }
    let v = m.entry(peer).or_default();
    v.retain(|t| now.duration_since(*t) < TOKEN_ATTEMPT_WINDOW);
    v.len() < TOKEN_MAX_ATTEMPTS
}
pub fn note_login_failure(peer: Option<std::net::IpAddr>) {
    let mut m = LOGIN_ATTEMPTS.lock().unwrap();
    m.entry(peer).or_default().push(Instant::now());
}
/// Only a correct password reaches this, so no third party can use it to
/// reopen a throttled address.
pub fn note_login_accepted(peer: Option<std::net::IpAddr>) {
    LOGIN_ATTEMPTS.lock().unwrap().remove(&peer);
}
static KEYCHECK_ATTEMPTS: LazyLock<Mutex<HashMap<Option<std::net::IpAddr>, Vec<Instant>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
pub fn keycheck_attempts_left(peer: Option<std::net::IpAddr>) -> bool {
    let mut m = KEYCHECK_ATTEMPTS.lock().unwrap();
    let now = Instant::now();
    if m.len() > THROTTLE_MAX_ENTRIES {
        sweep_throttle(&mut m, TOKEN_ATTEMPT_WINDOW);
    }
    let v = m.entry(peer).or_default();
    v.retain(|t| now.duration_since(*t) < TOKEN_ATTEMPT_WINDOW);
    v.len() < 10
}
pub fn note_keycheck_failure(peer: Option<std::net::IpAddr>) {
    let mut m = KEYCHECK_ATTEMPTS.lock().unwrap();
    let peer_key = peer;
    m.entry(peer_key).or_default().push(Instant::now());
    if m.get(&peer_key).map(|v| v.is_empty()).unwrap_or(true) {
        m.remove(&peer_key);
    }
}

const PLAYGROUND_LIMIT: usize = 120;
static PLAYGROUND_LIMITS: LazyLock<Mutex<HashMap<Option<std::net::IpAddr>, Vec<Instant>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub async fn playground_rate_limit(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let peer = effective_peer_ip(&req);
    let allowed = {
        let mut m = PLAYGROUND_LIMITS.lock().unwrap();
        let now = Instant::now();
        if m.len() > THROTTLE_MAX_ENTRIES {
            sweep_throttle(&mut m, PROBE_WINDOW);
        }
        let v = m.entry(peer).or_default();
        v.retain(|t| now.duration_since(*t) < PROBE_WINDOW);
        let ok = v.len() < PLAYGROUND_LIMIT;
        if ok {
            v.push(now);
        }
        ok
    };
    if !allowed {
        return (
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            axum::Json(json!({ "error": {
                "code": "playground_throttled",
                "message": "Too many playground requests from this address; wait a minute"
            } })),
        )
            .into_response();
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;

    #[test]
    fn probe_buckets_are_keyed_by_peer_ip() {
        let a: IpAddr = "198.51.100.41".parse().unwrap();
        let b: IpAddr = "198.51.100.42".parse().unwrap();
        for _ in 0..PROBE_LIMIT {
            assert!(
                probe_fetch_allowed(Some(a)),
                "peer A must be allowed up to the probe limit"
            );
        }
        assert!(
            !probe_fetch_allowed(Some(a)),
            "peer A must be throttled after the probe limit"
        );
        assert!(
            probe_fetch_allowed(Some(b)),
            "peer B must not inherit peer A's probe window"
        );
    }

    #[test]
    fn token_failure_buckets_are_keyed_by_peer_ip() {
        let a: IpAddr = "198.51.100.43".parse().unwrap();
        let b: IpAddr = "198.51.100.44".parse().unwrap();
        note_token_accepted(Some(a), "", "");
        note_token_accepted(Some(b), "", "");
        for _ in 0..TOKEN_MAX_FAILURES {
            note_token_failure(Some(a));
        }
        assert!(!token_attempts_left(Some(a)), "peer A must be locked out");
        assert!(
            token_attempts_left(Some(b)),
            "peer B must not inherit peer A's token failures"
        );
        note_token_accepted(Some(a), "", "");
        note_token_accepted(Some(b), "", "");
    }
}
