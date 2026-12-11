use crate::transport::api::{
    dashboard_logout, dashboard_user_session, keycheck_dashboard, session_me,
};
use crate::transport::http::{redirect_to_landing, serve_dashboard, serve_landing};
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::header::{COOKIE, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use engine::SharedState;
use serde_json::Value;
use std::net::SocketAddr;
use std::sync::Arc;
use tower::ServiceExt;
fn cookie_header(token: &str) -> String {
    format!("{}={}", engine::auth::DASHBOARD_COOKIE, token)
}
fn headers_with_cookie(token: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(COOKIE, cookie_header(token).parse().unwrap());
    headers
}
async fn page_state() -> (SharedState, sqlx::SqlitePool) {
    let pool = super::common::test_db("pages").await;
    let state: SharedState = Arc::new(pool.clone());
    (state, pool)
}
#[tokio::test]
async fn unauthenticated_dashboard_redirects_to_owner_login() {
    let (state, _pool) = page_state().await;
    let _guard = crate::tests::ENV_LOCK.lock().await;
    engine::auth::set_test_dashboard_password(Some("test-only-password".into()));
    let res = serve_dashboard(State(state.clone()), HeaderMap::new()).await;
    engine::auth::set_test_dashboard_password(None);
    assert_eq!(res.status(), StatusCode::FOUND);
    assert_eq!(
        res.headers().get(LOCATION).and_then(|v| v.to_str().ok()),
        Some("/signin")
    );
    // Without a password the login page cannot mint a session, so the landing
    // is the honest target.
    let res = serve_dashboard(State(state), HeaderMap::new()).await;
    assert_eq!(
        res.headers().get(LOCATION).and_then(|v| v.to_str().ok()),
        Some("/")
    );
}
#[tokio::test]
async fn live_admin_session_serves_dashboard() {
    let (state, pool) = page_state().await;
    let token = engine::auth::create_session_token(&pool, None, None, "admin", None)
        .await
        .unwrap();
    let res = serve_dashboard(State(state), headers_with_cookie(&token)).await;
    assert_eq!(res.status(), StatusCode::OK);
}
#[tokio::test]
async fn revoked_session_is_treated_as_unauthenticated() {
    let (state, pool) = page_state().await;
    let token = engine::auth::create_session_token(&pool, None, None, "admin", None)
        .await
        .unwrap();
    let _ = engine::auth::revoke_session_token(&pool, &token).await;
    let res = serve_dashboard(State(state), headers_with_cookie(&token)).await;
    assert_eq!(res.status(), StatusCode::FOUND);
}
#[tokio::test]
async fn dashboard_login_accepts_password_without_username() {
    let (state, _pool) = page_state().await;
    let _guard = crate::tests::ENV_LOCK.lock().await;
    engine::auth::set_test_dashboard_password(Some("test-only-password".into()));
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/login")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"password":"test-only-password"}"#))
        .unwrap();
    let res = crate::transport::api::dashboard_login(State(state), req).await;
    engine::auth::set_test_dashboard_password(None);
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers().contains_key(SET_COOKIE));
}
#[tokio::test]
async fn dashboard_login_rejects_wrong_password_without_username() {
    let (state, _pool) = page_state().await;
    let _guard = crate::tests::ENV_LOCK.lock().await;
    engine::auth::set_test_dashboard_password(Some("test-only-password".into()));
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/login")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"password":"wrong-password"}"#))
        .unwrap();
    let res = crate::transport::api::dashboard_login(State(state), req).await;
    engine::auth::set_test_dashboard_password(None);
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

fn login_request(ip: [u8; 4], password: &str) -> Request<Body> {
    req_with_ip(
        Method::POST,
        "/api/login",
        &format!(r#"{{"password":"{password}"}}"#),
        ip,
        None,
    )
}

async fn login_failures(state: &SharedState, ip: [u8; 4], attempts: usize) -> Vec<StatusCode> {
    let mut out = Vec::new();
    for _ in 0..attempts {
        out.push(
            crate::transport::api::dashboard_login(
                State(state.clone()),
                login_request(ip, "wrong-password"),
            )
            .await
            .status(),
        );
    }
    out
}

#[tokio::test]
async fn login_throttle_resets_on_success_and_locks_after_five_failures() {
    const OWNER: [u8; 4] = [10, 0, 0, 15];
    let (state, _pool) = page_state().await;
    let _guard = crate::tests::ENV_LOCK.lock().await;
    engine::auth::set_test_dashboard_password(Some("test-only-password".into()));
    let before = login_failures(&state, OWNER, 4).await;
    let accepted = crate::transport::api::dashboard_login(
        State(state.clone()),
        login_request(OWNER, "test-only-password"),
    )
    .await
    .status();
    let after_reset = login_failures(&state, OWNER, 5).await;
    let locked = crate::transport::api::dashboard_login(
        State(state.clone()),
        login_request(OWNER, "test-only-password"),
    )
    .await;
    let locked_status = locked.status();
    let retry_after = locked
        .headers()
        .get(axum::http::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let locked_body = response_json(locked).await;
    engine::auth::set_test_dashboard_password(None);
    let expected_retry_after = engine::auth::TOKEN_ATTEMPT_WINDOW_SECS.to_string();
    assert!(
        before.iter().all(|s| *s == StatusCode::UNAUTHORIZED),
        "wrong passwords must be refused before the lock: {before:?}"
    );
    assert_eq!(accepted, StatusCode::OK, "a correct password must sign in");
    assert!(
        after_reset.iter().all(|s| *s == StatusCode::UNAUTHORIZED),
        "a successful sign-in must clear earlier failures: {after_reset:?}"
    );
    assert_eq!(locked_status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(retry_after.as_deref(), Some(expected_retry_after.as_str()));
    assert_eq!(locked_body["error"]["code"], "dashboard_login_throttled");
}

#[tokio::test]
async fn unified_signin_resets_login_failures() {
    const OWNER: [u8; 4] = [10, 0, 0, 16];
    let (state, _pool) = page_state().await;
    let _guard = crate::tests::ENV_LOCK.lock().await;
    engine::auth::set_test_dashboard_password(Some("test-only-password".into()));
    let before = login_failures(&state, OWNER, 4).await;
    let signed_in = dashboard_user_session(
        State(state.clone()),
        req_with_ip(
            Method::POST,
            "/api/user/session",
            r#"{"api_key":"test-only-password"}"#,
            OWNER,
            None,
        ),
    )
    .await
    .status();
    let after = login_failures(&state, OWNER, 5).await;
    engine::auth::set_test_dashboard_password(None);
    assert!(
        before.iter().all(|s| *s == StatusCode::UNAUTHORIZED),
        "{before:?}"
    );
    assert_eq!(signed_in, StatusCode::OK);
    assert!(
        after.iter().all(|s| *s == StatusCode::UNAUTHORIZED),
        "the unified sign-in must clear login failures: {after:?}"
    );
}

#[tokio::test]
async fn owner_password_via_unified_signin_mints_admin_session() {
    let (state, _pool) = page_state().await;
    let _guard = crate::tests::ENV_LOCK.lock().await;
    engine::auth::set_test_dashboard_password(Some("makanbang123".into()));
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/user/session")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"api_key":"makanbang123"}"#))
        .unwrap();
    let res = dashboard_user_session(State(state), req).await;
    engine::auth::set_test_dashboard_password(None);
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers().contains_key(SET_COOKIE));
    let bytes = axum::body::to_bytes(res.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["data"]["role"], "admin");
}
#[tokio::test]
async fn wrong_owner_password_is_rejected() {
    let (state, _pool) = page_state().await;
    let _guard = crate::tests::ENV_LOCK.lock().await;
    engine::auth::set_test_dashboard_password(Some("makanbang123".into()));
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/user/session")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"api_key":"wrong-pass"}"#))
        .unwrap();
    let res = dashboard_user_session(State(state), req).await;
    engine::auth::set_test_dashboard_password(None);
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}
#[tokio::test]
async fn signed_in_session_still_gets_the_landing_page() {
    let (state, pool) = page_state().await;
    let token = engine::auth::create_session_token(&pool, None, None, "admin", None)
        .await
        .unwrap();
    // The landing page stays public even with a live session: refreshing "/"
    // must never bounce a signed-in visitor to the dashboard.
    let res = serve_landing(State(state), headers_with_cookie(&token)).await;
    assert_eq!(res.status(), StatusCode::OK);
}
#[tokio::test]
async fn anonymous_visitor_sees_the_landing_page() {
    let (state, _pool) = page_state().await;
    let res = serve_landing(State(state), HeaderMap::new()).await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("/assets/main-"));
    assert!(html.contains("Rap Router"));
    assert!(html.contains("lang=\"en\""));
    assert!(html.contains("id=\"app\""));
}
#[tokio::test]
async fn landing_router_serves_root_and_redirects_every_other_public_path() {
    use tower::util::ServiceExt;
    let (state, _pool) = page_state().await;
    let app = crate::transport::http::landing_router(state);
    let get = |uri: &'static str| {
        Request::builder()
            .method(Method::GET)
            .uri(uri)
            .body(Body::empty())
            .unwrap()
    };
    let res = app.clone().oneshot(get("/")).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK, "/ must serve the landing");
    let res = app.clone().oneshot(get("/checkapikey")).await.unwrap();
    assert_eq!(
        res.status(),
        StatusCode::OK,
        "/checkapikey must serve the key checker"
    );
    let res = app.clone().oneshot(get("/signin")).await.unwrap();
    assert_eq!(
        res.status(),
        StatusCode::OK,
        "/signin must serve the sign-in page"
    );
    let res = app.clone().oneshot(get("/login")).await.unwrap();
    assert_eq!(
        res.status(),
        StatusCode::PERMANENT_REDIRECT,
        "/login must redirect to the renamed route"
    );
    assert_eq!(
        res.headers().get(LOCATION).and_then(|v| v.to_str().ok()),
        Some("/signin")
    );
    let res = app.clone().oneshot(get("/keycheck")).await.unwrap();
    assert_eq!(
        res.status(),
        StatusCode::PERMANENT_REDIRECT,
        "/keycheck must redirect to the renamed route"
    );
    assert_eq!(
        res.headers().get(LOCATION).and_then(|v| v.to_str().ok()),
        Some("/checkapikey")
    );
    for (path, target) in [
        ("/landing", "/"),
        ("/landing/", "/"),
        ("/home", "/"),
        ("/home/", "/"),
        ("/landing.html", "/"),
        ("/index.html", "/"),
    ] {
        let res = app.clone().oneshot(get(path)).await.unwrap();
        assert_eq!(
            res.status(),
            StatusCode::PERMANENT_REDIRECT,
            "{path} must be a permanent redirect"
        );
        assert_eq!(
            res.headers().get(LOCATION).and_then(|v| v.to_str().ok()),
            Some(target),
            "{path} must point at {target}"
        );
    }
}
#[tokio::test]
async fn landing_aliases_redirect_to_canonical_root() {
    for alias in ["/landing", "/home", "/landing.html", "/index.html"] {
        let res = redirect_to_landing().await;
        assert_eq!(
            res.status(),
            StatusCode::PERMANENT_REDIRECT,
            "{alias} should be a permanent redirect"
        );
        assert_eq!(
            res.headers().get(LOCATION).and_then(|v| v.to_str().ok()),
            Some("/"),
            "{alias} should point at the canonical /"
        );
    }
}
#[test]
fn dashboard_slugs_cover_every_frontend_slug() {
    let core = include_str!("../../../../web/dashboard/src/lib/dash.svelte.ts");
    let format = include_str!("../../../../web/dashboard/src/lib/format.ts");
    let entries = |src: &'static str, opener: &str| -> Vec<(String, String)> {
        let start = src.find(opener).unwrap_or_else(|| panic!("no {opener}"));
        let rest = &src[start + opener.len()..];
        let end = rest.find("};").expect("unterminated object literal");
        rest[..end]
            .lines()
            .filter_map(|line| {
                let line = line.trim().trim_end_matches(',');
                let (key, value) = line.split_once(':')?;
                let clean = |s: &str| s.trim().trim_matches(['\'', '"']).to_string();
                (!key.trim().is_empty()).then(|| (clean(key), clean(value)))
            })
            .collect()
    };
    let emitted = entries(core, "TAB_SLUGS: Record<string, string> = {");
    let accepted = entries(format, "const SLUG_TABS: Record<string, string> = {");
    assert!(!emitted.is_empty(), "TAB_SLUGS parsed empty");
    assert!(!accepted.is_empty(), "SLUG_TABS parsed empty");
    for (_, slug) in &emitted {
        assert!(
            crate::transport::http::DASHBOARD_SLUGS.contains(&slug.as_str()),
            "TAB_SLUGS emits '{slug}' but no dashboard route serves it"
        );
    }
    for (slug, _) in &accepted {
        let retired_into_live = crate::transport::http::RETIRED_DASHBOARD_SLUGS
            .iter()
            .any(|(old, new)| old == slug && crate::transport::http::DASHBOARD_SLUGS.contains(new));
        assert!(
            crate::transport::http::DASHBOARD_SLUGS.contains(&slug.as_str()) || retired_into_live,
            "SLUG_TABS accepts '{slug}' but no dashboard route serves or redirects it"
        );
    }
    for slug in crate::transport::http::DASHBOARD_SLUGS {
        let mapped = accepted.iter().any(|(s, _)| s == slug);
        let tab_emits = emitted.iter().any(|(_, s)| s == slug);
        assert!(
            mapped || tab_emits,
            "server routes '/{slug}' but the frontend cannot map it to a tab"
        );
    }
    for (old, new) in crate::transport::http::RETIRED_DASHBOARD_SLUGS {
        assert!(
            !crate::transport::http::DASHBOARD_SLUGS.contains(old),
            "retired slug '/{old}' is also routed as a live dashboard page"
        );
        assert!(
            crate::transport::http::DASHBOARD_SLUGS.contains(new),
            "retired slug '/{old}' redirects to '/{new}' which has no route"
        );
    }
}
fn req_with_ip(
    method: Method,
    uri: &str,
    body: &str,
    ip: [u8; 4],
    cookie: Option<&str>,
) -> Request<Body> {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .extension(ConnectInfo(SocketAddr::from((ip, 6666))));
    if let Some(c) = cookie {
        b = b.header(COOKIE, c);
    }
    b.body(Body::from(body.to_string())).unwrap()
}

