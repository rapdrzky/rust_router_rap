use super::keys::{auto_prefix, hash_key, lookup_key, mark_cached_repaired};
use super::ratelimit::{token_attempts_left, token_is_valid};
use super::session::{
    DASHBOARD_COOKIE, allow_loopback_no_auth, dashboard_login_enabled, expiry_passed,
    remote_dashboard_allowed, session_scope, session_token_is_valid, user_path_allowed,
};
use crate::SharedState;
use crate::codes;
use axum::Json;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use sqlx::SqlitePool;
pub fn request_peer_ip(req: &Request) -> Option<std::net::IpAddr> {
    req.extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip())
}
pub fn effective_peer_ip(req: &Request) -> Option<std::net::IpAddr> {
    let peer = request_peer_ip(req)?;
    let sock = std::net::SocketAddr::new(peer, 0);
    crate::forwarded_client_ip(req.headers(), &sock)
        .and_then(|s| s.parse::<std::net::IpAddr>().ok())
        .or(Some(peer))
}
pub async fn dashboard_csrf_guard(
    State(pool): State<SharedState>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let self_proving = (method == axum::http::Method::POST
        && (path == "/session"
            || path == "/login"
            || path == "/keycheck"
            || path == "/user/session"
            || path == "/sync/apply"))
        || (method == axum::http::Method::GET
            && path.starts_with("/oauth/")
            && path.ends_with("/callback"));
    let state_changing = !matches!(
        method,
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    let header_credential = token_from_header(&req).is_some();
    if state_changing && !state_change_origin_allowed(req.headers(), header_credential) {
        return (
            StatusCode::FORBIDDEN,
            crate::errors::body(
                codes::DASHBOARD_CROSS_ORIGIN_BLOCKED,
                "cross-origin request blocked",
            ),
        )
            .into_response();
    }
    if self_proving {
        return next.run(req).await;
    }
    let peer = effective_peer_ip(&req);
    let tcp_peer = request_peer_ip(&req);
    let (cookie, header) = dashboard_credential_from(&req);
    if dashboard_login_enabled() {
        if !dashboard_credential_valid(&pool, cookie.clone(), header.clone()).await {
            if !token_attempts_left(peer) {
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({ "error": {
                        "code": codes::DASHBOARD_TOKEN_THROTTLED,
                        "message": "Too many dashboard sign-in attempts from this address; wait a few minutes"
                    } })),
                )
                    .into_response();
            }
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": {
                    "code": codes::DASHBOARD_LOGIN_REQUIRED,
                    "message": "Sign in to access the Rap Router dashboard"
                } })),
            )
                .into_response();
        }
    } else {
        let Some(tcp_ip) = tcp_peer else {
            // Without a peer address the loopback/remote opt-ins cannot be
            // evaluated; refuse instead of letting the request through.
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": {
                    "code": codes::DASHBOARD_CREDENTIAL_REQUIRED,
                    "message": "Sign in to access the Rap Router dashboard"
                } })),
            )
                .into_response();
        };
        let loopback_open = tcp_ip.is_loopback() && allow_loopback_no_auth();
        let remote_open = !tcp_ip.is_loopback() && remote_dashboard_allowed();
        if loopback_open
            && !local_host_allowed(
                req.headers()
                    .get(axum::http::header::HOST)
                    .and_then(|v| v.to_str().ok()),
            )
        {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": {
                    "code": codes::DASHBOARD_HOST_NOT_LOCAL,
                    "message": "The loopback dashboard only answers for a local Host header"
                } })),
            )
                .into_response();
        }
        if !loopback_open
            && !remote_open
            && !dashboard_credential_valid(&pool, cookie.clone(), header.clone()).await
        {
            if !token_attempts_left(peer) {
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({ "error": {
                        "code": codes::DASHBOARD_TOKEN_THROTTLED,
                        "message": "Too many dashboard token attempts from this address; wait a few minutes"
                    } })),
                )
                    .into_response();
            }
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": {
                    "code": codes::DASHBOARD_CREDENTIAL_REQUIRED,
                    "message": "Sign in to access the Rap Router dashboard (loopback and remote peers require a signed-in session unless explicitly opted out)"
                } })),
            )
                .into_response();
        }
    }
    for candidate in [cookie.as_deref(), header.as_deref()].into_iter().flatten() {
        if let Ok(Some((role, _))) = session_scope(&pool, candidate).await {
            if role == "user" && !user_path_allowed(&path) {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "error": {
                        "code": codes::USER_FORBIDDEN,
                        "message": "This dashboard surface is admin-only"
                    } })),
                )
                    .into_response();
            }
            break;
        }
    }
    if !state_changing {
        return next.run(req).await;
    }
    next.run(req).await
}
pub fn token_from_cookie(req: &Request) -> Option<String> {
    let prefix = format!("{}=", DASHBOARD_COOKIE);
    req.headers()
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| {
            c.split(';').find_map(|part| {
                let part = part.trim();
                part.strip_prefix(&prefix).map(|s| s.to_string())
            })
        })
}
pub fn token_from_cookie_header(headers: &axum::http::HeaderMap) -> Option<String> {
    let prefix = format!("{}=", DASHBOARD_COOKIE);
    headers
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| {
            c.split(';').find_map(|part| {
                let part = part.trim();
                part.strip_prefix(&prefix).map(str::to_string)
            })
        })
}
fn token_from_header(req: &Request) -> Option<String> {
    req.headers()
        .get("x-rap-token")
        .and_then(|v| v.to_str().ok())
        .map(|t| t.trim().to_string())
}
fn dashboard_credential_from(req: &Request) -> (Option<String>, Option<String>) {
    (token_from_cookie(req), token_from_header(req))
}
async fn dashboard_credential_valid(
    pool: &SqlitePool,
    cookie: Option<String>,
    header: Option<String>,
) -> bool {
    match (&cookie, &header) {
        (Some(c), _) => session_token_is_valid(pool, c).await.unwrap_or(false),
        (None, Some(h)) => {
            session_token_is_valid(pool, h).await.unwrap_or(false) || token_is_valid(h)
        }
        (None, None) => false,
    }
}
fn request_api_key(req: &Request) -> Option<String> {
    if let Some(value) = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let value = value.trim();
        // The auth scheme is case-insensitive (RFC 9110). Splitting once also
        // accepts extra spaces after the scheme because the token is trimmed.
        if let Some((scheme, token)) = value.split_once(' ')
            && scheme.eq_ignore_ascii_case("bearer")
        {
            let token = token.trim();
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
    }
    req.headers()
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}
pub async fn auth_middleware(
    State(pool): State<SharedState>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(token) = request_api_key(&req) else {
        return (
            StatusCode::UNAUTHORIZED,
            crate::errors::body("key_token_missing", "missing bearer token or x-api-key"),
        )
            .into_response();
    };
    let hash = hash_key(&token);
    let Ok(Some(info)) = lookup_key(&pool, &hash).await else {
        return (
            StatusCode::UNAUTHORIZED,
            crate::errors::body("key_invalid", "invalid api key"),
        )
            .into_response();
    };
    if let Some(exp) = &info.expires_at
        && expiry_passed(exp)
    {
        return (
            StatusCode::UNAUTHORIZED,
            crate::errors::body("key_expired", "api key expired"),
        )
            .into_response();
    }
    let current = auto_prefix(&token);
    let prefix_stale = match info.key_prefix.as_deref() {
        Some(p) => p != current,
        None => true,
    };
    if (!info.sealed || prefix_stale) && super::keys::key_repair_pending(&hash).await {
        let _ = sqlx::query(
            "UPDATE api_keys SET key_sealed = COALESCE(key_sealed, ?), key_prefix = ? WHERE id = ?",
        )
        .bind(crypto::secrets::seal_in("api_keys.key_sealed", &token).ok())
        .bind(&current)
        .bind(&info.id)
        .execute(&*pool)
        .await;
        mark_cached_repaired(&hash, &current).await;
    }
    req.extensions_mut().insert(info);
    next.run(req).await
}
fn split_authority(authority: &str) -> Option<(&str, Option<u16>)> {
    let authority = authority.trim();
    if authority.is_empty() {
        return None;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &authority[..end + 2];
        let tail = &rest[end + 1..];
        if tail.is_empty() {
            return Some((host, None));
        }
        let port = tail.strip_prefix(':')?.parse().ok()?;
        return Some((host, Some(port)));
    }
    match authority.split_once(':') {
        Some((host, port)) if !host.is_empty() => {
            let port = port.parse().ok()?;
            Some((host, Some(port)))
        }
        Some(_) => None,
        None => Some((authority, None)),
    }
}
fn origin_host_allowed(host: &str) -> bool {
    if let Some(inner) = host.strip_prefix('[') {
        return match inner.strip_suffix(']') {
            Some(addr) => addr.parse::<std::net::Ipv6Addr>().is_ok(),
            None => false,
        };
    }
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}
fn origin_is_self(origin: &str, host_header: Option<&str>) -> bool {
    let (scheme, authority) = match origin.split_once("://") {
        Some(parts) => parts,
        None => return false,
    };
    if authority.contains(['/', '?', '#']) {
        return false;
    }
    let Some((origin_host, origin_port)) = split_authority(authority) else {
        return false;
    };
    if !origin_host_allowed(origin_host) {
        return false;
    }
    let Some(host_header) = host_header else {
        return false;
    };
    let Some((host_name, host_port)) = split_authority(host_header) else {
        return false;
    };
    if !origin_host.eq_ignore_ascii_case(host_name) {
        return false;
    }
    let origin_port_num = origin_port;
    let host_port_num = host_port;
    match (origin_port_num, host_port_num) {
        (Some(o), Some(h)) => o == h,
        (Some(o), None) => o == (if scheme == "https" { 443 } else { 80 }),
        (None, Some(h)) => h == (if scheme == "https" { 443 } else { 80 }),
        (None, None) => true,
    }
}
fn same_origin_request(headers: &axum::http::HeaderMap) -> bool {
    if let Some(origin) = headers.get(axum::http::header::ORIGIN) {
        let origin = origin.to_str().unwrap_or("");
        let host = headers
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok());
        return origin_is_self(origin, host);
    }
    match headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        Some(site) => {
            !(site.eq_ignore_ascii_case("cross-site") || site.eq_ignore_ascii_case("same-site"))
        }
        // Browsers always send `Origin` or `Sec-Fetch-Site` on state-changing
        // requests. A request carrying neither came from a non-browser client
        // or a header-stripping proxy, so it cannot be assumed same-origin.
        None => false,
    }
}

