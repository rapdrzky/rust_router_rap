use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use engine::SharedState;
use engine::auth::{
    DASHBOARD_COOKIE, SESSION_COOKIE_MAX_AGE_SECS, TOKEN_ATTEMPT_WINDOW_SECS, create_session_token,
    dashboard_password, effective_peer_ip, login_attempts_left, note_login_accepted,
    note_login_failure, note_token_accepted, note_token_failure, password_matches_blocking,
    revoke_session_token, token_attempts_left, token_from_cookie, token_is_valid,
};
use serde::Deserialize;
use serde_json::json;
const MAX_SESSION_BODY_BYTES: usize = 4 * 1024;
#[derive(Deserialize)]
pub struct SessionRequest {
    token: String,
}
pub async fn dashboard_session(State(pool): State<SharedState>, req: Request) -> Response {
    if !crate::transport::api::is_json_request(&req) {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content_type_required",
            "Send Content-Type: application/json",
        );
    }
    let peer = effective_peer_ip(&req);
    let secure = cookie_secure(&req);
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let ip = peer.map(|i| i.to_string());
    let ua = user_agent(&req);
    if !token_attempts_left(peer) {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            engine::codes::DASHBOARD_TOKEN_THROTTLED,
            "Too many dashboard token attempts from this address; wait a few minutes and try again",
        );
    }
    let body = match axum::body::to_bytes(req.into_body(), MAX_SESSION_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid_request",
                "Session body is too large",
            );
        }
    };
    let parsed: SessionRequest = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(_) => {
            return error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Send {\"token\": \"…\"}",
            );
        }
    };
    if !token_is_valid(&parsed.token) {
        note_token_failure(peer);
        store::logs::audit(
            store::logs::SecurityEvent::new(
                store::logs::SEV_WARN,
                store::logs::CAT_ACCESS,
                "token_exchange_rejected",
                store::logs::OUT_DENY,
                "Dashboard session exchange failed: bad recovery token",
            )
            .client(ip.clone(), None)
            .request(&method, &path),
        );
        return error(
            StatusCode::FORBIDDEN,
            "dashboard_token_rejected",
            "That token is not the one this gateway accepts",
        );
    }
    note_token_accepted(peer, &method, &path);
    store::logs::audit(
        store::logs::SecurityEvent::new(
            store::logs::SEV_NOTICE,
            store::logs::CAT_ACCESS,
            "token_exchange_succeeded",
            store::logs::OUT_ALLOW,
            "Dashboard session created via recovery-token exchange",
        )
        .client(ip.clone(), None)
        .request(&method, &path),
    );
    let session_token = match create_session_token(&pool, ip, ua, "admin", None).await {
        Ok(t) => t,
        Err(e) => {
            return error_owned(
                StatusCode::INTERNAL_SERVER_ERROR,
                "session_create_failed",
                e.to_string(),
            );
        }
    };
    let Some(cookie) = dashboard_cookie(session_token, secure) else {
        return error(
            StatusCode::BAD_REQUEST,
            "dashboard_token_not_cookie_safe",
            "The session could not be stored in a cookie",
        );
    };
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({ "data": { "signed_in": true } })),
    )
        .into_response()
}
fn user_agent(req: &Request) -> Option<String> {
    req.headers()
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(256).collect())
}
pub async fn dashboard_login(State(pool): State<SharedState>, req: Request) -> Response {
    if !crate::transport::api::is_json_request(&req) {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content_type_required",
            "Send Content-Type: application/json",
        );
    }
    let peer = effective_peer_ip(&req);
    let secure = cookie_secure(&req);
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let ip = peer.map(|i| i.to_string());
    let ua = user_agent(&req);
    #[derive(serde::Deserialize)]
    struct LoginBody {
        password: String,
    }
    let Some(expected_pass) = dashboard_password() else {
        return error(
            StatusCode::CONFLICT,
            "dashboard_login_not_configured",
            "Password login is not configured on this gateway",
        );
    };
    if !login_attempts_left(peer) {
        return login_throttled();
    }
    let body = match axum::body::to_bytes(req.into_body(), MAX_SESSION_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid_request",
                "Login body is too large",
            );
        }
    };
    let parsed: LoginBody = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(_) => {
            return error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Send {\"password\": \"…\"}",
            );
        }
    };
    if !password_matches_blocking(&parsed.password, &expected_pass).await {
        note_login_failure(peer);
        store::logs::audit(
            store::logs::SecurityEvent::new(
                store::logs::SEV_WARN,
                store::logs::CAT_ACCESS,
                "login_rejected",
                store::logs::OUT_DENY,
                "Dashboard login rejected: wrong password",
            )
            .client(ip.clone(), None)
            .request(&method, &path)
            .detail("user_agent", json!(ua)),
        );
        return error(
            StatusCode::UNAUTHORIZED,
            "dashboard_login_rejected",
            "Wrong password",
        );
    }
    note_login_accepted(peer);
    note_token_accepted(peer, &method, &path);
    store::logs::audit(
        store::logs::SecurityEvent::new(
            store::logs::SEV_NOTICE,
            store::logs::CAT_ACCESS,
            "login_succeeded",
            store::logs::OUT_ALLOW,
            "Dashboard operator signed in",
        )
        .client(ip.clone(), None)
        .request(&method, &path)
        .detail("user_agent", json!(ua)),
    );
    let session_token = match create_session_token(&pool, ip, ua, "admin", None).await {
        Ok(t) => t,
        Err(e) => {
            return error_owned(
                StatusCode::INTERNAL_SERVER_ERROR,
                "session_create_failed",
                e.to_string(),
            );
        }
    };
    let Some(cookie) = dashboard_cookie(session_token, secure) else {
        return error(
            StatusCode::BAD_REQUEST,
            "dashboard_token_not_cookie_safe",
            "The session could not be stored in a cookie",
        );
    };
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({ "data": { "signed_in": true } })),
    )
        .into_response()
}
pub async fn dashboard_logout(State(pool): State<SharedState>, req: Request) -> Response {
    let secure = cookie_secure(&req);
    if let Some(token) = token_from_cookie(&req) {
        // Revoke before clearing the cookie: a failed logout must keep the
        // credential working instead of reporting a sign-out that did not happen.
        if revoke_session_token(&pool, &token).await.is_err() {
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "dashboard_logout_failed",
                "The session could not be ended; try again",
            );
        }
    }
    let Some(cookie) = clear_cookie(secure) else {
        return error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "dashboard_logout_failed",
            "Could not clear the session",
        );
    };
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({ "data": { "signed_in": false } })),
    )
        .into_response()
}
fn dashboard_cookie(token: String, secure: bool) -> Option<HeaderValue> {
    let value = format!(
        "{}={}; HttpOnly;{} SameSite=Strict; Path=/; Max-Age={}",
        DASHBOARD_COOKIE,
        token,
        if secure { " Secure;" } else { "" },
        SESSION_COOKIE_MAX_AGE_SECS
    );
    HeaderValue::from_str(&value).ok()
}
fn clear_cookie(secure: bool) -> Option<HeaderValue> {
    let value = format!(
        "{}=; HttpOnly;{} SameSite=Strict; Path=/; Max-Age=0",
        DASHBOARD_COOKIE,
        if secure { " Secure;" } else { "" },
    );
    HeaderValue::from_str(&value).ok()
}

