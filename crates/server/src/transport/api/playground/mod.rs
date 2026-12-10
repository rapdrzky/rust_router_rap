mod attachments;
mod folders;
mod media;
mod sessions;

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use engine::SharedState;
use engine::auth::KeyInfo;

/// API-key policy bound to the dashboard session of the calling playground
/// surface. `Ok(None)` means an operator (admin) session or a caller without
/// credentials; a `user` session whose key is gone, disabled, expired, or whose
/// session is no longer valid is an error, so playground callers fail closed
/// instead of running unpoliced against the operator's upstream credentials.
pub async fn key_policy_for(
    pool: &SharedState,
    headers: &axum::http::HeaderMap,
) -> Result<Option<KeyInfo>, Response> {
    let Some(token) = session_token(headers) else {
        return Ok(None);
    };
    let scope = match engine::auth::session_scope(pool, &token).await {
        Ok(scope) => scope,
        Err(e) => {
            return Err(crate::transport::api::internal_error(
                "playground session",
                e,
            ));
        }
    };
    let Some((role, key_id)) = scope else {
        return Err((
            StatusCode::FORBIDDEN,
            engine::errors::body(
                "session_invalid",
                "This session is no longer valid; sign in again",
            ),
        )
            .into_response());
    };
    if role != "user" {
        return Ok(None);
    }
    let Some(key_id) = key_id else {
        return Err((
            StatusCode::FORBIDDEN,
            engine::errors::body("key_missing", "This session has no API key bound"),
        )
            .into_response());
    };
    match engine::auth::key_info_by_id(pool, key_id).await {
        Ok(Some(info))
            if info
                .expires_at
                .as_deref()
                .is_some_and(engine::auth::session::expiry_passed) =>
        {
            Err((
                StatusCode::FORBIDDEN,
                engine::errors::body(
                    "key_revoked",
                    "This API key is disabled or expired; sign in again",
                ),
            )
                .into_response())
        }
        Ok(Some(info)) => Ok(Some(info)),
        Ok(None) => Err((
            StatusCode::FORBIDDEN,
            engine::errors::body(
                "key_revoked",
                "This API key is disabled or expired; sign in again",
            ),
        )
            .into_response()),
        Err(e) => Err(crate::transport::api::internal_error("playground key", e)),
    }
}

/// Key scope used by playground ownership checks: `Some(key_id)` for a `user`
/// session, `None` for operators/admins and credential-less callers. A token
/// that is present but invalid, or a `user` session without a live key, is an
/// error so ownership checks fail closed instead of falling back to the
/// operator's unscoped view.
pub(super) async fn scope_key_for(
    pool: &SharedState,
    headers: &axum::http::HeaderMap,
) -> Result<Option<String>, Response> {
    Ok(key_policy_for(pool, headers).await?.map(|info| info.id))
}

/// Dashboard session token presented by a playground caller. The `rap_dash`
/// cookie wins, but `X-Rap-Token` is accepted as well because the dashboard
/// middleware treats that header as an equivalent session credential, and
/// header-only clients must be scoped exactly like cookie clients.
pub(super) fn session_token(headers: &axum::http::HeaderMap) -> Option<String> {
    cookie_token(headers).or_else(|| {
        headers
            .get("x-rap-token")
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(str::to_string)
    })
}

pub fn cookie_token(headers: &axum::http::HeaderMap) -> Option<String> {
    let prefix = format!("{}=", engine::auth::DASHBOARD_COOKIE);
    headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| {
            c.split(';').find_map(|part| {
                let part = part.trim();
                part.strip_prefix(&prefix).map(str::to_string)
            })
        })
}
#[allow(unused_imports)]
pub use attachments::{
    AttachmentUploadQuery, MAX_ATTACHMENT_BODY_BYTES, MAX_ATTACHMENT_BYTES,
    playground_attachment_raw, playground_delete_attachment, playground_get_attachment,
    playground_upload_attachment, spawn_attachment_sweep, sweep_orphan_attachments,
};
#[allow(unused_imports)]
pub use folders::{
    FolderInput, FolderUpdate, ProjectInput, ProjectUpdate, playground_create_folder,
    playground_create_project, playground_delete_folder, playground_delete_project,
    playground_list_folders, playground_list_projects, playground_update_folder,
    playground_update_project,
};
#[allow(unused_imports)]
pub use media::{SpeechRequest, playground_speech};
#[allow(unused_imports)]
pub use sessions::{
    playground_append_message, playground_chat, playground_clear_messages,
    playground_clear_sessions, playground_create_session, playground_delete_message,
    playground_delete_session, playground_get_session, playground_list_sessions,
    playground_update_session,
};