/// Origin policy for state-changing dashboard requests. Absent `Origin` and
/// `Sec-Fetch-Site` headers are tolerated only when the caller proved itself
/// with the explicit `x-rap-token` header instead of a cookie: a stolen
/// `rap_dash` cookie replayed by a non-browser client must not mutate state.
fn state_change_origin_allowed(headers: &axum::http::HeaderMap, header_credential: bool) -> bool {
    if same_origin_request(headers) {
        return true;
    }
    header_credential
        && !headers.contains_key(axum::http::header::ORIGIN)
        && !headers.contains_key("sec-fetch-site")
}

/// Host header allowed to use the credential-less loopback dashboard. Pinning
/// this to local names closes DNS rebinding: a page at `evil.com` rebound to
/// `127.0.0.1` still sends `Host: evil.com`, which no longer authorizes.
fn local_host_allowed(host_header: Option<&str>) -> bool {
    let Some(host_header) = host_header else {
        // Non-browser clients omit Host; a browser page always sends one, so
        // this does not reopen the rebinding case.
        return true;
    };
    let Some((host, _)) = split_authority(host_header) else {
        return false;
    };
    if let Ok(extra) = std::env::var("RAPROUTER_DASHBOARD_HOSTS")
        && extra.split(',').any(|entry| {
            let entry = entry.trim();
            !entry.is_empty() && entry.eq_ignore_ascii_case(host)
        })
    {
        return true;
    }
    host.eq_ignore_ascii_case("localhost")
        || host == "127.0.0.1"
        || host == "[::1]"
        || host == "[::ffff:127.0.0.1]"
}

