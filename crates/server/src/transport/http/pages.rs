use crate::infra::ads;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use engine::SharedState;
use tower::ServiceExt as _;
pub const DASHBOARD_SLUGS: &[&str] = &[
    "overview",
    "providers",
    "fetching",
    "proxies",
    "prices",
    "api-keys",
    "prompt",
    "footer",
    "playground",
    "settings",
    "audit",
    "rapiariep",
];
pub const RETIRED_DASHBOARD_SLUGS: &[(&str, &str)] = &[
    ("ringkasan", "overview"),
    ("provider", "providers"),
    ("pengambilan", "fetching"),
    ("proxy", "proxies"),
    ("harga", "prices"),
    ("kunci-api", "api-keys"),
    ("pengaturan", "settings"),
    ("secretpi", "api-keys"),
    ("rapsis", "playground"),
    ("spoof", "providers"),
    ("secretrap", "api-keys"),
    ("raplay", "playground"),
];
pub async fn no_cache_mw(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let mut res = next.run(req).await;
    res.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    res
}
const IMMUTABLE_CACHE: &str = "public, max-age=31536000, immutable";
const NO_CACHE: &str = "no-cache";

/// Only Vite's content-hashed `/assets/` output is safe to cache forever.
/// Fixed names such as `/js/theme.js`, `/vendor/katex.min.css`, and the
/// favicon must revalidate so an upgrade reaches existing browsers.
fn cache_control_for(path: &str) -> &'static str {
    if path.starts_with("/assets/") {
        IMMUTABLE_CACHE
    } else {
        NO_CACHE
    }
}

/// `/api` and `/v1` are machine endpoints: an unmatched path there must keep
/// returning the JSON error envelope, never an HTML page.
fn is_api_path(path: &str) -> bool {
    matches!(path, "/api" | "/v1") || path.starts_with("/api/") || path.starts_with("/v1/")
}

pub async fn api_not_found() -> axum::response::Response {
    (
        axum::http::StatusCode::NOT_FOUND,
        axum::Json(serde_json::json!({
            "error": {
                "code": "not_found",
                "message": "The requested API route does not exist.",
                "type": "not_found_error",
            }
        })),
    )
        .into_response()
}