#[cfg(test)]
mod tests {
    use super::sessions::{SessionListQuery, playground_get_session, playground_list_sessions};
    use axum::extract::{Json, Path, Query, State};
    use axum::http::{HeaderMap, StatusCode, header};
    use axum::response::Response;
    use engine::SharedState;
    use serde_json::{Value, json};
    use std::sync::Arc;

    async fn seeded(tag: &str) -> (SharedState, sqlx::SqlitePool) {
        let pool = crate::tests::common::test_db(tag).await;
        sqlx::query(
            "INSERT INTO api_keys (id, key_hash, name, is_active) VALUES \
             ('key-a', 'hash-a', 'a', 1), ('key-b', 'hash-b', 'b', 1), \
             ('key-off', 'hash-off', 'off', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO playground_sessions (id, title, key_id) VALUES \
             ('s-a', 'a', 'key-a'), ('s-b', 'b', 'key-b')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO playground_projects (id, name, key_id) VALUES \
             ('p-a', 'a', 'key-a'), ('p-b', 'b', 'key-b')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO playground_folders (id, name, key_id) VALUES \
             ('f-a', 'a', 'key-a'), ('f-b', 'b', 'key-b')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO playground_attachments (id, session_id, name, stored_path) \
             VALUES ('att-a', 's-a', 'a.txt', 'raplay/missing-a')",
        )
        .execute(&pool)
        .await
        .unwrap();
        (Arc::new(pool.clone()), pool)
    }

    async fn user_token(pool: &sqlx::SqlitePool, key_id: Option<&str>) -> String {
        engine::auth::create_session_token(pool, None, None, "user", key_id.map(str::to_string))
            .await
            .unwrap()
    }

    fn header_auth(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("x-rap-token", token.parse().unwrap());
        headers
    }

    fn cookie_auth(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        let cookie = format!("{}={token}", engine::auth::DASHBOARD_COOKIE);
        headers.insert(header::COOKIE, cookie.parse().unwrap());
        headers
    }

    async fn scope_of(state: &SharedState, headers: &HeaderMap) -> Option<String> {
        match super::scope_key_for(state, headers).await {
            Ok(scope) => scope,
            Err(resp) => panic!("unexpected scope error {}", resp.status()),
        }
    }

    async fn scope_error(state: &SharedState, headers: &HeaderMap) -> StatusCode {
        match super::scope_key_for(state, headers).await {
            Ok(scope) => panic!("expected a closed scope, got {scope:?}"),
            Err(resp) => resp.status(),
        }
    }