/// Whether a session cookie must carry `Secure`. True when the request arrived
/// over HTTPS (trusted-proxy aware), or when this gateway is bound to an
/// address other than loopback/unspecified: such a listener exists to be
/// reached remotely, and without `x-forwarded-proto` support a plain HTTP bind
/// would otherwise drop the flag forever. Cookie-only clients still send it
/// over plain HTTP on those binds; the flag merely stops browsers from
/// silently downgrading on the next request.
fn cookie_secure(req: &Request) -> bool {
    if crate::infra::security::request_is_https(req) {
        return true;
    }
    req.extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .is_some_and(|peer| !peer.0.ip().is_loopback() && !peer.0.ip().is_unspecified())
}
/// 429 for the shared sign-in throttle; `Retry-After` states the window the
/// limiter counts failures over, not a smaller guess.
fn login_throttled() -> Response {
    let mut res = error_owned(
        StatusCode::TOO_MANY_REQUESTS,
        "dashboard_login_throttled",
        format!(
            "Too many login attempts from this address; try again in {} minutes",
            TOKEN_ATTEMPT_WINDOW_SECS / 60
        ),
    );
    if let Ok(value) = HeaderValue::from_str(&TOKEN_ATTEMPT_WINDOW_SECS.to_string()) {
        res.headers_mut().insert(header::RETRY_AFTER, value);
    }
    res
}
fn error(status: StatusCode, code: &'static str, message: &'static str) -> Response {
    (
        status,
        Json(json!({
            "error": { "message": message, "type": "invalid_request_error", "code": code }
        })),
    )
        .into_response()
}
fn error_owned(status: StatusCode, code: &'static str, message: String) -> Response {
    (
        status,
        Json(json!({
            "error": { "message": message, "type": "invalid_request_error", "code": code }
        })),
    )
        .into_response()
}
pub async fn dashboard_user_session(State(pool): State<SharedState>, req: Request) -> Response {
    if !crate::transport::api::is_json_request(&req) {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content_type_required",
            "Send Content-Type: application/json",
        );
    }
    let peer = effective_peer_ip(&req);
    let secure = cookie_secure(&req);
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let ip = peer.map(|i| i.to_string());
    let ua = user_agent(&req);
    if !engine::auth::keycheck_attempts_left(peer) {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "keycheck_throttled",
            "Too many sign-in attempts from this address; wait a few minutes",
        );
    }
    #[derive(Deserialize)]
    struct UserSessionBody {
        api_key: String,
    }
    let body = match axum::body::to_bytes(req.into_body(), MAX_SESSION_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid_request",
                "Sign-in body is too large",
            );
        }
    };
    let parsed: UserSessionBody = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(_) => {
            return error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Send {\"api_key\": \"…\"}",
            );
        }
    };
    let key = parsed.api_key.trim();
    if key.is_empty() {
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "api_key is required",
        );
    }
    let hash = engine::auth::hash_key(key);
    let row = sqlx::query_as::<_, (String, bool, Option<String>)>(
        "SELECT id, is_active, expires_at FROM api_keys WHERE key_hash = ?",
    )
    .bind(&hash)
    .fetch_optional(&*pool)
    .await;
    let row = match row {
        Ok(r) => r,
        Err(e) => return error_owned(StatusCode::INTERNAL_SERVER_ERROR, "db_error", e.to_string()),
    };
    let Some((key_id, is_active, expires_at)) = row else {
        if let Some(expected_pass) = dashboard_password() {
            if !login_attempts_left(peer) {
                return login_throttled();
            }
            if password_matches_blocking(key, &expected_pass).await {
                note_login_accepted(peer);
                note_token_accepted(peer, &method, &path);
                store::logs::audit(
                    store::logs::SecurityEvent::new(
                        store::logs::SEV_NOTICE,
                        store::logs::CAT_ACCESS,
                        "login_succeeded",
                        store::logs::OUT_ALLOW,
                        "Dashboard operator signed in",
                    )
                    .client(ip.clone(), None)
                    .request(&method, &path)
                    .detail("user_agent", json!(ua)),
                );
                let session_token = match create_session_token(&pool, ip, ua, "admin", None).await {
                    Ok(t) => t,
                    Err(e) => {
                        return error_owned(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "session_create_failed",
                            e.to_string(),
                        );
                    }
                };
                let Some(cookie) = dashboard_cookie(session_token, secure) else {
                    return error(
                        StatusCode::BAD_REQUEST,
                        "dashboard_token_not_cookie_safe",
                        "The session could not be stored in a cookie",
                    );
                };
                return (
                    StatusCode::OK,
                    [(header::SET_COOKIE, cookie)],
                    Json(json!({ "data": { "signed_in": true, "role": "admin" } })),
                )
                    .into_response();
            }
            note_login_failure(peer);
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_WARN,
                    store::logs::CAT_ACCESS,
                    "login_rejected",
                    store::logs::OUT_DENY,
                    "Dashboard login rejected: wrong password",
                )
                .client(ip.clone(), None)
                .request(&method, &path),
            );
        }
        engine::auth::note_keycheck_failure(peer);
        store::logs::audit(
            store::logs::SecurityEvent::new(
                store::logs::SEV_WARN,
                store::logs::CAT_ACCESS,
                "user_session_rejected",
                store::logs::OUT_DENY,
                "User sign-in rejected: no key matches that secret",
            )
            .client(ip.clone(), None)
            .request(&method, &path),
        );
        return error(
            StatusCode::UNAUTHORIZED,
            "user_session_rejected",
            "No key matches that secret.",
        );
    };
    if !is_active {
        engine::auth::note_keycheck_failure(peer);
        return error(
            StatusCode::UNAUTHORIZED,
            "user_session_rejected",
            "That key is inactive",
        );
    }
    if let Some(exp) = &expires_at
        && engine::auth::expiry_passed(exp)
    {
        engine::auth::note_keycheck_failure(peer);
        return error(
            StatusCode::UNAUTHORIZED,
            "user_session_rejected",
            "That key has expired",
        );
    }
    store::logs::audit(
        store::logs::SecurityEvent::new(
            store::logs::SEV_NOTICE,
            store::logs::CAT_ACCESS,
            "user_session_succeeded",
            store::logs::OUT_ALLOW,
            "User dashboard session created",
        )
        .client(ip.clone(), None)
        .request(&method, &path)
        .detail("key_id", json!(key_id)),
    );
    let session_token = match create_session_token(&pool, ip, ua, "user", Some(key_id)).await {
        Ok(t) => t,
        Err(e) => {
            return error_owned(
                StatusCode::INTERNAL_SERVER_ERROR,
                "session_create_failed",
                e.to_string(),
            );
        }
    };
    let Some(cookie) = dashboard_cookie(session_token, secure) else {
        return error(
            StatusCode::BAD_REQUEST,
            "dashboard_token_not_cookie_safe",
            "The session could not be stored in a cookie",
        );
    };
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({ "data": { "signed_in": true, "role": "user" } })),
    )
        .into_response()
}
pub async fn session_me(State(pool): State<SharedState>, req: Request) -> Response {
    let Some(token) = token_from_cookie(&req) else {
        return Json(json!({ "data": { "signed_in": false, "role": null } })).into_response();
    };
    match engine::auth::session_identity(&pool, &token).await {
        Ok(Some((role, key_id))) => Json(json!({
            "data": { "signed_in": true, "role": role, "key_id": key_id }
        }))
        .into_response(),
        _ => Json(json!({ "data": { "signed_in": false, "role": null } })).into_response(),
    }
}
