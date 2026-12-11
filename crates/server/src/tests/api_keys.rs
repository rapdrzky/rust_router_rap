use super::common::*;
use crate::transport::api::{
    ApiKeyInput, create_api_key_handler, delete_api_key, list_api_keys, regenerate_api_key,
    reveal_api_key, set_bansos_public,
};
use axum::extract::Json;
use axum::http::StatusCode;
use engine::SharedState;
use std::sync::Arc;
#[tokio::test]
async fn test_create_api_key() {
    let pool = test_db("create-key").await;
    let shared: SharedState = Arc::new(pool);
    let input = Json(ApiKeyInput {
        name: "test-key".into(),
        daily_quota: None,
        expires_at: None,
        token_limit: None,
        rpm: None,
        concurrency: None,
        providers: vec![],
        models: vec![],
        secret_class: None,
    });
    let (status, payload) = response_parts(create_api_key_handler(
        axum::extract::State(shared),
        engine::PeerIp(Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
            127, 0, 0, 1,
        )))),
        input,
    ))
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(
        payload["data"].get("api_key").is_some(),
        "response must include api_key"
    );
    assert_eq!(payload["data"]["name"], "test-key");
}
#[tokio::test]
async fn test_list_api_keys() {
    let pool = test_db("list-keys").await;
    let shared: SharedState = Arc::new(pool.clone());
    for name in &["alpha", "beta"] {
        let input = Json(ApiKeyInput {
            name: name.to_string(),
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: vec![],
            models: vec![],
            secret_class: None,
        });
        let (s, _) = response_parts(create_api_key_handler(
            axum::extract::State(shared.clone()),
            engine::PeerIp(Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
                127, 0, 0, 1,
            )))),
            input,
        ))
        .await;
        assert_eq!(s, StatusCode::CREATED);
    }
    let (status, payload) = response_parts(list_api_keys(
        axum::extract::State(shared),
        axum::extract::Query(crate::transport::api::KeyPaginationParams {
            limit: None,
            offset: None,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    let data = &payload["data"];
    assert_eq!(
        data.as_array().unwrap().len(),
        2,
        "must list exactly 2 keys"
    );
    let names: Vec<&str> = data
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"alpha"));
    assert!(names.contains(&"beta"));
}
#[tokio::test]
async fn test_delete_api_key() {
    let pool = test_db("delete-key").await;
    let shared: SharedState = Arc::new(pool.clone());
    let input = Json(ApiKeyInput {
        name: "doomed".into(),
        daily_quota: None,
        expires_at: None,
        token_limit: None,
        rpm: None,
        concurrency: None,
        providers: vec![],
        models: vec![],
        secret_class: None,
    });
    let (create_status, _) = response_parts(create_api_key_handler(
        axum::extract::State(shared.clone()),
        engine::PeerIp(Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
            127, 0, 0, 1,
        )))),
        input,
    ))
    .await;
    assert_eq!(create_status, StatusCode::CREATED);
    let (_, list_payload) = response_parts(list_api_keys(
        axum::extract::State(shared.clone()),
        axum::extract::Query(crate::transport::api::KeyPaginationParams {
            limit: None,
            offset: None,
        }),
    ))
    .await;
    let key_id = list_payload["data"][0]["id"].as_str().unwrap().to_string();
    sqlx::query(
        "INSERT INTO response_cache (key, model, response_json, prompt_tokens, completion_tokens, key_id) \
         VALUES ('ck', 'm', '{}', 1, 1, ?)",
    )
    .bind(&key_id)
    .execute(&pool)
    .await
    .unwrap();
    let (del_status, del_payload) = response_parts(delete_api_key(
        axum::extract::State(shared.clone()),
        axum::extract::Path(key_id.clone()),
    ))
    .await;
    assert_eq!(del_status, StatusCode::OK);
    assert_eq!(del_payload["data"]["deleted"], true);
    let orphaned: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM response_cache WHERE key_id = ?")
        .bind(&key_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        orphaned, 0,
        "deleting the key must purge its cached responses"
    );
    let (del_status2, _) = response_parts(delete_api_key(
        axum::extract::State(shared),
        axum::extract::Path(key_id),
    ))
    .await;
    assert_eq!(del_status2, StatusCode::NOT_FOUND);
}
#[tokio::test]
async fn reveal_returns_the_issued_key() {
    let pool = test_db("reveal-key").await;
    let shared: SharedState = Arc::new(pool.clone());
    let (status, payload) = response_parts(create_api_key_handler(
        axum::extract::State(shared.clone()),
        engine::PeerIp(Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
            127, 0, 0, 1,
        )))),
        Json(ApiKeyInput {
            name: "revealable".into(),
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: vec![],
            models: vec![],
            secret_class: None,
        }),
    ))
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let issued = payload["data"]["api_key"].as_str().unwrap().to_string();
    let key_id: String = sqlx::query_scalar("SELECT id FROM api_keys WHERE name = 'revealable'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (rstatus, rpayload) = response_parts(reveal_api_key(
        axum::extract::State(shared),
        axum::extract::Path(key_id),
    ))
    .await;
    assert_eq!(rstatus, StatusCode::OK);
    assert_eq!(
        rpayload["data"]["api_key"].as_str(),
        Some(issued.as_str()),
        "reveal must return the key that was issued"
    );
}
#[tokio::test]
async fn reveal_reports_a_key_that_was_never_sealed() {
    let pool = test_db("reveal-unsealed").await;
    let shared: SharedState = Arc::new(pool.clone());
    let key_id = engine::domain::ids::new_id();
    sqlx::query(
        "INSERT INTO api_keys (id, key_hash, name, is_active, created_at, key_prefix) \
         VALUES (?, 'hash-x', 'legacy', 1, '2026-01-01 00:00:00', 'sk_rap_abc****wxyz')",
    )
    .bind(&key_id)
    .execute(&pool)
    .await
    .unwrap();
    let (status, payload) = response_parts(reveal_api_key(
        axum::extract::State(shared),
        axum::extract::Path(key_id),
    ))
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        payload["error"]["message"]
            .as_str()
            .unwrap()
            .contains("before reveal"),
        "the reason must name the cause: {}",
        payload["error"]
    );
    assert_eq!(
        payload["error"]["code"], "key_secret_unrecoverable",
        "the code must name the cause so the dashboard can offer recovery"
    );
}
#[tokio::test]
async fn regenerate_keeps_the_row_and_replaces_the_secret() {
    let pool = test_db("regenerate-key").await;
    let shared: SharedState = Arc::new(pool.clone());
    let key_id = engine::domain::ids::new_id();
    sqlx::query(
        "INSERT INTO api_keys (id, key_hash, name, is_active, created_at, daily_quota, key_prefix) \
         VALUES (?, 'hash-legacy', 'legacy', 1, '2026-01-01 00:00:00', 500, 'sk_rap_abc****wxyz')",
    )
    .bind(&key_id)
    .execute(&pool)
    .await
    .unwrap();
    let provider_id = engine::domain::ids::new_id();
    sqlx::query(
        "INSERT INTO providers (id, name, type, api_key) VALUES (?, 'scoped', 'openai', 'k')",
    )
    .bind(&provider_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO api_key_providers (key_id, provider_id) VALUES (?, ?)")
        .bind(&key_id)
        .bind(&provider_id)
        .execute(&pool)
        .await
        .unwrap();
    let (status, payload) = response_parts(regenerate_api_key(
        axum::extract::State(shared.clone()),
        engine::PeerIp(Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
            127, 0, 0, 1,
        )))),
        axum::extract::Path(key_id.clone()),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    let fresh = payload["data"]["api_key"].as_str().unwrap().to_string();
    assert!(
        fresh.starts_with(engine::auth::keys::CLASS_TOKEN_NORMAL),
        "a real credential, not a mask"
    );
    let (id, name, quota, prefix, hash): (String, String, Option<i64>, String, String) =
        sqlx::query_as(
            "SELECT id, name, daily_quota, key_prefix, key_hash FROM api_keys WHERE id = ?",
        )
        .bind(&key_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(id, key_id);
    assert_eq!(name, "legacy");
    assert_eq!(quota, Some(500));
    assert_eq!(
        hash,
        engine::auth::hash_key(&fresh),
        "the new secret is the credential"
    );
    assert_ne!(
        prefix, "sk_rap_abc****wxyz",
        "the displayed mask follows the new secret"
    );
    let providers: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM api_key_providers WHERE key_id = ?")
            .bind(&key_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(providers, 1, "scope survives the rotation");
    let (rstatus, rpayload) = response_parts(reveal_api_key(
        axum::extract::State(shared),
        axum::extract::Path(key_id),
    ))
    .await;
    assert_eq!(rstatus, StatusCode::OK);
    assert_eq!(rpayload["data"]["api_key"].as_str(), Some(fresh.as_str()));
}
#[tokio::test]
async fn issued_keys_carry_their_class_token_and_report_it() {
    let pool = test_db("key-prefixes").await;
    let shared: SharedState = Arc::new(pool.clone());
    let cases: [(&str, Option<&str>, &str); 2] = [
        ("plain", None, engine::auth::keys::CLASS_TOKEN_NORMAL),
        (
            "assisted",
            Some("bansos"),
            engine::auth::keys::CLASS_TOKEN_BANSOS,
        ),
    ];
    for (name, class, token) in cases {
        let (status, payload) = response_parts(create_api_key_handler(
            axum::extract::State(shared.clone()),
            engine::PeerIp(Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
                127, 0, 0, 1,
            )))),
            Json(ApiKeyInput {
                name: name.to_string(),
                daily_quota: None,
                expires_at: None,
                token_limit: None,
                rpm: None,
                concurrency: None,
                providers: vec![],
                models: vec![],
                secret_class: class.map(str::to_string),
            }),
        ))
        .await;
        assert_eq!(status, StatusCode::CREATED, "{name} must be created");
        let secret = payload["data"]["api_key"].as_str().unwrap();
        assert!(
            secret.starts_with(token),
            "{name} secret must start with {token}, got {secret}"
        );
        let prefix: String = sqlx::query_scalar("SELECT key_prefix FROM api_keys WHERE name = ?")
            .bind(name)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(
            prefix.starts_with(token) && prefix.ends_with("*********"),
            "{name} stored mask must keep the class token and hide the tail, got {prefix}"
        );
    }
    let (_, list) = response_parts(list_api_keys(
        axum::extract::State(shared),
        axum::extract::Query(crate::transport::api::KeyPaginationParams {
            limit: None,
            offset: None,
        }),
    ))
    .await;
    let rows = list["data"].as_array().unwrap();
    let class_of = |name: &str| {
        rows.iter().find(|row| row["name"] == name).unwrap()["secret_class"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(class_of("plain"), "live");
    assert_eq!(class_of("assisted"), "bansos");
}
#[tokio::test]
async fn an_authenticated_request_backfills_the_sealed_copy() {
    use tower::util::ServiceExt;
    let pool = test_db("reveal-backfill").await;
    let shared: SharedState = Arc::new(pool.clone());
    let raw = "sk_rap_legacy-still-in-use";
    let key_id = engine::domain::ids::new_id();
    sqlx::query(
        "INSERT INTO api_keys (id, key_hash, name, is_active, created_at, key_prefix) \
         VALUES (?, ?, 'in-use', 1, '2026-01-01 00:00:00', NULL)",
    )
    .bind(&key_id)
    .bind(engine::auth::hash_key(raw))
    .execute(&pool)
    .await
    .unwrap();
    engine::auth::invalidate().await;
    let app = axum::Router::new()
        .route("/probe", axum::routing::get(|| async { "ok" }))
        .layer(axum::middleware::from_fn_with_state(
            shared,
            engine::auth::auth_middleware,
        ));
    let req = axum::http::Request::builder()
        .uri("/probe")
        .header("authorization", format!("Bearer {raw}"))
        .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            5000,
        ))))
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        app.oneshot(req).await.unwrap().status(),
        StatusCode::OK,
        "the legacy key still authenticates"
    );
    let sealed: Option<String> =
        sqlx::query_scalar("SELECT key_sealed FROM api_keys WHERE name = 'in-use'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let sealed = sealed.expect("the first accepted request must persist the sealed copy");
    assert_eq!(
        crypto::secrets::open_in("api_keys.key_sealed", &sealed).unwrap(),
        raw,
        "the backfilled copy is the presented plaintext"
    );
}
#[tokio::test]
async fn an_authenticated_request_refreshes_a_stale_legacy_mask() {
    use tower::util::ServiceExt;
    let pool = test_db("refresh-stale-mask").await;
    let shared: SharedState = Arc::new(pool.clone());
    let raw = "sk_rap_live_a1b2c3d4e5f60718293a4b5c6d7e8f9";
    let key_id = engine::domain::ids::new_id();
    sqlx::query(
        "INSERT INTO api_keys (id, key_hash, name, is_active, created_at, key_prefix) \
         VALUES (?, ?, 'stale-mask', 1, '2026-01-01 00:00:00', 'sk_rap_l****432')",
    )
    .bind(&key_id)
    .bind(engine::auth::hash_key(raw))
    .execute(&pool)
    .await
    .unwrap();
    engine::auth::invalidate().await;
    let app = axum::Router::new()
        .route("/probe", axum::routing::get(|| async { "ok" }))
        .layer(axum::middleware::from_fn_with_state(
            shared,
            engine::auth::auth_middleware,
        ));
    let req = axum::http::Request::builder()
        .uri("/probe")
        .header("authorization", format!("Bearer {raw}"))
        .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            5000,
        ))))
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        app.oneshot(req).await.unwrap().status(),
        StatusCode::OK,
        "the stale key still authenticates"
    );
    let prefix: Option<String> =
        sqlx::query_scalar("SELECT key_prefix FROM api_keys WHERE name = 'stale-mask'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        prefix.as_deref(),
        Some("sk_rap_l*********"),
        "the stored mask must be refreshed to the class-coded form"
    );
}
#[tokio::test]
async fn list_never_carries_the_plaintext() {
    let pool = test_db("list-no-secret").await;
    let shared: SharedState = Arc::new(pool.clone());
    let (_, payload) = response_parts(create_api_key_handler(
        axum::extract::State(shared.clone()),
        engine::PeerIp(Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
            127, 0, 0, 1,
        )))),
        Json(ApiKeyInput {
            name: "listed".into(),
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: vec![],
            models: vec![],
            secret_class: None,
        }),
    ))
    .await;
    let issued = payload["data"]["api_key"].as_str().unwrap().to_string();
    let (_, list) = response_parts(list_api_keys(
        axum::extract::State(shared),
        axum::extract::Query(crate::transport::api::KeyPaginationParams {
            limit: None,
            offset: None,
        }),
    ))
    .await;
    let body = serde_json::to_string(&list).unwrap();
    assert!(
        !body.contains(&issued),
        "the list must not carry the plaintext key"
    );
    assert!(
        !body.contains("key_sealed"),
        "the list must not carry the sealed copy either"
    );
}
#[tokio::test]
async fn key_usage_summary_reports_the_real_numbers() {
    let pool = test_db("key-usage-summary").await;
    let shared: SharedState = Arc::new(pool.clone());
    let (_, payload) = response_parts(create_api_key_handler(
        axum::extract::State(shared.clone()),
        engine::PeerIp(Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
            127, 0, 0, 1,
        )))),
        Json(ApiKeyInput {
            name: "busy".into(),
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: vec![],
            models: vec![],
            secret_class: None,
        }),
    ))
    .await;
    let _issued = payload["data"]["api_key"].as_str().unwrap().to_string();
    let key_id: String = sqlx::query_scalar("SELECT id FROM api_keys WHERE name = 'busy'")
        .fetch_one(&pool)
        .await
        .unwrap();
    for (id, ts, pin, pout, cached, lat, status, ip) in [
        (
            "u1",
            "2026-10-21 03:10:00",
            1000i64,
            500i64,
            200i64,
            120i64,
            200i64,
            "10.0.0.5",
        ),
        (
            "u2",
            "2026-10-21 03:12:00",
            2000,
            900,
            400,
            300,
            500,
            "10.0.0.7",
        ),
        (
            "u3",
            "2026-10-21 03:15:00",
            500,
            100,
            50,
            80,
            200,
            "10.0.0.7",
        ),
    ] {
        sqlx::query(
            "INSERT INTO usage_logs (id, timestamp, model_requested, model_actual, provider_name, \
             prompt_tokens, completion_tokens, cached_tokens, latency_ms, status_code, key_id, client_ip) \
             VALUES (?, ?, 'gpt-4o', 'gpt-4o', 'openai', ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(ts)
        .bind(pin)
        .bind(pout)
        .bind(cached)
        .bind(lat)
        .bind(status)
        .bind(&key_id)
        .bind(ip)
        .execute(&pool)
        .await
        .unwrap();
    }
    let (_, list) = response_parts(list_api_keys(
        axum::extract::State(shared),
        axum::extract::Query(crate::transport::api::KeyPaginationParams {
            limit: None,
            offset: None,
        }),
    ))
    .await;
    let usage = &list["data"][0]["usage"];
    assert_eq!(usage["requests"], 3, "every request counts");
    assert_eq!(usage["input_tokens"], 3500);
    assert_eq!(usage["output_tokens"], 1500);
    assert_eq!(usage["cached_tokens"], 650);
    assert_eq!(usage["failed"], 1, "a 5xx is a failed request");
    assert_eq!(usage["avg_latency_ms"], 167, "mean of 120, 300 and 80");
    assert_eq!(usage["last_client_ip"], "10.0.0.7", "the newest call wins");
    assert!(
        usage["last_used"]
            .as_str()
            .unwrap()
            .starts_with("2026-10-21 03:15"),
        "last used is the newest row's timestamp: {:?}",
        usage["last_used"]
    );
}