async fn response_json(res: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(res.into_body(), 1024 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn set_cookie_value(res: &axum::response::Response) -> Option<String> {
    res.headers()
        .get(SET_COOKIE)?
        .to_str()
        .ok()
        .map(str::to_string)
}

fn session_token_from_set_cookie(value: &str) -> Option<String> {
    let prefix = format!("{}=", engine::auth::DASHBOARD_COOKIE);
    value
        .split(';')
        .next()?
        .strip_prefix(&prefix)
        .map(str::to_string)
}

async fn seed_user_api_key(pool: &sqlx::SqlitePool) -> String {
    let raw = "sk-test-user-0001";
    let hash = engine::auth::hash_key(raw);
    sqlx::query(
        "INSERT INTO api_keys (id, name, key_hash, is_active) VALUES ('key-user-1', 'user', ?, 1)",
    )
    .bind(&hash)
    .execute(pool)
    .await
    .unwrap();
    raw.to_string()
}

#[tokio::test]
async fn user_api_key_via_unified_signin_mints_user_session_with_bound_key() {
    let (state, pool) = page_state().await;
    let raw = seed_user_api_key(&pool).await;
    let res = dashboard_user_session(
        State(state.clone()),
        req_with_ip(
            Method::POST,
            "/api/user/session",
            &format!(r#"{{"api_key":"{raw}"}}"#),
            [10, 0, 0, 2],
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let sc = set_cookie_value(&res).expect("session cookie");
    assert!(sc.contains("HttpOnly"));
    let v = response_json(res).await;
    assert_eq!(v["data"]["role"], "user");
    let token = session_token_from_set_cookie(&sc).unwrap();
    let hash = engine::auth::hash_key(&token);
    let row: (String, Option<String>) =
        sqlx::query_as("SELECT role, key_id FROM dashboard_sessions WHERE token_hash = ?")
            .bind(&hash)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row.0, "user");
    assert_eq!(row.1.as_deref(), Some("key-user-1"));
}

#[tokio::test]
async fn user_api_key_expired_in_wib_is_rejected_at_unified_signin() {
    let (state, pool) = page_state().await;
    let raw = seed_user_api_key(&pool).await;
    // Two hours ahead of UTC is five hours behind WIB: expired for the gateway,
    // still valid for a UTC comparison.
    sqlx::query(
        "UPDATE api_keys SET expires_at = datetime('now', '+2 hours') \
         WHERE id = 'key-user-1'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let res = dashboard_user_session(
        State(state),
        req_with_ip(
            Method::POST,
            "/api/user/session",
            &format!(r#"{{"api_key":"{raw}"}}"#),
            [10, 0, 0, 17],
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let v = response_json(res).await;
    assert_eq!(v["error"]["code"], "user_session_rejected");
    assert_eq!(v["error"]["message"], "That key has expired");
}

#[tokio::test]
async fn session_me_without_cookie_reports_signed_out() {
    let (state, _pool) = page_state().await;
    let res = session_me(
        State(state),
        req_with_ip(Method::GET, "/api/session/me", "", [10, 0, 0, 3], None),
    )
    .await;
    let v = response_json(res).await;
    assert_eq!(v["data"]["signed_in"], false);
    assert_eq!(v["data"]["role"], Value::Null);
}

#[tokio::test]
async fn session_me_reports_admin_and_user_roles() {
    let (state, pool) = page_state().await;
    let admin_token = engine::auth::create_session_token(&pool, None, None, "admin", None)
        .await
        .unwrap();
    let admin_cookie = format!("{}={}", engine::auth::DASHBOARD_COOKIE, admin_token);
    let res = session_me(
        State(state.clone()),
        req_with_ip(
            Method::GET,
            "/api/session/me",
            "",
            [10, 0, 0, 3],
            Some(&admin_cookie),
        ),
    )
    .await;
    let v = response_json(res).await;
    assert_eq!(v["data"]["signed_in"], true);
    assert_eq!(v["data"]["role"], "admin");
    assert_eq!(v["data"]["key_id"], Value::Null);

    let user_token =
        engine::auth::create_session_token(&pool, None, None, "user", Some("key-user-1".into()))
            .await
            .unwrap();
    let user_cookie = format!("{}={}", engine::auth::DASHBOARD_COOKIE, user_token);
    let res = session_me(
        State(state),
        req_with_ip(
            Method::GET,
            "/api/session/me",
            "",
            [10, 0, 0, 3],
            Some(&user_cookie),
        ),
    )
    .await;
    let v = response_json(res).await;
    assert_eq!(v["data"]["role"], "user");
    assert_eq!(v["data"]["key_id"], "key-user-1");
}

#[tokio::test]
async fn logout_revokes_session_and_clears_cookie() {
    let (state, pool) = page_state().await;
    let token = engine::auth::create_session_token(&pool, None, None, "admin", None)
        .await
        .unwrap();
    let cookie = format!("{}={}", engine::auth::DASHBOARD_COOKIE, token);
    let res = dashboard_logout(
        State(state.clone()),
        req_with_ip(
            Method::POST,
            "/api/logout",
            "",
            [10, 0, 0, 4],
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let sc = set_cookie_value(&res).expect("clear-cookie header");
    assert!(sc.contains("Max-Age=0"));

    let res = session_me(
        State(state),
        req_with_ip(
            Method::GET,
            "/api/session/me",
            "",
            [10, 0, 0, 4],
            Some(&cookie),
        ),
    )
    .await;
    let v = response_json(res).await;
    assert_eq!(v["data"]["signed_in"], false);
}

#[tokio::test]
async fn logout_failure_keeps_the_session_cookie() {
    let (state, pool) = page_state().await;
    let token = engine::auth::create_session_token(&pool, None, None, "admin", None)
        .await
        .unwrap();
    pool.close().await;
    let res = dashboard_logout(
        State(state),
        req_with_ip(
            Method::POST,
            "/api/logout",
            "",
            [10, 0, 0, 4],
            Some(&cookie_header(&token)),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        !res.headers().contains_key(SET_COOKIE),
        "a failed logout must not clear the cookie"
    );
}

#[tokio::test]
async fn keycheck_reports_key_details() {
    let (state, pool) = page_state().await;
    let raw = seed_user_api_key(&pool).await;
    sqlx::query("UPDATE api_keys SET daily_quota = 5, token_limit = 100 WHERE id = 'key-user-1'")
        .execute(&pool)
        .await
        .unwrap();
    for (id, provider, prompt, completion) in [
        ("usage-live", "p1", 2_i64, 1_i64),
        ("usage-cache", "cache", 10, 5),
    ] {
        sqlx::query(
            "INSERT INTO usage_logs (id, timestamp, model_requested, model_actual, provider_name, \
             prompt_tokens, completion_tokens, status_code, key_id) \
             VALUES (?, datetime('now', '+7 hours'), 'm', 'm', ?, ?, ?, 200, 'key-user-1')",
        )
        .bind(id)
        .bind(provider)
        .bind(prompt)
        .bind(completion)
        .execute(&pool)
        .await
        .unwrap();
    }
    let res = keycheck_dashboard(
        State(state),
        req_with_ip(
            Method::POST,
            "/api/keycheck",
            &format!(r#"{{"api_key":"{raw}"}}"#),
            [10, 0, 0, 5],
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let v = response_json(res).await;
    assert_eq!(v["data"]["id"], "key-user-1");
    assert_eq!(v["data"]["is_active"], true);
    assert!(v["data"]["status"].is_string());
    assert_eq!(
        v["data"]["policy"]["requests_today"], 1,
        "cache hits must not be presented as quota-consuming requests"
    );
    assert_eq!(
        v["data"]["policy"]["tokens_used"], 3,
        "cache hits must not be presented as budget-consuming tokens"
    );
}

#[tokio::test]
async fn keycheck_unknown_key_is_404() {
    let (state, _pool) = page_state().await;
    let res = keycheck_dashboard(
        State(state),
        req_with_ip(
            Method::POST,
            "/api/keycheck",
            r#"{"api_key":"nope"}"#,
            [10, 0, 0, 6],
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let v = response_json(res).await;
    assert_eq!(v["error"]["code"], "keycheck_key_not_found");
}

#[tokio::test]
async fn keycheck_throttled_after_repeated_failures() {
    let (state, _pool) = page_state().await;
    let mut throttled = false;
    for _ in 0..40 {
        let res = keycheck_dashboard(
            State(state.clone()),
            req_with_ip(
                Method::POST,
                "/api/keycheck",
                r#"{"api_key":"nope"}"#,
                [10, 0, 0, 7],
                None,
            ),
        )
        .await;
        if res.status() == StatusCode::TOO_MANY_REQUESTS {
            throttled = true;
            break;
        }
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }
    assert!(throttled, "repeated failures must throttle");
}

#[tokio::test]
async fn keycheck_bad_body_is_400() {
    let (state, _pool) = page_state().await;
    let res = keycheck_dashboard(
        State(state),
        req_with_ip(
            Method::POST,
            "/api/keycheck",
            "not json",
            [10, 0, 0, 8],
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}
fn req_auth(
    method: Method,
    uri: &str,
    ip: [u8; 4],
    cookie: &str,
    origin: Option<&str>,
    host: Option<&str>,
) -> Request<Body> {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .extension(ConnectInfo(SocketAddr::from((ip, 6666))));
    b = b.header(COOKIE, cookie);
    if let Some(o) = origin {
        b = b.header("origin", o);
    }
    if let Some(h) = host {
        b = b.header("host", h);
    }
    b.body(Body::empty()).unwrap()
}

async fn auth_router(state: SharedState) -> axum::Router<()> {
    let engine = Arc::new(providers::router::RoutingEngine::new(state.clone()));
    engine.refresh_cache().await.unwrap();
    crate::transport::http::dashboard_router(
        state.clone(),
        super::common::app_state(&state, engine),
    )
}

#[tokio::test]
async fn csrf_blocks_cross_origin_post() {
    let (state, pool) = page_state().await;
    let token = engine::auth::create_session_token(&pool, None, None, "admin", None)
        .await
        .unwrap();
    let cookie = format!("{}={}", engine::auth::DASHBOARD_COOKIE, token);
    let app = auth_router(state).await;

    let resp = app
        .clone()
        .oneshot(req_auth(
            Method::POST,
            "/logout",
            [10, 0, 0, 9],
            &cookie,
            Some("http://evil.example"),
            Some("raprouter.test"),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let v = response_json(resp).await;
    assert_eq!(v["error"]["code"], "dashboard_cross_origin_blocked");
}

#[tokio::test]
async fn csrf_allows_same_origin_post() {
    let (state, pool) = page_state().await;
    let token = engine::auth::create_session_token(&pool, None, None, "admin", None)
        .await
        .unwrap();
    let cookie = format!("{}={}", engine::auth::DASHBOARD_COOKIE, token);
    let app = auth_router(state).await;

    let resp = app
        .clone()
        .oneshot(req_auth(
            Method::POST,
            "/logout",
            [10, 0, 0, 10],
            &cookie,
            Some("http://raprouter.test"),
            Some("raprouter.test"),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let sc = set_cookie_value(&resp).expect("clear-cookie header");
    assert!(sc.contains("Max-Age=0"));
}

#[tokio::test]
async fn role_gating_denies_user_on_admin_surface() {
    let (state, pool) = page_state().await;
    let token =
        engine::auth::create_session_token(&pool, None, None, "user", Some("key-user-1".into()))
            .await
            .unwrap();
    let cookie = format!("{}={}", engine::auth::DASHBOARD_COOKIE, token);
    let app = auth_router(state).await;

    let resp = app
        .clone()
        .oneshot(req_auth(
            Method::GET,
            "/providers",
            [10, 0, 0, 11],
            &cookie,
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let v = response_json(resp).await;
    assert_eq!(v["error"]["code"], "user_forbidden");
}

#[tokio::test]
async fn role_gating_allows_user_on_user_paths() {
    let (state, pool) = page_state().await;
    seed_user_api_key(&pool).await;
    let token =
        engine::auth::create_session_token(&pool, None, None, "user", Some("key-user-1".into()))
            .await
            .unwrap();
    let cookie = format!("{}={}", engine::auth::DASHBOARD_COOKIE, token);
    let app = auth_router(state).await;

    let resp = app
        .clone()
        .oneshot(req_auth(
            Method::GET,
            "/user/usage",
            [10, 0, 0, 12],
            &cookie,
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn role_gating_allows_admin_on_admin_surface() {
    let (state, pool) = page_state().await;
    let token = engine::auth::create_session_token(&pool, None, None, "admin", None)
        .await
        .unwrap();
    let cookie = format!("{}={}", engine::auth::DASHBOARD_COOKIE, token);
    let app = auth_router(state).await;

    let resp = app
        .clone()
        .oneshot(req_auth(
            Method::GET,
            "/providers",
            [10, 0, 0, 13],
            &cookie,
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}
#[tokio::test]
async fn csrf_bypasses_origin_check_for_safe_methods() {
    let (state, pool) = page_state().await;
    let token = engine::auth::create_session_token(&pool, None, None, "admin", None)
        .await
        .unwrap();
    let cookie = format!("{}={}", engine::auth::DASHBOARD_COOKIE, token);
    let app = auth_router(state).await;

    for method in [Method::GET, Method::HEAD, Method::OPTIONS] {
        let resp = app
            .clone()
            .oneshot(req_auth(
                method.clone(),
                "/providers",
                [10, 0, 0, 14],
                &cookie,
                Some("http://evil.example"),
                Some("raprouter.test"),
            ))
            .await
            .unwrap();
        assert_ne!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "{method} must not be origin-blocked"
        );
    }
}

#[tokio::test]
async fn unknown_page_serves_html_404() {
    let req = Request::builder()
        .method(Method::GET)
        .uri("/nope")
        .body(Body::empty())
        .unwrap();
    let res = crate::transport::http::serve_static_or_404(req).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let content_type = res
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(
        content_type.starts_with("text/html"),
        "an unknown page must render HTML, got {content_type:?}"
    );
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("404"), "the page must name the status");
    assert!(html.contains("This path does not exist."));
}

#[tokio::test]
async fn unknown_v1_path_keeps_json_envelope() {
    let req = Request::builder()
        .method(Method::GET)
        .uri("/v1/nope")
        .body(Body::empty())
        .unwrap();
    let res = crate::transport::http::serve_static_or_404(req).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let body = response_json(res).await;
    assert!(
        body["error"]["code"].is_string(),
        "the API envelope must keep a code: {body}"
    );
    assert!(body["error"]["message"].is_string());
    assert!(body["error"]["type"].is_string());
}

#[tokio::test]
async fn unknown_api_route_keeps_json_envelope() {
    let _guard = crate::tests::ENV_LOCK.lock().await;
    engine::auth::set_test_dashboard_password(None);
    let (state, _pool) = page_state().await;
    let app = axum::Router::new().nest("/api", auth_router(state).await);
    let res = app
        .oneshot(req_with_ip(
            Method::GET,
            "/api/nope",
            "",
            [127, 0, 0, 1],
            None,
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let content_type = res
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(
        content_type.starts_with("application/json"),
        "an unknown API path must stay JSON, got {content_type:?}"
    );
    let body = response_json(res).await;
    assert!(
        body["error"]["code"].is_string(),
        "the API envelope must keep a code: {body}"
    );
    assert!(body["error"]["message"].is_string());
    assert!(body["error"]["type"].is_string());
}