    async fn body_json(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[tokio::test]
    async fn header_session_cannot_touch_another_keys_playground_data() {
        let (state, pool) = seeded("playground-header-scope").await;
        let token = user_token(&pool, Some("key-b")).await;
        let headers = header_auth(&token);
        assert_eq!(scope_of(&state, &headers).await.as_deref(), Some("key-b"));

        let (status, body) = body_json(
            playground_list_sessions(
                State(state.clone()),
                headers.clone(),
                Query(SessionListQuery::default()),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let rows = body["data"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "s-b");

        let (status, body) = body_json(
            playground_list_sessions(
                State(state.clone()),
                headers.clone(),
                Query(SessionListQuery {
                    q: Some("b".into()),
                    limit: Some(1),
                }),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let rows = body["data"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "s-b");

        let (status, _) = body_json(
            playground_get_session(State(state.clone()), headers.clone(), Path("s-a".into())).await,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = body_json(
            playground_get_session(State(state.clone()), headers.clone(), Path("s-b".into())).await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = body_json(
            super::sessions::playground_delete_session(
                State(state.clone()),
                headers.clone(),
                Path("s-a".into()),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let owned: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM playground_sessions WHERE id = 's-a'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(owned, 1);

        let (status, body) = body_json(
            super::folders::playground_list_projects(State(state.clone()), headers.clone()).await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let rows = body["data"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "p-b");
        let (status, _) = body_json(
            super::folders::playground_delete_project(
                State(state.clone()),
                headers.clone(),
                Path("p-a".into()),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = body_json(
            super::folders::playground_delete_folder(
                State(state.clone()),
                headers.clone(),
                Path("f-a".into()),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = body_json(
            super::attachments::playground_get_attachment(
                State(state.clone()),
                Path("att-a".into()),
                headers.clone(),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = body_json(
            super::attachments::playground_delete_attachment(
                State(state.clone()),
                Path("att-a".into()),
                headers.clone(),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, body) = body_json(
            super::sessions::playground_clear_sessions(State(state.clone()), headers).await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["deleted"], 1);
        let survivor: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM playground_sessions WHERE id = 's-a'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(survivor, 1);
    }

    #[tokio::test]
    async fn header_and_cookie_resolve_the_same_session() {
        let (state, pool) = seeded("playground-header-cookie").await;
        let token = user_token(&pool, Some("key-b")).await;
        assert_eq!(
            scope_of(&state, &cookie_auth(&token)).await.as_deref(),
            Some("key-b")
        );
        assert_eq!(
            scope_of(&state, &header_auth(&token)).await.as_deref(),
            Some("key-b")
        );

        let admin = engine::auth::create_session_token(&pool, None, None, "admin", None)
            .await
            .unwrap();
        assert_eq!(scope_of(&state, &header_auth(&admin)).await, None);
        assert_eq!(scope_of(&state, &HeaderMap::new()).await, None);
    }

    #[tokio::test]
    async fn presented_but_unusable_sessions_fail_closed() {
        let (state, pool) = seeded("playground-header-closed").await;

        let bogus = header_auth("not-a-session");
        assert_eq!(scope_error(&state, &bogus).await, StatusCode::FORBIDDEN);
        let (status, _) = body_json(
            playground_get_session(State(state.clone()), bogus, Path("s-a".into())).await,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let keyless = header_auth(&user_token(&pool, None).await);
        assert_eq!(scope_error(&state, &keyless).await, StatusCode::FORBIDDEN);
        let app = providers::proxy::AppState {
            pool: state.clone(),
            engine: Arc::new(providers::router::RoutingEngine::new(state.clone())),
            active_requests: Arc::new(tokio::sync::RwLock::new(Vec::new())),
            cache_flights: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
        };
        let payload = engine::domain::types::ChatCompletionRequest {
            model: "m".into(),
            messages: vec![engine::domain::types::Message {
                role: "user".into(),
                content: json!("hi"),
                ..Default::default()
            }],
            ..Default::default()
        };
        let (status, _) = body_json(
            super::sessions::playground_chat(State(app), keyless.clone(), Json(payload)).await,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        match super::key_policy_for(&state, &keyless).await {
            Ok(policy) => panic!("expected keyless session to be rejected, got {policy:?}"),
            Err(resp) => assert_eq!(resp.status(), StatusCode::FORBIDDEN),
        }

        let disabled = header_auth(&user_token(&pool, Some("key-off")).await);
        assert_eq!(scope_error(&state, &disabled).await, StatusCode::FORBIDDEN);
        match super::key_policy_for(&state, &disabled).await {
            Ok(policy) => panic!("expected revoked key to be rejected, got {policy:?}"),
            Err(resp) => assert_eq!(resp.status(), StatusCode::FORBIDDEN),
        }

        let scoped = header_auth(&user_token(&pool, Some("key-b")).await);
        match super::key_policy_for(&state, &scoped).await {
            Ok(Some(info)) => assert_eq!(info.id, "key-b"),
            Ok(None) => panic!("user session must carry its key policy"),
            Err(resp) => panic!("unexpected error {}", resp.status()),
        }
    }
    #[tokio::test]
    async fn key_expiry_after_session_creation_fails_closed() {
        let (state, pool) = seeded("playground-key-expires-after-session").await;
        let token = user_token(&pool, Some("key-a")).await;
        let headers = header_auth(&token);

        let scope = engine::auth::session::session_scope(&pool, &token)
            .await
            .unwrap();
        assert_eq!(scope, Some(("user".into(), Some("key-a".into()))));
        sqlx::query("UPDATE api_keys SET expires_at = '2000-01-01' WHERE id = 'key-a'")
            .execute(&pool)
            .await
            .unwrap();
        let scope = engine::auth::session::session_scope(&pool, &token)
            .await
            .unwrap();
        assert_eq!(scope, Some(("user".into(), Some("key-a".into()))));

        match super::key_policy_for(&state, &headers).await {
            Ok(policy) => panic!("expected expired key to be rejected, got {policy:?}"),
            Err(resp) => assert_eq!(resp.status(), StatusCode::FORBIDDEN),
        }
    }
}