#[tokio::test]
async fn only_an_active_bansos_key_can_be_put_on_the_bansos_page() {
    let pool = test_db("bansos-publish").await;
    let shared: SharedState = Arc::new(pool.clone());
    for (name, class, active) in [
        ("community", Some("bansos"), true),
        ("paused", Some("bansos"), false),
        ("private", None, true),
    ] {
        let (status, payload) = response_parts(create_api_key_handler(
            axum::extract::State(shared.clone()),
            engine::PeerIp(Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
                127, 0, 0, 1,
            )))),
            Json(ApiKeyInput {
                name: name.to_string(),
                daily_quota: None,
                expires_at: None,
                token_limit: None,
                rpm: None,
                concurrency: None,
                providers: vec![],
                models: vec![],
                secret_class: class.map(str::to_string),
            }),
        ))
        .await;
        assert_eq!(status, StatusCode::CREATED);
        if !active {
            sqlx::query("UPDATE api_keys SET is_active = 0 WHERE name = ?")
                .bind(name)
                .execute(&pool)
                .await
                .unwrap();
        }
        let _ = payload;
    }
    let id_of = |name: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT id FROM api_keys WHERE name = ?")
                .bind(name)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let publish = |id: String, value: bool| {
        let shared = shared.clone();
        async move {
            response_parts(set_bansos_public(
                axum::extract::State(shared),
                axum::extract::Path(id),
                axum::Json(crate::transport::api::BansosPublicInput {
                    bansos_public: value,
                }),
            ))
            .await
        }
    };

    let (status, body) = publish(id_of("private").await, true).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "key_not_bansos");

    let (status, body) = publish(id_of("paused").await, true).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "key_not_active");
    assert!(
        engine::auth::published_bansos_key_id(&shared)
            .await
            .is_none(),
        "a rejected request must not publish anything"
    );

    let community = id_of("community").await;
    let (status, body) = publish(community.clone(), true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["key"]["bansos_public"], true);
    assert_eq!(
        engine::auth::published_bansos_key_id(&shared)
            .await
            .as_deref(),
        Some(community.as_str())
    );

    let (_, list) = response_parts(list_api_keys(
        axum::extract::State(shared.clone()),
        axum::extract::Query(crate::transport::api::KeyPaginationParams {
            limit: None,
            offset: None,
        }),
    ))
    .await;
    let flagged: Vec<&str> = list["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["bansos_public"] == true)
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert_eq!(
        flagged,
        ["community"],
        "exactly the published key is flagged"
    );

    // Withdrawing a key that is not the published one leaves the slot alone.
    let (status, body) = publish(id_of("paused").await, false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["updated"], false);
    assert_eq!(
        engine::auth::published_bansos_key_id(&shared)
            .await
            .as_deref(),
        Some(community.as_str()),
        "withdrawing another key must keep the published one on the page"
    );

    let (status, body) = publish(community.clone(), false).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["updated"], true);
    assert!(
        engine::auth::published_bansos_key_id(&shared)
            .await
            .is_none(),
        "unpublishing withdraws the key"
    );

    let (status, body) = publish("missing".to_string(), true).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "key_not_found");
}