#[cfg(test)]
mod tests {
    use super::{request_api_key, same_origin_request, state_change_origin_allowed};
    use axum::body::Body;
    use axum::extract::Request;
    fn headers(pairs: &[(&str, &str)]) -> axum::http::HeaderMap {
        let mut map = axum::http::HeaderMap::new();
        for (name, value) in pairs {
            map.insert(
                axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
        }
        map
    }
    #[test]
    fn same_origin_state_change_passes_with_matching_origin() {
        let map = headers(&[
            ("origin", "http://raprouter.test"),
            ("host", "raprouter.test"),
            ("cookie", "rap_dash=session"),
        ]);
        assert!(same_origin_request(&map));
        assert!(state_change_origin_allowed(&map, false));
    }
    #[test]
    fn cookie_without_origin_signal_cannot_mutate() {
        let map = headers(&[("host", "raprouter.test"), ("cookie", "rap_dash=stolen")]);
        assert!(!same_origin_request(&map));
        assert!(!state_change_origin_allowed(&map, false));
    }
    #[test]
    fn explicit_header_credential_without_origin_signal_can_mutate() {
        let map = headers(&[("host", "raprouter.test"), ("x-rap-token", "tok")]);
        assert!(!same_origin_request(&map));
        assert!(state_change_origin_allowed(&map, true));
    }
    #[test]
    fn cross_site_fetch_metadata_blocks_even_header_credentials() {
        let map = headers(&[
            ("host", "raprouter.test"),
            ("x-rap-token", "tok"),
            ("sec-fetch-site", "cross-site"),
        ]);
        assert!(!same_origin_request(&map));
        assert!(!state_change_origin_allowed(&map, true));
    }
    fn request(headers: &[(&str, &str)]) -> Request {
        let mut builder = Request::builder();
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        builder.body(Body::empty()).unwrap()
    }
    #[test]
    fn accepts_bearer_and_anthropic_headers() {
        assert_eq!(
            request_api_key(&request(&[("authorization", "Bearer key-a")])).as_deref(),
            Some("key-a")
        );
        assert_eq!(
            request_api_key(&request(&[("authorization", "bearer key-b")])).as_deref(),
            Some("key-b")
        );
        assert_eq!(
            request_api_key(&request(&[("authorization", "BEARER key-b2")])).as_deref(),
            Some("key-b2"),
            "the auth scheme is case-insensitive"
        );
        assert_eq!(
            request_api_key(&request(&[("authorization", "Bearer   key-b3")])).as_deref(),
            Some("key-b3"),
            "extra spaces after the scheme are accepted"
        );
        assert_eq!(
            request_api_key(&request(&[("x-api-key", "key-c")])).as_deref(),
            Some("key-c")
        );
    }
    #[test]
    fn rejects_missing_or_empty_credentials() {
        assert!(request_api_key(&request(&[])).is_none());
        assert!(request_api_key(&request(&[("x-api-key", "   ")])).is_none());
        assert!(request_api_key(&request(&[("authorization", "Basic abc")])).is_none());
    }
}
