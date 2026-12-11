use super::loopback::{ACTIVE_LISTENERS, spawn_loopback_listener};
use super::registry::{Flow, OAuthProvider, client_secret_for, provider_registry};
use super::util::{expires_utc, now_utc, pkce_pair, random_hex, redirect_base};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use engine::SharedState;
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
pub async fn start_oauth_connect(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(p) = provider_registry(&provider_id) else {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    };
    let state_token = random_hex(16);
    let session_hash = engine::auth::token_from_cookie_header(&headers)
        .map(|token| engine::auth::hash_key(&token))
        .unwrap_or_default();
    if let Ok(mut active) = ACTIVE_LISTENERS.lock()
        && let Some(prev) = active.remove(p.id)
    {
        prev.abort();
    }
    let listen = match spawn_loopback_listener(&state, &p).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("oauth callback listener failed: {e}");
            return (
                StatusCode::CONFLICT,
                engine::errors::body(
                    "oauth_callback_listener_failed",
                    "could not open local callback listener",
                ),
            )
                .into_response();
        }
    };
    let redirect_uri = listen.redirect_uri();
    let (verifier, challenge) = if p.flow == Flow::AuthorizationCodePkce {
        let (v, c) = pkce_pair();
        (Some(v), Some(c))
    } else {
        (None, None)
    };
    let res = sqlx::query("DELETE FROM oauth_pending WHERE provider = ?")
        .bind(p.id)
        .execute(&*state.pool)
        .await;
    if let Err(e) = res {
        return crate::transport::api::internal_error("oauth connect: clearing stale pending", e);
    }
    let pending_json = verifier
        .map(|v| json!({ "pkce_verifier": v }).to_string())
        .unwrap_or_else(|| "{}".to_string());
    let sealed_pending = match crypto::secrets::seal_in("oauth_pending.tokens_json", &pending_json)
    {
        Ok(s) => s,
        Err(e) => {
            return crate::transport::api::internal_error("oauth connect: sealing pending", e);
        }
    };
    let ins = sqlx::query(
        "INSERT INTO oauth_pending (id, provider, device_code, state, status, tokens_json, session_hash) \
         VALUES (?, ?, ?, ?, 'pending', ?, ?)",
    )
    .bind(engine::domain::ids::new_id())
    .bind(p.id)
    .bind(&state_token)
    .bind(&state_token)
    .bind(&sealed_pending)
    .bind(&session_hash)
    .execute(&*state.pool)
    .await;
    if let Err(e) = ins {
        return crate::transport::api::internal_error("oauth connect: storing pending", e);
    }
    let mut params: Vec<(String, String)> = vec![
        ("client_id".into(), p.client_id.to_string()),
        ("response_type".into(), "code".into()),
        ("redirect_uri".into(), redirect_uri),
        ("scope".into(), p.scopes.join(" ")),
        ("state".into(), state_token),
    ];
    if let Some(c) = challenge {
        params.push(("code_challenge".into(), c));
        params.push(("code_challenge_method".into(), "S256".into()));
    }
    for (k, v) in p.extra_params {
        params.push((k.to_string(), v.to_string()));
    }
    let qs = params
        .into_iter()
        .map(|(k, v)| format!("{k}={}", urlencoding::encode(&v)))
        .collect::<Vec<_>>()
        .join("&");
    let authorize_url = format!("{}?{qs}", p.authorize_url);
    Json(json!({ "authorize_url": authorize_url, "provider": p.id })).into_response()
}
#[derive(Deserialize)]
pub struct CallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}
pub(super) async fn complete_exchange(
    pool: &SharedState,
    p: &OAuthProvider,
    code: String,
    state_token: String,
    redirect_uri: &str,
    session_hash: &str,
) -> Result<String, String> {
    let pending: Option<(i64, String, Option<String>)> = sqlx::query_as(
        "SELECT id, tokens_json, session_hash FROM oauth_pending WHERE provider = ? AND state = ? AND status = 'pending'",
    )
    .bind(p.id)
    .bind(&state_token)
    .fetch_optional(&**pool)
    .await
    .map_err(|e| format!("pending lookup failed: {e}"))?;
    let Some((pending_id, pending_json, pending_session_hash)) = pending else {
        return Err(
            "This sign-in flow has expired or already completed. Go back to the dashboard and try again."
                .to_string(),
        );
    };
    if let Some(expected_hash) = pending_session_hash
        && !expected_hash.is_empty()
        && !session_hash.is_empty()
        && expected_hash != session_hash
    {
        return Err(
                "This sign-in flow was initiated from a different session. Go back to the dashboard and try again."
                    .to_string(),
            );
    }
    let verifier = crypto::secrets::open_in("oauth_pending.tokens_json", &pending_json)
        .ok()
        .and_then(|v| serde_json::from_str::<Value>(&v).ok())
        .and_then(|v| v.get("pkce_verifier").cloned())
        .and_then(|v| v.as_str().map(|s| s.to_string()));
    let mut form: HashMap<String, String> = HashMap::new();
    form.insert("grant_type".into(), "authorization_code".into());
    form.insert("client_id".into(), p.client_id.to_string());
    form.insert("code".into(), code);
    form.insert("redirect_uri".into(), redirect_uri.to_string());
    if let Some(secret) = client_secret_for(pool, p).await {
        form.insert("client_secret".into(), secret);
    }
    if let Some(v) = &verifier {
        form.insert("code_verifier".into(), v.clone());
    }
    for (k, v) in p.extra_params {
        form.insert(k.to_string(), v.to_string());
    }
    let client = engine::http::http_client();
    let req = client.post(p.token_url);
    let send = if p.id == "codex" {
        req.json(&form).send()
    } else {
        req.form(&form).send()
    };
    let token_resp = match send.await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("oauth token exchange transport error ({}): {e}", p.id);
            return Err("Failed to reach the provider's token endpoint.".to_string());
        }
    };
    let token_status = token_resp.status();
    let token_text = token_resp.text().await.unwrap_or_default();
    let tokens: Value = match serde_json::from_str(&token_text) {
        Ok(v) => v,
        Err(_) => {
            let preview: String = token_text.chars().take(200).collect();
            tracing::error!(
                "oauth token exchange ({}): HTTP {} body preview {:?}",
                p.id,
                token_status,
                preview
            );
            return Err(format!(
                "Token exchange failed (HTTP {}). {}",
                token_status,
                token_text.chars().take(300).collect::<String>()
            ));
        }
    };
    if !token_status.is_success() {
        let msg = tokens
            .get("error")
            .and_then(|v| v.as_str())
            .or_else(|| tokens.get("error_description").and_then(|v| v.as_str()))
            .map(|s| s.to_string())
            // The whole preview is a log aid; the toast only needs a hint.
            .unwrap_or_else(|| token_text.chars().take(80).collect::<String>());
        let body_preview: String = token_text.chars().take(300).collect();
        tracing::error!(
            "oauth token exchange ({}) rejected [HTTP {}]: {msg} | body {body_preview:?}",
            p.id,
            token_status
        );
        return Err(format!(
            "Token exchange was rejected by the provider (HTTP {token_status}): {msg}"
        ));
    }
    let access_token = tokens.get("access_token").and_then(|v| v.as_str());
    let Some(access_token) = access_token else {
        return Err("The provider did not return an access token.".to_string());
    };
    let refresh_token = tokens.get("refresh_token").and_then(|v| v.as_str());
    let id_token = tokens.get("id_token").and_then(|v| v.as_str());
    let expires_in = tokens
        .get("expires_in")
        .and_then(|v| v.as_i64())
        .unwrap_or(3600);
    let mut email: Option<String> = None;
    if p.id == "antigravity" {
        email = fetch_google_userinfo(client, access_token).await;
    }
    let seal = |ctx: &str, v: &str| crypto::secrets::seal_in(ctx, v);
    let sealed_access = seal("oauth_connections.access_token", access_token)
        .map_err(|e| format!("seal access_token: {e}"))?;
    let sealed_refresh = refresh_token
        .map(|r| seal("oauth_connections.refresh_token", r))
        .transpose()
        .map_err(|e| format!("seal refresh_token: {e}"))?;
    let sealed_id = id_token
        .map(|v| seal("oauth_connections.id_token", v))
        .transpose()
        .map_err(|e| format!("seal id_token: {e}"))?;
    let bundle = json!({
        "access_token": access_token,
        "refresh_token": refresh_token,
        "id_token": id_token,
        "expires_in": expires_in,
    });
    let sealed_bundle = seal("oauth_connections.tokens_json", &bundle.to_string())
        .map_err(|e| format!("seal bundle: {e}"))?;
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT id FROM oauth_connections WHERE provider = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(p.id)
    .fetch_optional(&**pool)
    .await
    .map_err(|e| format!("connection lookup failed: {e}"))?;
    let connection_id = match existing {
        Some(id) => {
            let _upd = sqlx::query(
                "UPDATE oauth_connections SET name = ?, email = COALESCE(?, email), \
                 access_token = ?, refresh_token = ?, id_token = ?, expires_at = ?, \
                 tokens_json = ?, is_active = 1, refreshed_at = ? WHERE id = ?",
            )
            .bind(p.name)
            .bind(&email)
            .bind(&sealed_access)
            .bind(&sealed_refresh)
            .bind(&sealed_id)
            .bind(expires_utc(expires_in))
            .bind(&sealed_bundle)
            .bind(now_utc())
            .bind(&id)
            .execute(&**pool)
            .await
            .map_err(|e| format!("update connection: {e}"))?;
            id
        }
        None => sqlx::query_scalar::<_, String>(
            "INSERT INTO oauth_connections \
                 (id, provider, name, email, access_token, refresh_token, id_token, \
                  expires_at, tokens_json, is_active, created_at, refreshed_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?) RETURNING id",
        )
        .bind(engine::domain::ids::new_id())
        .bind(p.id)
        .bind(p.name)
        .bind(&email)
        .bind(&sealed_access)
        .bind(&sealed_refresh)
        .bind(&sealed_id)
        .bind(expires_utc(expires_in))
        .bind(&sealed_bundle)
        .bind(engine::domain::time::now_wib())
        .bind(now_utc())
        .fetch_one(&**pool)
        .await
        .map_err(|e| format!("insert connection: {e}"))?,
    };
    for (model_id, display_name) in p.models {
        let _ = sqlx::query(
            "INSERT INTO oauth_models (id, connection_id, model_id, display_name, enabled) \
             VALUES (?, ?, ?, ?, 1) ON CONFLICT(connection_id, model_id) DO NOTHING",
        )
        .bind(engine::domain::ids::new_id())
        .bind(&connection_id)
        .bind(model_id)
        .bind(display_name)
        .execute(&**pool)
        .await;
    }
    let _ = sqlx::query("DELETE FROM oauth_pending WHERE id = ?")
        .bind(pending_id)
        .execute(&**pool)
        .await;
    Ok(format!("{} is connected.", p.name))
}
pub async fn oauth_callback(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    headers: axum::http::HeaderMap,
    Query(q): Query<CallbackQuery>,
) -> Response {
    // The callback URL the provider registered must be rebuilt exactly; a raw
    // Host echo would let a forged authority steer it. Only the same Host
    // grammar `https_redirect` accepts gets to form the base, and the
    // forwarded proto (trusted-proxy aware) picks the scheme.
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .filter(|h| crate::infra::security::host_header_is_valid(h))
        .unwrap_or("localhost");
    let secure = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|p| p.trim().eq_ignore_ascii_case("https"));
    let Some(p) = provider_registry(&provider_id) else {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("oauth_provider_unknown", "unknown oauth provider"),
        )
            .into_response();
    };
    if let Some(err) = &q.error {
        return html_page(&format!(
            "OAuth sign-in was cancelled or failed: {}. {}",
            err,
            q.error_description.as_deref().unwrap_or("")
        ));
    }
    let Some(code) = q.code else {
        return html_page("OAuth callback missing the authorization code.");
    };
    let Some(state_token) = q.state else {
        return html_page("OAuth callback missing the state parameter.");
    };
    let redirect_uri = format!(
        "{}/api/oauth/{}/callback",
        redirect_base(host, secure),
        p.id
    );
    let session_hash = engine::auth::token_from_cookie_header(&headers)
        .map(|token| engine::auth::hash_key(&token))
        .unwrap_or_default();
    match complete_exchange(
        &state.pool,
        &p,
        code,
        state_token,
        &redirect_uri,
        &session_hash,
    )
    .await
    {
        Ok(msg) => {
            let _ = state.engine.refresh_cache().await;
            html_page(&format!("{msg} You can close this tab."))
        }
        Err(e) => html_page(&e),
    }
}
pub(super) async fn fetch_google_userinfo(
    client: &reqwest::Client,
    access_token: &str,
) -> Option<String> {
    let url = "https://www.googleapis.com/oauth2/v1/userinfo?alt=json";
    let r = client
        .get(url)
        .bearer_auth(access_token)
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v: Value = r.json().await.ok()?;
    v.get("email")
        .and_then(|e| e.as_str())
        .map(|s| s.to_string())
}
pub(super) fn html_page(message: &str) -> Response {
    let escaped = {
        let mut s = String::new();
        for ch in message.chars() {
            match ch {
                '&' => s.push_str("&amp;"),
                '<' => s.push_str("&lt;"),
                '>' => s.push_str("&gt;"),
                _ => s.push(ch),
            }
        }
        s
    };
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Rap Router OAuth</title></head>\
         <body style=\"font-family:system-ui,sans-serif;background:#161311;color:#eee;display:flex;align-items:center;justify-content:center;height:100vh;margin:0\">\
         <div style=\"max-width:480px;text-align:center;padding:24px\">\
         <p style=\"font-size:15px;line-height:1.5\">{escaped}</p>\
         <p style=\"font-size:12px;color:#888;margin-top:8px\">You can close this tab.</p></div></body></html>"
    );
    (
        StatusCode::OK,
        [("content-type", "text/html; charset=utf-8")],
        html,
    )
        .into_response()
}
