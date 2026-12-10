use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};
use engine::SharedState;
use serde::Serialize;
use serde_json::json;
#[derive(Debug, Serialize)]
pub struct ValidationResult {
    pub valid: bool,
    pub status_code: Option<u16>,
    pub message: String,
    pub latency_ms: u64,
}
pub async fn test_provider(
    State(pool): State<SharedState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> impl IntoResponse {
    let row =
        sqlx::query_as::<
            _,
            (
                String,
                String,
                String,
                String,
                Option<String>,
                Option<String>,
            ),
        >("SELECT id, name, type, api_key, base_url, proxy_id FROM providers WHERE id = ?")
        .bind(&id)
        .fetch_optional(&*pool)
        .await
        .ok()
        .flatten();
    let (pid, pname, ptype, api_key, base_url, proxy_id) = match row {
        Some(r) => r,
        None => {
            return (
                StatusCode::NOT_FOUND,
                engine::errors::body("provider_not_found", "provider not found"),
            )
                .into_response();
        }
    };
    let api_key = match crypto::secrets::open_in("providers.api_key", &api_key) {
        Ok(k) => k,
        Err(e) => {
            tracing::error!("validation: api_key unreadable: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                engine::errors::body("provider_key_unreadable", "api_key unreadable"),
            )
                .into_response();
        }
    };
    let api_key = if api_key.is_empty() {
        let fallback = sqlx::query_as::<_, (String,)>(
            "SELECT api_key FROM provider_api_keys WHERE provider_id = ? \
             ORDER BY last_used_at IS NOT NULL, last_used_at, id LIMIT 1",
        )
        .bind(&id)
        .fetch_optional(&*pool)
        .await
        .ok()
        .flatten();
        match fallback {
            Some((sealed,)) => {
                match crypto::secrets::open_in("provider_api_keys.api_key", &sealed) {
                    Ok(k) => k,
                    Err(e) => {
                        tracing::error!("validation: rotation key unreadable: {e}");
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            engine::errors::body(
                                "provider_key_unreadable",
                                "rotation key unreadable",
                            ),
                        )
                            .into_response();
                    }
                }
            }
            None => String::new(),
        }
    } else {
        api_key
    };
    let base_url = match base_url.as_deref() {
        Some(u) => match engine::upstream::validate_upstream_url_for_fetch(u).await {
            Ok(c) => Some(c),
            Err(e) => {
                let _ =
                    sqlx::query("UPDATE providers SET is_valid = 0, validated_at = ? WHERE id = ?")
                        .bind(engine::domain::time::now_wib())
                        .bind(&pid)
                        .execute(&*pool)
                        .await;
                engine::domain::events::publish_board("providers");
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "provider": pname,
                        "type": ptype,
                        "valid": false,
                        "status_code": null,
                        "message": e,
                        "latency_ms": 0
                    })),
                )
                    .into_response();
            }
        },
        None => None,
    };
    let egress: Option<engine::egress::EgressProxy> = match proxy_id {
        Some(pid_p) => {
            let proxy = sqlx::query_as::<_, (String, String, Option<String>)>(
                "SELECT url, kind, relay_token_sealed FROM proxies WHERE id = ?",
            )
            .bind(&pid_p)
            .fetch_optional(&*pool)
            .await;
            match proxy {
                Ok(Some((url, kind, sealed))) => {
                    let kind = engine::egress::ProxyKind::parse(&kind);
                    let relay_token = match sealed
                        .as_deref()
                        .map(|s| crypto::secrets::open_in("proxies.relay_token_sealed", s))
                        .transpose()
                    {
                        Ok(token) => token,
                        Err(_) => {
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                engine::errors::body(
                                    "proxy_token_unreadable",
                                    "relay token unreadable",
                                ),
                            )
                                .into_response();
                        }
                    };
                    Some(engine::egress::EgressProxy {
                        id: pid_p,
                        name: String::new(),
                        url,
                        kind,
                        relay_token: kind.is_relay().then_some(relay_token).flatten(),
                    })
                }
                Ok(None) => None,
                Err(_) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        engine::errors::body("proxy_unavailable", "egress proxy unavailable"),
                    )
                        .into_response();
                }
            }
        }
        None => None,
    };
    let start = std::time::Instant::now();
    let result = run_probe(ptype.as_str(), &api_key, base_url, egress.as_ref()).await;
    let latency = start.elapsed().as_millis() as u64;
    match result {
        Ok(vr) => {
            let _ = sqlx::query("UPDATE providers SET is_valid = ?, validated_at = ? WHERE id = ?")
                .bind(vr.valid)
                .bind(engine::domain::time::now_wib())
                .bind(&pid)
                .execute(&*pool)
                .await;
            engine::domain::events::publish_board("providers");
            (
                StatusCode::OK,
                Json(json!({
                    "provider": pname,
                    "type": ptype,
                    "valid": vr.valid,
                    "status_code": vr.status_code,
                    "message": vr.message,
                    "latency_ms": latency
                })),
            )
                .into_response()
        }
        Err(e) => {
            let _ = sqlx::query("UPDATE providers SET is_valid = 0, validated_at = ? WHERE id = ?")
                .bind(engine::domain::time::now_wib())
                .bind(&pid)
                .execute(&*pool)
                .await;
            engine::domain::events::publish_board("providers");
            (
                StatusCode::OK,
                Json(json!({
                    "provider": pname,
                    "type": ptype,
                    "valid": false,
                    "status_code": null,
                    "message": e.to_string(),
                    "latency_ms": latency
                })),
            )
                .into_response()
        }
    }
}
async fn run_probe(
    ptype: &str,
    api_key: &str,
    base_url: Option<String>,
    egress: Option<&engine::egress::EgressProxy>,
) -> anyhow::Result<ValidationResult> {
    match ptype {
        "anthropic" => test_anthropic(api_key, base_url.as_deref(), egress).await,
        "antigravity" => test_antigravity(api_key, base_url.as_deref(), egress).await,
        "codex" => test_codex(api_key, base_url.as_deref(), egress).await,
        "openai" | "gemini" | "generic" | "ollama" => {
            test_openai_generic(api_key, base_url.as_deref(), egress).await
        }
        "mock" => Ok(ValidationResult {
            valid: true,
            status_code: Some(200),
            message: "Mock provider: always valid".into(),
            latency_ms: 0,
        }),
        _ => {
            if detect_anthropic(base_url.as_deref(), api_key) {
                test_anthropic(api_key, base_url.as_deref(), egress).await
            } else {
                test_openai_generic(api_key, base_url.as_deref(), egress).await
            }
        }
    }
}
#[derive(Debug, serde::Deserialize)]
pub struct PreflightInput {
    pub name: Option<String>,
    pub provider_type: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
}
pub async fn test_provider_preflight(Json(input): Json<PreflightInput>) -> impl IntoResponse {
    let ptype = input
        .provider_type
        .as_deref()
        .unwrap_or("auto")
        .trim()
        .to_string();
    let ptype = if ptype.is_empty() {
        "auto".to_string()
    } else {
        ptype
    };
    let base_url = match input
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(u) => match engine::upstream::validate_upstream_url_for_fetch(u).await {
            Ok(c) => Some(c),
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    engine::errors::body("provider_invalid", e),
                )
                    .into_response();
            }
        },
        None => None,
    };
    let api_key = input.api_key.unwrap_or_default();
    let start = std::time::Instant::now();
    let result = run_probe(&ptype, &api_key, base_url, None).await;
    let latency = start.elapsed().as_millis() as u64;
    let label = input.name.unwrap_or_else(|| "provider".into());
    match result {
        Ok(vr) => (
            StatusCode::OK,
            Json(json!({
                "provider": label,
                "type": ptype,
                "valid": vr.valid,
                "status_code": vr.status_code,
                "message": vr.message,
                "latency_ms": latency
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::OK,
            Json(json!({
                "provider": label,
                "type": ptype,
                "valid": false,
                "status_code": null,
                "message": e.to_string(),
                "latency_ms": latency
            })),
        )
            .into_response(),
    }
}
async fn test_anthropic(
    api_key: &str,
    base_url: Option<&str>,
    egress: Option<&engine::egress::EgressProxy>,
) -> anyhow::Result<ValidationResult> {
    let url = base_url
        .map(engine::upstream::canonical_base_url)
        .unwrap_or_else(|| "https://api.anthropic.com".to_string());
    let endpoint = format!("{}/messages", url);
    let body = serde_json::json!({
        "model": "claude-haiku-4-5-20251001",
        "max_tokens": 1,
        "messages": [{"role": "user", "content": "hi"}]
    });
    let client =
        providers::providers::client(providers::providers::ClientBound::Total(15), egress)?;
    let resp = client
        .post(&endpoint)
        .header("x-api-key", api_key)
        .header("anthropic-version", "2023-06-01")
        .header("content-type", "application/json")
        .json(&body)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await?;
    let status = resp.status();
    let status_code = status.as_u16();
    let body_text = resp.text().await.unwrap_or_default();
    if status_code == 200 {
        let is_message = serde_json::from_str::<serde_json::Value>(&body_text)
            .ok()
            .map(|v| {
                v["type"].as_str() == Some("message")
                    || matches!(v.get("content"), Some(c) if c.is_array())
            })
            .unwrap_or(false);
        Ok(ValidationResult {
            valid: is_message,
            status_code: Some(status_code),
            message: if is_message {
                "API key valid".into()
            } else {
                "Not an Anthropic-compatible endpoint: 200 without a message body; check the base URL"
                    .into()
            },
            latency_ms: 0,
        })
    } else if status_code == 401 {
        Ok(ValidationResult {
            valid: false,
            status_code: Some(status_code),
            message: "Invalid API key (401 Unauthorized)".into(),
            latency_ms: 0,
        })
    } else if status_code == 429 {
        Ok(ValidationResult {
            valid: true,
            status_code: Some(status_code),
            message: "API key valid but rate limited (429)".into(),
            latency_ms: 0,
        })
    } else {
        let msg: String = serde_json::from_str::<serde_json::Value>(&body_text)
            .ok()
            .and_then(|v| v["error"]["message"].as_str().map(|s| s.to_string()))
            .unwrap_or_else(|| body_text.chars().take(200).collect());
        Ok(ValidationResult {
            valid: false,
            status_code: Some(status_code),
            message: msg,
            latency_ms: 0,
        })
    }
}
async fn test_openai_generic(
    api_key: &str,
    base_url: Option<&str>,
    egress: Option<&engine::egress::EgressProxy>,
) -> anyhow::Result<ValidationResult> {
    let url = base_url
        .map(engine::upstream::canonical_base_url)
        .unwrap_or_else(|| "https://api.openai.com".to_string());
    let client =
        providers::providers::client(providers::providers::ClientBound::Total(15), egress)?;
    let resp = client
        .get(format!("{url}/models"))
        .header("authorization", format!("Bearer {api_key}"))
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await?;
    let status_code = resp.status().as_u16();
    let body_text = resp.text().await.unwrap_or_default();
    if status_code == 200 {
        let Some(models) = model_ids(&body_text) else {
            return Ok(invalid_verdict(
                Some(status_code),
                "Not an OpenAI-compatible endpoint: GET /models did not return a model list; check the base URL",
            ));
        };
        if models.is_empty() {
            return Ok(invalid_verdict(
                Some(status_code),
                "Base URL reachable but its model catalog is empty; nothing to verify the API key against",
            ));
        }
        let mut anonymous = None;
        for _ in 0..2 {
            if let Ok(r) = client
                .get(format!("{url}/models"))
                .timeout(std::time::Duration::from_secs(8))
                .send()
                .await
            {
                let status = r.status().as_u16();
                if status < 500 {
                    anonymous = Some(status);
                    break;
                }
            }
        }
        let catalog_is_gated = matches!(anonymous, Some(401) | Some(403));
        if catalog_is_gated {
            return Ok(ValidationResult {
                valid: true,
                status_code: Some(status_code),
                message: format!("API key valid: {} models available", models.len()),
                latency_ms: 0,
            });
        }
        return probe_chat_completion(&client, &url, api_key, &models).await;
    }
    match probe_chat_completion(&client, &url, api_key, &["default".to_string()]).await {
        Ok(vr) if !vr.valid => Ok(ValidationResult {
            status_code: vr.status_code.or(Some(status_code)),
            ..vr
        }),
        other => other,
    }
}
async fn test_antigravity(
    api_key: &str,
    base_url: Option<&str>,
    egress: Option<&engine::egress::EgressProxy>,
) -> anyhow::Result<ValidationResult> {
    const DEFAULT_BASE_URL: &str = "https://daily-cloudcode-pa.googleapis.com";
    let url = engine::upstream::trim_base(base_url, DEFAULT_BASE_URL);
    let endpoint = format!("{url}/v1internal:generateContent");
    let body = serde_json::json!({
        "project": "aicode-consumers",
        "model": "gemini-2.0-flash",
        "request": {
            "contents": [{ "role": "user", "parts": [{ "text": "hi" }] }],
            "generationConfig": { "maxOutputTokens": 1 }
        },
        "userAgent": "antigravity",
        "requestId": "raprouter-probe"
    });
    let client =
        providers::providers::client(providers::providers::ClientBound::Total(15), egress)?;
    let resp = client
        .post(&endpoint)
        .header("authorization", format!("Bearer {api_key}"))
        .header("content-type", "application/json")
        .header("user-agent", "antigravity/1.15.8 windows/amd64")
        .json(&body)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await?;
    let status_code = resp.status().as_u16();
    let body_text = resp.text().await.unwrap_or_default();
    match status_code {
        200 => Ok(ValidationResult {
            valid: true,
            status_code: Some(status_code),
            message: "Antigravity endpoint reachable; API key appears valid".into(),
            latency_ms: 0,
        }),
        401 | 403 => Ok(invalid_verdict(
            Some(status_code),
            "Invalid Antigravity credential (401/403 Unauthorized)",
        )),
        429 => Ok(ValidationResult {
            valid: true,
            status_code: Some(status_code),
            message: "Antigravity reachable but rate limited (429)".into(),
            latency_ms: 0,
        }),
        _ => {
            let msg = serde_json::from_str::<serde_json::Value>(&body_text)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(|s| s.to_string()))
                .unwrap_or_else(|| {
                    "Antigravity probe failed; check the base URL and credential".to_string()
                });
            Ok(invalid_verdict(Some(status_code), &msg))
        }
    }
}
async fn test_codex(
    api_key: &str,
    base_url: Option<&str>,
    egress: Option<&engine::egress::EgressProxy>,
) -> anyhow::Result<ValidationResult> {
    const DEFAULT_BASE_URL: &str = "https://chatgpt.com";
    let url = base_url
        .map(engine::upstream::canonical_base_url)
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
    let endpoint = format!("{url}/backend-api/codex/responses");
    let body = serde_json::json!({
        "model": "codex-1",
        "input": [{ "type": "input_text", "text": "hi" }],
        "max_output_tokens": 1
    });
    let client =
        providers::providers::client(providers::providers::ClientBound::Total(15), egress)?;
    let resp = client
        .post(&endpoint)
        .header("authorization", format!("Bearer {api_key}"))
        .header("content-type", "application/json")
        .header("openai-beta", "codex-1")
        .header("originator", "codex_cli_rs")
        .header("user-agent", "codex_cli_rs/0.159.0")
        .json(&body)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await?;
    let status_code = resp.status().as_u16();
    let body_text = resp.text().await.unwrap_or_default();
    match status_code {
        200 | 201 => Ok(ValidationResult {
            valid: true,
            status_code: Some(status_code),
            message: "Codex endpoint reachable; access token appears valid".into(),
            latency_ms: 0,
        }),
        401 | 403 => Ok(invalid_verdict(
            Some(status_code),
            "Invalid Codex access token (401/403 Unauthorized)",
        )),
        429 => Ok(ValidationResult {
            valid: true,
            status_code: Some(status_code),
            message: "Codex reachable but rate limited (429)".into(),
            latency_ms: 0,
        }),
        _ => {
            let msg = serde_json::from_str::<serde_json::Value>(&body_text)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(|s| s.to_string()))
                .unwrap_or_else(|| body_text.chars().take(200).collect());
            Ok(invalid_verdict(Some(status_code), &msg))
        }
    }
}
fn chat_candidates(models: &[String]) -> Vec<&String> {
    const NON_CHAT: &[&str] = &[
        "embed",
        "whisper",
        "tts",
        "dall-e",
        "audio",
        "moderation",
        "rerank",
        "video",
        "sora",
        "veo",
        "image",
        "realtime",
        "real-time",
    ];
    let mut candidates: Vec<&String> = models
        .iter()
        .filter(|m| {
            let lower = m.to_ascii_lowercase();
            !NON_CHAT.iter().any(|needle| lower.contains(needle))
        })
        .take(3)
        .collect();
    if candidates.is_empty() {
        candidates.extend(models.iter().take(1));
    }
    candidates
}
fn model_ids(body: &str) -> Option<Vec<String>> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let data = value.get("data")?.as_array()?;
    Some(
        data.iter()
            .filter_map(|m| m.get("id").and_then(|id| id.as_str()))
            .map(str::to_string)
            .collect(),
    )
}
fn credential_rejected(status: u16, body: &str) -> bool {
    if status == 401 || status == 403 {
        return true;
    }
    let lower = body.to_ascii_lowercase();
    [
        "invalid_api_key",
        "invalid api key",
        "incorrect api key",
        "authentication_error",
        "invalid_token",
        "unauthorized",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}
fn upstream_error(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| body.chars().take(200).collect())
}
fn invalid_verdict(status_code: Option<u16>, message: impl Into<String>) -> ValidationResult {
    ValidationResult {
        valid: false,
        status_code,
        message: message.into(),
        latency_ms: 0,
    }
}
async fn probe_chat_completion(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    models: &[String],
) -> anyhow::Result<ValidationResult> {
    let mut last_status: Option<u16> = None;
    let mut last_message = String::new();
    for model in chat_candidates(models) {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let resp = client
                .post(format!("{base_url}/chat/completions"))
                .header("authorization", format!("Bearer {api_key}"))
                .header("content-type", "application/json")
                .json(&serde_json::json!({
                    "model": model,
                    "messages": [{"role": "user", "content": "ping"}],
                    "max_tokens": 1
                }))
                .timeout(std::time::Duration::from_secs(20))
                .send()
                .await;
            match resp {
                Ok(r) if r.status().as_u16() >= 500 && attempt < 2 => continue,
                Ok(r) => {
                    let status = r.status().as_u16();
                    let body = r.text().await.unwrap_or_default();
                    if status == 200 && !credential_rejected(status, &body) {
                        return Ok(ValidationResult {
                            valid: true,
                            status_code: Some(status),
                            message: "API key valid: 1-token completion accepted".into(),
                            latency_ms: 0,
                        });
                    }
                    if status == 429 {
                        return Ok(ValidationResult {
                            valid: true,
                            status_code: Some(status),
                            message: "API key valid but rate limited (429)".into(),
                            latency_ms: 0,
                        });
                    }
                    if credential_rejected(status, &body) {
                        return Ok(invalid_verdict(
                            Some(status),
                            format!("Invalid API key ({status}): {}", upstream_error(&body)),
                        ));
                    }
                    last_status = Some(status);
                    last_message = upstream_error(&body);
                    break;
                }
                Err(_) if attempt < 2 => continue,
                Err(e) => {
                    last_status = None;
                    last_message = e.to_string();
                    break;
                }
            }
        }
    }
    Ok(invalid_verdict(
        last_status,
        if last_message.is_empty() {
            "API key could not be verified against this provider".to_string()
        } else {
            format!("API key not verified: {last_message}")
        },
    ))
}
pub fn detect_anthropic(base_url: Option<&str>, api_key: &str) -> bool {
    if let Some(u) = base_url {
        let u = u.to_lowercase();
        if u.contains("anthropic.com") || u.contains("claude") {
            return true;
        }
    }
    api_key.starts_with("sk-ant-")
}
pub fn detect_antigravity(base_url: Option<&str>) -> bool {
    if let Some(u) = base_url {
        let u = u.to_lowercase();
        if u.contains("antigravity")
            || u.contains("cloudcode")
            || u.contains("generativelanguage.googleapis.com")
            || u.contains("ai.google.dev")
            || u.contains("gemini")
        {
            return true;
        }
    }
    false
}
#[cfg(test)]
mod probe_tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn mock(behavior: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_srv = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let seen = seen_srv.clone();
                tokio::spawn(async move {
                    let mut request = String::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        request.push_str(&String::from_utf8_lossy(&buf[..n]));
                        if request.contains("\r\n\r\n") {
                            break;
                        }
                    }
                    seen.lock().unwrap().push(request.clone());
                    let lower = request.to_ascii_lowercase();
                    let path = lower
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("");
                    let authed = request.contains("Good-Key");
                    let (status, body) = match behavior {
                        "public" if path.ends_with("/models") => (
                            200,
                            r#"{"object":"list","data":[{"id":"chat-model"},{"id":"text-embedding-3"}]}"#,
                        ),
                        "public" if path.ends_with("/chat/completions") && authed => (
                            200,
                            r#"{"id":"x","choices":[{"message":{"content":"pong"}}]}"#,
                        ),
                        "public" if path.ends_with("/chat/completions") => (
                            401,
                            r#"{"error":{"code":"invalid_api_key","message":"Invalid API key."}}"#,
                        ),
                        "gated" if path.ends_with("/models") && authed => {
                            (200, r#"{"object":"list","data":[{"id":"chat-model"}]}"#)
                        }
                        "gated" if path.ends_with("/models") => {
                            (401, r#"{"error":{"message":"missing key"}}"#)
                        }
                        "html" => (200, "<html><body>not an api</body></html>"),
                        _ => (404, r#"{"error":{"message":"not found"}}"#),
                    };
                    let response = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(response.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        (format!("http://127.0.0.1:{port}/v1"), seen)
    }
    #[tokio::test]
    async fn public_catalog_with_a_bad_key_is_invalid() {
        let (base, _seen) = mock("public").await;
        let verdict = test_openai_generic("Bad-Key", Some(&base), None)
            .await
            .unwrap();
        assert!(
            !verdict.valid,
            "public catalog must not vouch for the key: {verdict:?}"
        );
        assert_eq!(verdict.status_code, Some(401));
        assert!(
            verdict.message.to_lowercase().contains("invalid api key"),
            "{}",
            verdict.message
        );
    }
    #[tokio::test]
    async fn public_catalog_with_a_good_key_is_valid() {
        let (base, _seen) = mock("public").await;
        let verdict = test_openai_generic("Good-Key", Some(&base), None)
            .await
            .unwrap();
        assert!(verdict.valid, "{verdict:?}");
    }
    #[tokio::test]
    async fn gated_catalog_proves_the_key_without_spending_tokens() {
        let (base, seen) = mock("gated").await;
        let verdict = test_openai_generic("Good-Key", Some(&base), None)
            .await
            .unwrap();
        assert!(verdict.valid, "{verdict:?}");
        let requests = seen.lock().unwrap();
        assert!(
            !requests.iter().any(|r| r.contains("/chat/completions")),
            "no completion probe expected: {requests:?}"
        );
    }
    #[tokio::test]
    async fn html_behind_the_base_url_is_invalid() {
        let (base, _seen) = mock("html").await;
        let verdict = test_openai_generic("Good-Key", Some(&base), None)
            .await
            .unwrap();
        assert!(
            !verdict.valid,
            "200 HTML must not count as an API: {verdict:?}"
        );
        assert!(
            verdict
                .message
                .to_lowercase()
                .contains("not an openai-compatible endpoint"),
            "{}",
            verdict.message
        );
    }
}
