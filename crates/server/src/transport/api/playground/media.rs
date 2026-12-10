use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::json;
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SpeechRequest {
    pub model: String,
    pub input: String,
    pub voice: String,
    pub format: String,
}
pub async fn playground_speech(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(req): Json<SpeechRequest>,
) -> Response {
    let model = req.model.trim().to_string();
    let text = req.input.trim().to_string();
    if model.is_empty() {
        return bad_request("playground_speech_model_required", "model is required");
    }
    if text.is_empty() {
        return bad_request("playground_speech_input_required", "input is required");
    }
    let key_policy = match super::key_policy_for(&state.pool, &headers).await {
        Ok(policy) => policy,
        Err(resp) => return resp,
    };
    let _lease = match providers::proxy::admit_playground(&state, &key_policy, &model).await {
        Ok(lease) => lease,
        Err(resp) => return resp,
    };
    let resolved = match state.engine.resolve_chain(&model).await {
        Ok(entry) => entry,
        Err(e) => {
            tracing::warn!("playground speech routing failed: {e}");
            return bad_request("playground_speech_routing_failed", "Routing failed");
        }
    };
    let mut chain = resolved.providers;
    if let Some(denied) =
        providers::proxy::scope_filter(&state, &key_policy, &mut chain, &model).await
    {
        return denied;
    }
    let provider = match chain.first() {
        Some(p) => p.clone(),
        None => {
            return bad_request(
                "playground_speech_no_provider",
                "no provider serves that model",
            );
        }
    };
    if !provider.provider_type.starts_with("openai") {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "playground_speech_not_supported",
                format!(
                    "provider '{}' ({}) does not serve the speech API; route this to an OpenAI-compatible provider",
                    provider.name, provider.provider_type
                ),
            ),
        )
            .into_response();
    }
    let upstream_model = state
        .engine
        .map_model(provider.id.clone(), &model)
        .await
        .unwrap_or_else(|| {
            model
                .split_once('/')
                .map(|(_, rest)| rest.to_string())
                .unwrap_or_else(|| model.clone())
        });
    let base = providers::providers::normalize_base_url(
        provider.base_url.as_deref(),
        providers::providers::openai_generic::DEFAULT_BASE_URL,
    );
    let endpoint = format!("{base}/v1/audio/speech");
    let key = state.engine.upstream_key_for(&provider).await;
    let egress = state.engine.egress_proxy_for(&provider).await;
    let ctx = providers::providers::UpstreamCtx::from_provider(&provider);
    let mut body = json!({
        "model": upstream_model,
        "input": text,
        "response_format": if req.format.trim().is_empty() { "mp3" } else { req.format.trim() },
    });
    if !req.voice.trim().is_empty() {
        body["voice"] = json!(req.voice.trim());
    }
    let client = match providers::providers::client(
        providers::providers::ClientBound::Total(120),
        egress.as_ref(),
    ) {
        Ok(c) => c,
        Err(e) => {
            return crate::transport::api::internal_error("playground speech", e);
        }
    };
    let mut call = client
        .post(&endpoint)
        .header("authorization", format!("Bearer {key}"))
        .header("content-type", "application/json")
        .json(&body);
    for (name, value) in ctx.headers.iter() {
        let lower = name.to_ascii_lowercase();
        if lower == "authorization" || lower == "content-type" || lower == "host" {
            continue;
        }
        call = call.header(name.as_str(), value.as_str());
    }
    let upstream = match call.send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("playground speech upstream unreachable: {e}");
            return (
                StatusCode::BAD_GATEWAY,
                engine::errors::body(
                    "playground_speech_upstream_unreachable",
                    "speech upstream unreachable",
                ),
            )
                .into_response();
        }
    };
    let status = upstream.status();
    let content_type = upstream
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("audio/mpeg")
        .to_string();
    if !status.is_success() {
        let detail = upstream.text().await.unwrap_or_default();
        let detail: String = detail.chars().take(500).collect();
        return (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": {
                    "code": "playground_speech_upstream_error",
                    "message": format!("speech upstream HTTP {}: {}", status.as_u16(), detail),
                },
            })),
        )
            .into_response();
    }
    let stream = upstream.bytes_stream();
    let mut response = Response::new(axum::body::Body::from_stream(stream));
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_str(&content_type)
            .unwrap_or_else(|_| axum::http::HeaderValue::from_static("audio/mpeg")),
    );
    response
}
fn bad_request(code: &str, message: &str) -> Response {
    (StatusCode::BAD_REQUEST, engine::errors::body(code, message)).into_response()
}
