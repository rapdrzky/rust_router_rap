use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
const CSP: &str = "default-src 'self'; \
script-src 'self'; \
style-src 'self' 'unsafe-inline'; \
img-src 'self' data:; \
font-src 'self' data:; \
connect-src 'self'; \
media-src 'self' blob: data:; \
object-src 'none'; \
base-uri 'none'; \
form-action 'self'; \
frame-ancestors 'none'";
// Dev-only CSP: allows the injected inline live-reload client and the SSE hub
// on the adjacent port. Enabled by RAPROUTER_DEV_MODE=1; never set in prod.
static DEV_CSP: std::sync::LazyLock<Option<HeaderValue>> = std::sync::LazyLock::new(|| {
    let sse_port = std::env::var("RAPROUTER_DEV_SSE_PORT").unwrap_or_default();
    if std::env::var_os("RAPROUTER_DEV_MODE").is_none() || sse_port.is_empty() {
        return None;
    }
    let connect =
        format!("connect-src 'self' http://127.0.0.1:{sse_port} ws://127.0.0.1:{sse_port}");
    HeaderValue::from_str(
        &CSP.replace("script-src 'self'", "script-src 'self' 'unsafe-inline'")
            .replace("connect-src 'self'", &connect),
    )
    .ok()
});
fn csp_dashboard() -> HeaderValue {
    HeaderValue::from_static(CSP)
}
static LANDING_CSP: std::sync::LazyLock<HeaderValue> = std::sync::LazyLock::new(|| {
    let cfg = crate::infra::ads::load_from_env();
    if !cfg.any_enabled() {
        return HeaderValue::from_static(CSP);
    }
    HeaderValue::from_str(&build_csp(&cfg)).expect("ads CSP stays header-safe ASCII")
});
fn csp_landing() -> HeaderValue {
    LANDING_CSP.clone()
}
fn build_csp(cfg: &crate::infra::ads::AdsConfig) -> String {
    let mut script = String::new();
    let mut img = String::new();
    let mut connect = String::new();
    if cfg.google_enabled() {
        script.push_str(" https://www.googletagmanager.com");
        img.push_str(" https://www.googletagmanager.com");
        connect.push_str(" https://www.google-analytics.com https://region1.analytics.google.com");
        connect.push_str(" https://analytics.google.com");
    }
    if cfg.meta_enabled() {
        script.push_str(" https://connect.facebook.net");
        img.push_str(" https://www.facebook.com");
        connect.push_str(" https://www.facebook.com");
    }
    CSP.replace(
        "script-src 'self'",
        &format!("script-src 'self' 'unsafe-inline'{script}"),
    )
    .replace(
        "img-src 'self' data:",
        &format!("img-src 'self' data:{img}"),
    )
    .replace(
        "connect-src 'self'",
        &format!("connect-src 'self'{connect}"),
    )
}
const PERMISSIONS_POLICY: &str = "camera=(), microphone=(), geolocation=(), payment=(), usb=()";
fn peer_is_trusted_proxy(req: &Request) -> bool {
    req.extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .is_some_and(|peer| engine::is_trusted_proxy(&peer.0.ip()))
}
fn forwarded_proto(req: &Request) -> Option<&str> {
    if !peer_is_trusted_proxy(req) {
        return None;
    }
    req.headers()
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(',').next().unwrap_or("").trim())
}
/// Split a Host header into host and optional port, keeping bracketed IPv6
/// literals intact. Anything else (userinfo, paths, whitespace) is rejected.
fn split_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        let host_len = end + 2;
        let host = &authority[..host_len];
        let suffix = &authority[host_len..];
        if suffix.is_empty() {
            return Some((host, None));
        }
        let port = suffix.strip_prefix(':')?.parse().ok()?;
        return Some((host, Some(port)));
    }
    if authority.contains(['[', ']']) {
        return None;
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && !port.is_empty() => {
            Some((host, Some(port.parse().ok()?)))
        }
        Some(_) => None,
        None => Some((authority, None)),
    }
}
/// A Host value safe to echo into `Location`: a DNS name, IPv4 literal, or
/// bracketed IPv6 literal with an optional nonzero port.
pub fn host_header_is_valid(value: &str) -> bool {
    if value.is_empty()
        || value.len() > 512
        || !value.is_ascii()
        || value
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return false;
    }
    let Some((host, port)) = split_host_port(value) else {
        return false;
    };
    if port == Some(0) {
        return false;
    }
    if let Some(inner) = host.strip_prefix('[') {
        return inner
            .strip_suffix(']')
            .is_some_and(|addr| addr.parse::<std::net::Ipv6Addr>().is_ok());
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
pub async fn https_redirect(req: Request, next: Next) -> Response {
    let is_plain = forwarded_proto(&req)
        .map(|p| p.eq_ignore_ascii_case("http"))
        .unwrap_or(false);
    if !is_plain {
        return next.run(req).await;
    }
    let Some(host) = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
    else {
        return next.run(req).await;
    };
    if !host_header_is_valid(host) {
        return next.run(req).await;
    }
    let path = req.uri().path();
    let query = req
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let location = format!("https://{host}{path}{query}");
    match HeaderValue::from_str(&location) {
        Ok(loc) => (
            StatusCode::PERMANENT_REDIRECT,
            [(HeaderName::from_static("location"), loc)],
        )
            .into_response(),
        Err(_) => next.run(req).await,
    }
}
pub async fn security_headers(req: Request, next: Next) -> Response {
    let is_api = req.uri().path().starts_with("/api");
    let csp = DEV_CSP.clone().unwrap_or_else(|| {
        if req.uri().path() == "/" {
            csp_landing()
        } else {
            csp_dashboard()
        }
    });
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(
        HeaderName::from_static("strict-transport-security"),
        HeaderValue::from_static("max-age=31536000; includeSubDomains; preload"),
    );
    h.insert(HeaderName::from_static("content-security-policy"), csp);
    h.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    h.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static(PERMISSIONS_POLICY),
    );
    h.insert(
        HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    );
    if is_api {
        h.insert(
            HeaderName::from_static("cache-control"),
            HeaderValue::from_static("no-store"),
        );
    }
    res
}
pub fn request_is_https(req: &Request) -> bool {
    forwarded_proto(req)
        .map(|p| p.eq_ignore_ascii_case("https"))
        .unwrap_or(false)
}

