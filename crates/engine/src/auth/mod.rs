pub mod guard;
pub mod keys;
pub mod quota;
pub mod ratelimit;
pub mod session;
#[cfg(test)]
mod tests;
pub use guard::{
    auth_middleware, dashboard_csrf_guard, effective_peer_ip, token_from_cookie,
    token_from_cookie_header,
};
pub use keys::lookup_key;
pub use keys::{
    BANSOS_PUBLIC_KEY_SETTING, KeyInfo, NewApiKey, class_from_prefix, create_api_key, hash_key,
    key_info_by_id, published_bansos_key_id, rotate_api_key, secret_is_bansos,
    set_published_bansos_key, validate_expires_at,
};
pub use quota::{
    QuotaLease, RateSnapshot, add_token_usage, admit_request, count_requests_today, invalidate,
    rate_snapshot, release_request, token_total_used,
};
pub use quota::{invalidate_request_count, invalidate_token_total};
#[cfg(any(test, feature = "test-support"))]
pub use ratelimit::TOKEN_MAX_FAILURES;
pub use ratelimit::{
    TOKEN_ATTEMPT_WINDOW_SECS, key_creation_allowed, keycheck_attempts_left, login_attempts_left,
    note_keycheck_failure, note_login_accepted, note_login_failure, note_token_accepted,
    note_token_failure, playground_rate_limit, probe_rate_limit, token_attempts_left,
    token_is_valid,
};
pub use session::{
    DASHBOARD_COOKIE, SESSION_COOKIE_MAX_AGE_SECS, create_session_token, dashboard_login_enabled,
    dashboard_password, expiry_passed, hash_password, now_utc_text, password_matches,
    password_matches_blocking, revoke_session_token, session_identity, session_scope,
    spawn_session_sweep,
};
#[cfg(any(test, feature = "test-support"))]
pub use session::{
    set_test_dashboard_password, set_test_dashboard_token, set_test_loopback_no_auth,
};