/// Last-resort markup for a deployment whose static directory predates
/// `404.html`; it keeps the response a real page instead of an empty body.
const FALLBACK_404_HTML: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<title>404 - Rap Router</title><style>body{margin:0;min-height:100dvh;display:grid;\
place-items:center;background:#0c0809;color:#f5ebe6;font-family:system-ui,sans-serif}\
main{text-align:center}h1{font-size:5rem;margin:0;color:#e0242e}\
p{margin:8px 0 20px}a{color:#f5ebe6;min-height:44px;display:inline-flex;\
align-items:center;padding:0 22px;border:1px solid #e0242e;border-radius:999px;\
text-decoration:none}</style></head><body><main><h1>404</h1>\
<p>This path does not exist.</p><a href=\"/\">Back to Home</a></main></body></html>";

pub async fn not_found_page() -> axum::response::Response {
    let body = match tokio::fs::read(crate::infra::paths::static_dir().join("404.html")).await {
        Ok(bytes) => bytes,
        Err(_) => FALLBACK_404_HTML.as_bytes().to_vec(),
    };
    (
        axum::http::StatusCode::NOT_FOUND,
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        body,
    )
        .into_response()
}

async fn not_found_for(path: &str) -> axum::response::Response {
    if is_api_path(path) {
        api_not_found().await
    } else {
        not_found_page().await
    }
}

/// Terminal fallback for every request no route claimed. Static files are
/// served straight from the build output; anything missing becomes a 404,
/// with HTML for pages and the JSON envelope for API paths. The status is
/// set explicitly here, so it is 404 even if the file service's own response
/// was a 200 (for example a directory index).
pub async fn serve_static_or_404(req: axum::extract::Request) -> axum::response::Response {
    let path = req.uri().path().to_string();
    if req.method() != axum::http::Method::GET && req.method() != axum::http::Method::HEAD {
        return not_found_for(&path).await;
    }
    let mut res = match tower_http::services::ServeDir::new(crate::infra::paths::static_dir())
        .oneshot(req)
        .await
    {
        Ok(res) => res.into_response(),
        Err(_) => return not_found_for(&path).await,
    };
    if res.status() == axum::http::StatusCode::NOT_FOUND {
        return not_found_for(&path).await;
    }
    // Same cache policy the static layer used to add.
    if res.status() == axum::http::StatusCode::OK
        && let Ok(header) = axum::http::HeaderValue::from_str(cache_control_for(&path))
    {
        res.headers_mut()
            .insert(axum::http::header::CACHE_CONTROL, header);
    }
    res
}
pub async fn serve_static_file(name: &str) -> axum::response::Response {
    match tokio::fs::read(crate::infra::paths::static_dir().join(name)).await {
        Ok(bytes) => (
            [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
            bytes,
        )
            .into_response(),
        Err(_) => axum::http::StatusCode::NOT_FOUND.into_response(),
    }
}
pub async fn serve_landing(
    State(_pool): State<SharedState>,
    _headers: HeaderMap,
) -> axum::response::Response {
    // The landing page is public: a signed-in session must still be able to
    // open or refresh it instead of being bounced to the dashboard. Sessions
    // are only checked where they matter, on the dashboard slugs themselves.
    match tokio::fs::read_to_string(crate::infra::paths::static_dir().join("landing.html")).await {
        Ok(html) => {
            let html = ads::inject_into(&html, &ads::load_from_env());
            (
                [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
                html,
            )
                .into_response()
        }
        Err(_) => axum::http::StatusCode::NOT_FOUND.into_response(),
    }
}
pub async fn redirect_to_landing() -> axum::response::Response {
    (
        axum::http::StatusCode::PERMANENT_REDIRECT,
        [(axum::http::header::LOCATION, "/")],
    )
        .into_response()
}
pub async fn serve_dashboard(
    State(pool): State<SharedState>,
    headers: HeaderMap,
) -> axum::response::Response {
    if dashboard_session_present(&pool, &headers).await {
        return serve_static_file("index.html").await;
    }
    // Point at the page that can actually mint a session: /signin only works
    // when password login is configured, otherwise the landing is correct.
    let target = if engine::auth::dashboard_login_enabled() {
        "/signin"
    } else {
        "/"
    };
    (
        axum::http::StatusCode::FOUND,
        [(axum::http::header::LOCATION, target)],
    )
        .into_response()
}
async fn dashboard_session_present(pool: &SharedState, headers: &HeaderMap) -> bool {
    let Some(token) = dashboard_cookie_token(headers) else {
        return false;
    };
    matches!(
        engine::auth::session_identity(pool, &token).await,
        Ok(Some(_))
    )
}
fn dashboard_cookie_token(headers: &HeaderMap) -> Option<String> {
    let prefix = format!("{}=", engine::auth::DASHBOARD_COOKIE);
    headers
        .get(axum::http::header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|part| part.trim().strip_prefix(&prefix).map(|s| s.to_string()))
}
pub async fn serve_user_dashboard() -> axum::response::Response {
    serve_static_file("user.html").await
}
pub async fn redirect_retired_slug(
    axum::extract::State(target): axum::extract::State<&'static str>,
) -> axum::response::Response {
    let location = axum::http::HeaderValue::from_str(&format!("/{target}"))
        .unwrap_or_else(|_| axum::http::HeaderValue::from_static("/overview"));
    (
        axum::http::StatusCode::PERMANENT_REDIRECT,
        [(axum::http::header::LOCATION, location)],
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_hashed_assets_are_immutable() {
        assert_eq!(
            cache_control_for("/assets/ui-CRgO1afT.js"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(cache_control_for("/js/theme.js"), "no-cache");
        assert_eq!(cache_control_for("/vendor/katex.min.css"), "no-cache");
        assert_eq!(cache_control_for("/favicon.ico"), "no-cache");
    }
}