#[derive(Clone, Debug)]
pub struct RequestId(pub String);

fn incoming_request_id(req: &Request) -> Option<String> {
    let value = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())?
        .trim();
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return None;
    }
    Some(value.to_string())
}

pub async fn request_id(mut req: Request, next: Next) -> Response {
    let id = incoming_request_id(&req).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    req.extensions_mut().insert(RequestId(id.clone()));
    let mut res = next.run(req).await;
    if let Ok(value) = HeaderValue::from_str(&id) {
        res.headers_mut()
            .insert(HeaderName::from_static("x-request-id"), value);
    }
    res
}

struct InFlight;
impl Drop for InFlight {
    fn drop(&mut self) {
        crate::infra::metrics::REQUESTS_IN_FLIGHT
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

pub async fn metrics(req: Request, next: Next) -> Response {
    use std::sync::atomic::Ordering;
    crate::infra::metrics::REQUESTS_IN_FLIGHT.fetch_add(1, Ordering::Relaxed);
    let _guard = InFlight;
    let start = std::time::Instant::now();
    let res = next.run(req).await;
    crate::infra::metrics::record(res.status().as_u16(), start.elapsed().as_millis() as u64);
    res
}

#[cfg(test)]
mod tests {
    use super::{host_header_is_valid, https_redirect, request_is_https, security_headers};
    use axum::Router;
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::{Request, StatusCode, header};
    use axum::routing::get;
    use std::net::SocketAddr;
    use tower::ServiceExt;

    fn request(peer: SocketAddr, headers: &[(&str, &str)], uri: &str) -> Request<Body> {
        let mut builder = Request::builder().uri(uri).extension(ConnectInfo(peer));
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        builder.body(Body::empty()).unwrap()
    }

    async fn redirect(req: Request<Body>) -> axum::response::Response {
        Router::new()
            .route("/path", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn(https_redirect))
            .oneshot(req)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn trusted_proxy_plain_request_redirects_with_valid_host() {
        let peer = SocketAddr::from(([127, 0, 0, 1], 51000));
        let res = redirect(request(
            peer,
            &[("x-forwarded-proto", "http"), ("host", "example.com:8443")],
            "/path?q=1",
        ))
        .await;
        assert_eq!(res.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(
            res.headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("https://example.com:8443/path?q=1")
        );
    }

    #[tokio::test]
    async fn hsts_is_sent_when_a_trusted_proxy_terminates_https() {
        let peer = SocketAddr::from(([127, 0, 0, 1], 51000));
        let req = request(
            peer,
            &[("x-forwarded-proto", "https"), ("host", "example.com")],
            "/path",
        );
        let res = Router::new()
            .route("/path", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn(https_redirect))
            .layer(axum::middleware::from_fn(security_headers))
            .oneshot(req)
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(!res.headers().contains_key(header::LOCATION));
        assert_eq!(
            res.headers()
                .get(header::STRICT_TRANSPORT_SECURITY)
                .and_then(|v| v.to_str().ok()),
            Some("max-age=31536000; includeSubDomains; preload")
        );
    }

    #[tokio::test]
    async fn forwarded_proto_from_untrusted_peer_is_ignored() {
        let peer: SocketAddr = "203.0.113.9:51000".parse().unwrap();
        let res = redirect(request(
            peer,
            &[("x-forwarded-proto", "http"), ("host", "example.com")],
            "/path",
        ))
        .await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(!res.headers().contains_key(header::LOCATION));
    }

    #[tokio::test]
    async fn invalid_host_is_never_echoed_into_location() {
        let peer = SocketAddr::from(([127, 0, 0, 1], 51000));
        for host in [
            "evil.com/path",
            "evil.com@internal",
            "bad host",
            "[::1",
            "example.com:99999",
            "example.com:",
            ".example.com",
            "example.com..",
        ] {
            let res = redirect(request(
                peer,
                &[("x-forwarded-proto", "http"), ("host", host)],
                "/path",
            ))
            .await;
            assert_eq!(
                res.status(),
                StatusCode::OK,
                "host {host:?} must be rejected"
            );
            assert!(!res.headers().contains_key(header::LOCATION));
        }
    }

    #[test]
    fn host_header_validation_accepts_plain_authorities_only() {
        for good in [
            "example.com",
            "example.com:443",
            "127.0.0.1:20128",
            "localhost",
            "[::1]:8080",
        ] {
            assert!(host_header_is_valid(good), "{good} must be accepted");
        }
        for bad in [
            "",
            "example.com/path",
            "user@example.com",
            "https://example.com",
            "example.com:0",
            "[::1]:",
        ] {
            assert!(!host_header_is_valid(bad), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn https_detection_trusts_forwarded_proto_only_from_trusted_peers() {
        let trusted = SocketAddr::from(([127, 0, 0, 1], 51000));
        assert!(request_is_https(&request(
            trusted,
            &[("x-forwarded-proto", "https")],
            "/"
        )));
        let untrusted: SocketAddr = "203.0.113.9:51000".parse().unwrap();
        assert!(!request_is_https(&request(
            untrusted,
            &[("x-forwarded-proto", "https")],
            "/"
        )));
        let no_peer = Request::builder()
            .uri("/")
            .header("x-forwarded-proto", "https")
            .body(Body::empty())
            .unwrap();
        assert!(!request_is_https(&no_peer));
    }
}