#[tokio::test]
async fn publishing_replaces_the_previous_bansos_key() {
    let pool = test_db("bansos-publish-replace").await;
    let shared: SharedState = Arc::new(pool.clone());
    let mut ids = Vec::new();
    for name in ["first", "second"] {
        let (status, _) = response_parts(create_api_key_handler(
            axum::extract::State(shared.clone()),
            engine::PeerIp(Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
                127, 0, 0, 1,
            )))),
            Json(ApiKeyInput {
                name: name.to_string(),
                daily_quota: None,
                expires_at: None,
                token_limit: None,
                rpm: None,
                concurrency: None,
                providers: vec![],
                models: vec![],
                secret_class: Some("bansos".to_string()),
            }),
        ))
        .await;
        assert_eq!(status, StatusCode::CREATED);
        ids.push(
            sqlx::query_scalar::<_, String>("SELECT id FROM api_keys WHERE name = ?")
                .bind(name)
                .fetch_one(&pool)
                .await
                .unwrap(),
        );
    }
    for id in &ids {
        let (status, _) = response_parts(set_bansos_public(
            axum::extract::State(shared.clone()),
            axum::extract::Path(id.clone()),
            axum::Json(crate::transport::api::BansosPublicInput {
                bansos_public: true,
            }),
        ))
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    assert_eq!(
        engine::auth::published_bansos_key_id(&shared)
            .await
            .as_deref(),
        Some(ids[1].as_str()),
        "the page holds one key; the latest choice wins"
    );
}

#[tokio::test]
async fn a_user_session_cannot_publish_a_bansos_key() {
    use tower::util::ServiceExt;
    let pool = test_db("bansos-publish-role").await;
    let shared: SharedState = Arc::new(pool.clone());
    let engine = Arc::new(providers::router::RoutingEngine::new(shared.clone()));
    engine.refresh_cache().await.unwrap();
    let app = crate::transport::http::dashboard_router(shared.clone(), app_state(&shared, engine));
    let token = engine::auth::create_session_token(&pool, None, None, "user", Some("k9".into()))
        .await
        .unwrap();
    let cookie = format!("{}={}", engine::auth::DASHBOARD_COOKIE, token);
    let _guard = crate::tests::ENV_LOCK.lock().await;
    let req = axum::http::Request::builder()
        .method("PUT")
        .uri("/keys/k9/bansos-public")
        .header("content-type", "application/json")
        .header("sec-fetch-site", "same-origin")
        .header(axum::http::header::COOKIE, cookie)
        .body(axum::body::Body::from("{\"bansos_public\":true}"))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(
        engine::auth::published_bansos_key_id(&shared)
            .await
            .is_none(),
        "the rejected call must not publish anything"
    );
}
