use crate::infra::ads;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use engine::SharedState;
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
pub async fn static_cache_mw(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let path = req.uri().path().to_string();
    let mut res = next.run(req).await;
    if res.status() != axum::http::StatusCode::OK {
        return res;
    }
    if let Ok(header) = axum::http::HeaderValue::from_str(cache_control_for(&path)) {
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
    // Point at the page that can actually mint a session: /login only works
    // when password login is configured, otherwise the landing is correct.
    let target = if engine::auth::dashboard_login_enabled() {
        "/login"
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
