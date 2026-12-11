use super::common::*;
use crate::transport::api::{ProxyUpdate, delete_proxy, update_proxy};
use axum::extract::Json;
use axum::http::StatusCode;
use engine::SharedState;
use providers::router::RoutingEngine;
use serde_json::Value;
use std::sync::Arc;
#[tokio::test]
async fn test_proxy_mutations_refresh_routing_cache() {
    let pool = test_db("proxy-cache-refresh").await;
    sqlx::query(
        "INSERT INTO proxies (id, name, url, is_active, created_at) \
         VALUES ('1', 'px', 'http://127.0.0.1:9', 1, '2026-01-01 00:00:00')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, priority_weight, proxy_id) \
         VALUES ('1', 'p', 'mock', 'k', 1, '1')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let cfg = provider_cfg();
    assert_eq!(
        engine.egress_proxy_for(&cfg).await.map(|p| p.url),
        Some("http://127.0.0.1:9".to_string()),
        "seeded proxy must be in the cache"
    );
    let (status, _) = response_parts(update_proxy(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path("1".to_string()),
        Json(ProxyUpdate {
            name: None,
            url: Some("socks5://127.0.0.1:1080".into()),
            is_active: None,
            relay_token: None,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        engine.egress_proxy_for(&cfg).await.map(|p| p.url),
        Some("socks5://127.0.0.1:1080".to_string()),
        "a proxy edit must reach the routing cache without a manual refresh"
    );
    let (status, _) = response_parts(delete_proxy(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path("1".to_string()),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        engine.egress_proxy_for(&cfg).await.is_none(),
        "a deleted proxy must leave the routing cache"
    );
    let released: Option<String> =
        sqlx::query_scalar("SELECT proxy_id FROM providers WHERE id = '1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(released, None, "the assigned provider falls back to direct");
}
#[tokio::test]
async fn test_proxy_route_surface() {
    let _guard = super::ENV_LOCK.lock().await;
    let pool = test_db("proxy-routes").await;
    sqlx::query(
        "INSERT INTO proxies (id, name, url, is_active, created_at) \
         VALUES ('1', 'px', 'http://127.0.0.1:9', 1, '2026-01-01 00:00:00')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, priority_weight) \
         VALUES ('1', 'p', 'mock', 'k', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(shared.clone(), app_state(&shared, engine));
    let (status, body) = call_route(&app, "GET", "/proxies", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"][0]["name"], "px");
    let (status, body) = call_route(&app, "PUT", "/proxies/1", Some(r#"{"name":"renamed"}"#)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "PUT /proxies/:id must be mounted: {body}"
    );
    assert_eq!(body["updated"], true);
    let (status, _) = call_route(&app, "POST", "/proxies/1", Some("{}")).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    let (status, _) = call_route(&app, "PATCH", "/proxies/1", Some("{}")).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    let (status, body) = call_route(
        &app,
        "POST",
        "/proxies/assign",
        Some(r#"{"provider_ids":["1"],"proxy_id":"1"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["assigned"][0], "1");
    let (status, body) = call_route(&app, "DELETE", "/proxies/1", None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "DELETE /proxies/:id must be mounted"
    );
    assert_eq!(body["deleted"], true);
    let (status, body) = call_route(&app, "DELETE", "/proxies/1", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_error(&body);
}
#[tokio::test]
async fn bulk_delete_accepts_string_ids() {
    let _guard = super::ENV_LOCK.lock().await;
    let pool = test_db("proxy-bulk-delete").await;
    for name in ["px-a", "px-b"] {
        sqlx::query(
            "INSERT INTO proxies (id, name, url, is_active, created_at) \
             VALUES (?, ?, 'http://127.0.0.1:9', 1, '2026-01-01 00:00:00')",
        )
        .bind(name)
        .bind(name)
        .execute(&pool)
        .await
        .unwrap();
    }
    let shared: SharedState = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(shared.clone(), app_state(&shared, engine));
    let (status, body) = call_route(
        &app,
        "POST",
        "/proxies/bulk_delete",
        Some(r#"{"ids":["px-a' OR 1=1 --"]}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["deleted"], 0,
        "request ids must be bound, never spliced into SQL"
    );
    let (status, body) = call_route(
        &app,
        "POST",
        "/proxies/bulk_delete",
        Some(r#"{"all":true}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["deleted"], 2);
}
#[tokio::test]
async fn dashboard_access_needs_loopback_optin_or_token() {
    use tower::util::ServiceExt;
    const TOKEN: &str = "smoke-token-0123456789abcdef";
    let _guard = super::ENV_LOCK.lock().await;
    engine::auth::set_test_loopback_no_auth(false);
    let pool = test_db("dashboard-peer").await;
    let shared: SharedState = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(shared.clone(), app_state(&shared, engine));
    async fn send(
        app: &axum::Router<()>,
        method: &str,
        uri: &str,
        ip: [u8; 4],
        token: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut builder = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            // Same-origin metadata a browser always attaches; without it the
            // CSRF guard rejects state-changing calls before auth runs.
            .header("sec-fetch-site", "same-origin")
            .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                ip, 5555,
            ))));
        if let Some(token) = token {
            builder = builder.header("x-rap-token", token);
        }
        let resp = app
            .clone()
            .oneshot(builder.body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
    const LOCAL: [u8; 4] = [127, 0, 0, 1];
    const REMOTE: [u8; 4] = [203, 0, 113, 7];
    let (status, _) = send(&app, "GET", "/providers", LOCAL, None).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "loopback is gated by default"
    );
    let (status, _) = send(&app, "POST", "/keys", LOCAL, None).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "loopback writes are gated too"
    );
    engine::auth::set_test_loopback_no_auth(true);
    let (status, _) = send(&app, "GET", "/providers", LOCAL, None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the operator on the box reads with loopback opt-in"
    );
    let (status, _) = send(&app, "POST", "/keys", LOCAL, None).await;
    assert_ne!(
        status,
        StatusCode::FORBIDDEN,
        "the operator on the box writes with loopback opt-in"
    );
    engine::auth::set_test_loopback_no_auth(false);
    let (status, body) = send(&app, "GET", "/providers", REMOTE, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "dashboard_credential_required");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("signed-in session"),
        "the refusal must mention the required session: {body}"
    );
    let (status, _) = send(&app, "POST", "/keys", REMOTE, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "writes are refused too");
    let (status, _) = send(&app, "GET", "/providers", REMOTE, Some(TOKEN)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    engine::auth::set_test_dashboard_token(Some(TOKEN.into()));
    let (status, _) = send(&app, "GET", "/providers", REMOTE, Some(TOKEN)).await;
    assert_eq!(status, StatusCode::OK, "the token opens reads");
    let (status, _) = send(&app, "POST", "/keys", REMOTE, Some(TOKEN)).await;
    assert_ne!(status, StatusCode::FORBIDDEN, "the token opens writes");
    let (status, _) = send(
        &app,
        "GET",
        &format!("/providers?token={TOKEN}"),
        REMOTE,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "?token= must be refused (RR-08)"
    );
    let (status, _) = send(&app, "GET", "/providers", REMOTE, Some("wrong-token")).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a wrong token is not a token"
    );
    engine::auth::set_test_dashboard_token(None);
    engine::auth::set_test_loopback_no_auth(true);
}
#[tokio::test]
async fn dashboard_session_exchanges_the_token_for_a_cookie() {
    use tower::util::ServiceExt;
    const TOKEN: &str = "smoke-token-0123456789abcdef";
    const REMOTE: [u8; 4] = [198, 51, 100, 9];
    let _guard = super::ENV_LOCK.lock().await;
    let pool = test_db("dashboard-session").await;
    let shared: SharedState = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(shared.clone(), app_state(&shared, engine));
    async fn post_session(
        app: &axum::Router<()>,
        ip: [u8; 4],
        body: String,
    ) -> (StatusCode, Option<String>) {
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/session")
            .header("content-type", "application/json")
            .header("sec-fetch-site", "same-origin")
            .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                ip, 6666,
            ))))
            .body(axum::body::Body::from(body))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let cookie = resp
            .headers()
            .get(axum::http::header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.to_string());
        (status, cookie)
    }
    async fn get_with_cookie(app: &axum::Router<()>, ip: [u8; 4], cookie: &str) -> StatusCode {
        let req = axum::http::Request::builder()
            .method("GET")
            .uri("/providers")
            .header(axum::http::header::COOKIE, cookie)
            .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                ip, 6666,
            ))))
            .body(axum::body::Body::empty())
            .unwrap();
        app.clone().oneshot(req).await.unwrap().status()
    }
    engine::auth::set_test_dashboard_token(Some(TOKEN.into()));
    let (status, cookie) = post_session(&app, REMOTE, r#"{"token":"wrong"}"#.to_string()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        cookie.is_none(),
        "a rejected exchange must not set a cookie"
    );
    let (status, cookie) = post_session(&app, REMOTE, format!(r#"{{"token":"{TOKEN}"}}"#)).await;
    assert_eq!(status, StatusCode::OK, "the exchange must be reachable");
    let cookie = cookie.expect("the exchange must set a cookie");
    let session_token = cookie
        .split(';')
        .next()
        .and_then(|c| c.strip_prefix("rap_dash="))
        .expect("cookie carries the session token")
        .to_string();
    assert!(
        cookie.contains("HttpOnly"),
        "page script must not read it: {cookie}"
    );
    assert!(cookie.contains("SameSite=Strict"), "{cookie}");
    assert_ne!(
        session_token, TOKEN,
        "the cookie is a session, not the static token"
    );
    let only_cookie = format!("rap_dash={session_token}");
    assert_eq!(
        get_with_cookie(&app, REMOTE, &only_cookie).await,
        StatusCode::OK
    );
    assert_eq!(
        get_with_cookie(&app, REMOTE, "rap_dash=not-the-token").await,
        StatusCode::FORBIDDEN
    );
    let mut throttled = false;
    for _ in 0..engine::auth::TOKEN_MAX_FAILURES + 2 {
        let (status, cookie) = post_session(&app, REMOTE, r#"{"token":"nope"}"#.to_string()).await;
        assert!(cookie.is_none(), "a refused exchange must not set a cookie");
        if status == StatusCode::TOO_MANY_REQUESTS {
            throttled = true;
            break;
        }
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    assert!(
        throttled,
        "the failure budget must eventually close the door"
    );
    let (status, cookie) = post_session(&app, REMOTE, format!(r#"{{"token":"{TOKEN}"}}"#)).await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "the budget must close the door"
    );
    assert!(cookie.is_none());
    assert_eq!(
        get_with_cookie(&app, REMOTE, &only_cookie).await,
        StatusCode::OK
    );
    engine::auth::set_test_dashboard_token(None);
}
#[tokio::test]
async fn test_relay_route_surface() {
    let _guard = super::ENV_LOCK.lock().await;
    let pool = test_db("relay-routes").await;
    let shared: SharedState = Arc::new(pool);
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(shared.clone(), app_state(&shared, engine));
    for kind in ["vercel", "cloudflare", "deno"] {
        let (status, body) = call_route(
            &app,
            "GET",
            &format!("/proxies/relay-code?kind={kind}"),
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{kind} must serve relay code: {body}"
        );
        let code = body["code"].as_str().unwrap_or("");
        assert!(
            code.contains("x-relay-target"),
            "{kind} code must read x-relay-target"
        );
        assert!(
            code.contains("x-relay-path"),
            "{kind} code must read x-relay-path"
        );
        assert!(body["filename"].is_string());
        assert!(body["hint"].is_string());
    }
    let (status, body) = call_route(&app, "GET", "/proxies/relay-code?kind=netlify", None).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "an unknown platform must be refused"
    );
    assert_error(&body);
    let (status, body) = call_route(
        &app,
        "POST",
        "/proxies",
        Some(
            r#"{"name":"relay-cf","url":"https://relay.example.workers.dev","kind":"cloudflare","relay_token":"shared-secret"}"#,
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "relay register must succeed: {body}"
    );
    let id = body["id"].as_str().unwrap().to_string();
    let (_, body) = call_route(&app, "GET", "/proxies", None).await;
    assert_eq!(body["data"][0]["kind"], "cloudflare");
    assert!(
        body["data"][0].get("relay_token").is_none()
            && body["data"][0].get("relay_token_sealed").is_none(),
        "proxy listing must never return the relay shared token: {body}"
    );
    let sealed: Option<String> =
        sqlx::query_scalar("SELECT relay_token_sealed FROM proxies WHERE id = ?")
            .bind(&id)
            .fetch_one(&*shared)
            .await
            .unwrap();
    let sealed = sealed.expect("relay registration must store the shared token");
    assert_ne!(sealed, "shared-secret", "relay token must not be plaintext");
    assert!(
        sealed.starts_with("enc:v"),
        "relay token must be encrypted at rest: {sealed}"
    );
    let (status, body) = call_route(
        &app,
        "POST",
        "/proxies",
        Some(r#"{"name":"relay-bad","url":"http://relay.example.com","kind":"deno"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a relay url must be https");
    assert!(error_text(&body).contains("https"));
    let (status, body) = call_route(
        &app,
        "POST",
        "/proxies",
        Some(
            r#"{"name":"relay-no-token","url":"https://relay2.example.workers.dev","kind":"deno"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(error_text(&body).contains("relay shared token"));
    let (status, body) = call_route(
        &app,
        "PUT",
        &format!("/proxies/{id}"),
        Some(r#"{"name":"relay-cf-renamed","url":"https://relay.example.workers.dev","relay_token":"rotated-secret"}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "combined relay update failed: {body}"
    );
    let (name, sealed): (String, Option<String>) =
        sqlx::query_as("SELECT name, relay_token_sealed FROM proxies WHERE id = ?")
            .bind(&id)
            .fetch_one(&*shared)
            .await
            .unwrap();
    assert_eq!(name, "relay-cf-renamed");
    assert!(
        sealed
            .as_deref()
            .is_some_and(|s| s.starts_with("enc:v") && s != "rotated-secret"),
        "rotated relay token must stay encrypted"
    );
    let (status, body) = call_route(
        &app,
        "PUT",
        &format!("/proxies/{id}"),
        Some(r#"{"url":"http://127.0.0.1:9"}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a relay url edit must stay https"
    );
    assert!(error_text(&body).contains("https"));
    let (status, body) = call_route(
        &app,
        "POST",
        "/proxies/deploy",
        Some(r#"{"kind":"vercel","token":""}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(error_text(&body).contains("token"));
    let (status, body) = call_route(
        &app,
        "POST",
        "/proxies/deploy",
        Some(r#"{"kind":"cloudflare","token":"t","relay_token":"s"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(error_text(&body).contains("account id"));
    let (status, body) = call_route(
        &app,
        "POST",
        "/proxies/deploy",
        Some(r#"{"kind":"deno","token":"t","relay_token":"s"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(error_text(&body).contains("organization"));
}
#[tokio::test]
async fn test_model_enabled_route_surface() {
    let _guard = super::ENV_LOCK.lock().await;
    let pool = test_db("model-enabled-routes").await;
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, priority_weight) \
         VALUES (1, 'p', 'mock', 'k', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO provider_models (provider_id, model_id, is_valid) VALUES (1, 'basic', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(
        shared.clone(),
        app_state(&shared, engine.clone()),
    );
    assert!(
        engine.resolve("p/basic").await.is_ok(),
        "seeded model must resolve"
    );
    let (status, body) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1/enabled",
        Some(r#"{"model_id":"basic","enabled":false}"#),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "PUT /catalog/provider/:id/enabled must be mounted: {body}"
    );
    assert_eq!(body["enabled"], false);
    assert!(
        engine.resolve("p/basic").await.is_err(),
        "a disabled model must leave the routing cache without a manual refresh"
    );
    let (status, _) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1/enabled",
        Some(r#"{"model_id":"basic","enabled":true}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        engine.resolve("p/basic").await.is_ok(),
        "re-enabling must restore routing"
    );
    let (status, body) = call_route(
        &app,
        "PUT",
        "/catalog/provider/1/enabled",
        Some(r#"{"model_id":"nope","enabled":false}"#),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_error(&body);
}
#[tokio::test]
async fn test_failure_auto_disables_only_on_definitive_errors() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                let n = tokio::io::AsyncReadExt::read(&mut sock, &mut buf)
                    .await
                    .unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let (status, body) = if req.contains("busy") {
                    (429, r#"{"error":{"message":"rate limited"}}"#.to_string())
                } else {
                    (
                        404,
                        r#"{"error":{"message":"model not found"}}"#.to_string(),
                    )
                };
                let resp = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            });
        }
    });
    let pool = test_db("auto-disable").await;
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key, priority_weight, base_url) \
         VALUES (1, 'u', 'openai', 'k', 1, ?)",
    )
    .bind(format!("http://127.0.0.1:{port}"))
    .execute(&pool)
    .await
    .unwrap();
    let dead_id = engine::domain::ids::new_id();
    sqlx::query(
        "INSERT INTO provider_models (id, provider_id, model_id, is_valid) VALUES (?, 1, 'dead', 1)",
    )
    .bind(&dead_id)
    .execute(&pool)
    .await
    .unwrap();
    let busy_id = engine::domain::ids::new_id();
    sqlx::query(
        "INSERT INTO provider_models (id, provider_id, model_id, is_valid) VALUES (?, 1, 'busy', 1)",
    )
    .bind(&busy_id)
    .execute(&pool)
    .await
    .unwrap();
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let (status, body) = response_parts(crate::transport::api::test_provider_model(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path(("1".to_string(), "dead".to_string())),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["auto_disabled"], true,
        "a 404 must auto-disable: {body}"
    );
    assert!(
        engine.resolve("u/dead").await.is_err(),
        "auto-disable must reach the routing cache"
    );
    let enabled: bool = sqlx::query_scalar(
        "SELECT enabled FROM provider_models WHERE provider_id = 1 AND model_id = 'dead'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!enabled, "the row must be persisted as disabled");
    let (status, body) = response_parts(crate::transport::api::test_provider_model(
        axum::extract::State(app_state(&shared, engine.clone())),
        axum::extract::Path(("1".to_string(), "busy".to_string())),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["auto_disabled"], false,
        "a rate limit must not disable: {body}"
    );
    assert!(
        engine.resolve("u/busy").await.is_ok(),
        "a transient failure must leave the model routable"
    );
    let enabled: bool = sqlx::query_scalar(
        "SELECT enabled FROM provider_models WHERE provider_id = 1 AND model_id = 'busy'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(enabled, "a rate-limited model must stay enabled");
}
