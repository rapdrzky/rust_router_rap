use super::{AppState, usage, usage::log_usage};
use axum::{
    body::Body,
    extract::Json,
    http::{HeaderName, StatusCode, header},
    response::{IntoResponse, Response},
};
use engine::auth::KeyInfo;
use engine::domain::types::ChatCompletionRequest;
use serde_json::json;
pub(super) fn cache_key(
    key_policy: Option<&KeyInfo>,
    payload: &ChatCompletionRequest,
    bypass: bool,
    routing: &str,
    generation: u64,
) -> Option<String> {
    use sha2::{Digest, Sha256};
    let k = key_policy.filter(|_| !bypass)?;
    if payload
        .temperature
        .is_some_and(|temperature| temperature != 0.0)
    {
        return None;
    }
    let full = serde_json::to_vec(payload).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(k.id.as_bytes());
    hasher.update(&full);
    hasher.update(routing.as_bytes());
    hasher.update(generation.to_le_bytes());
    Some(hex::encode(hasher.finalize()))
}
#[allow(clippy::too_many_arguments)]
pub(super) async fn serve_cached(
    state: &AppState,
    key: &str,
    key_policy: Option<&KeyInfo>,
    payload: &ChatCompletionRequest,
    client_ip: Option<&str>,
    user_ip: Option<&str>,
    start: std::time::Instant,
    tag: Option<&str>,
) -> Option<Response> {
    let owning_key = key_policy.map(|k| k.id.as_str())?;
    let (response_json, kind, pt, ct, cached, stored_model) =
        sqlx::query_as::<_, (String, String, i64, i64, i64, Option<String>)>(
            "SELECT response_json, COALESCE(response_kind, 'json'), prompt_tokens, \
                    completion_tokens, cached_tokens, model_actual \
             FROM response_cache WHERE key = ? AND key_id = ? \
               AND expires_at > CURRENT_TIMESTAMP",
        )
        .bind(key)
        .bind(owning_key)
        .fetch_optional(&*state.pool)
        .await
        .ok()??;
    let elapsed_us = start.elapsed().as_micros();
    let latency = std::cmp::max(1, ((elapsed_us + 500) / 1000) as i64);
    let is_sse = kind == "sse";
    if is_sse != payload.stream {
        return None;
    }
    let model_actual = stored_model.unwrap_or_else(|| payload.model.clone());
    let (model_actual, response) = if is_sse {
        let body = Body::from_stream(futures_util::stream::once(async move {
            Ok::<bytes::Bytes, std::convert::Infallible>(bytes::Bytes::from(response_json))
        }));
        tracing::info!(
            "Cache HIT (SSE replay) for model '{}' key={} ({} prompt tokens, {} completion tokens)",
            payload.model,
            &key[..12.min(key.len())],
            pt,
            ct
        );
        let headers = [
            (header::CONTENT_TYPE, "text/event-stream"),
            (HeaderName::from_static("x-cache"), "HIT"),
        ];
        (
            model_actual.clone(),
            (StatusCode::OK, headers, body).into_response(),
        )
    } else {
        let mut value = serde_json::from_str::<serde_json::Value>(&response_json).ok()?;
        if let Some(usage) = value.get_mut("usage") {
            usage["cached_tokens"] = json!(cached);
        }
        tracing::info!(
            "Cache HIT for model '{}' key={} ({} prompt tokens)",
            payload.model,
            &key[..12.min(key.len())],
            pt
        );
        let headers = [
            (header::CONTENT_TYPE, "application/json"),
            (HeaderName::from_static("x-cache"), "HIT"),
        ];
        (
            model_actual,
            (StatusCode::OK, headers, Json(value)).into_response(),
        )
    };
    let (cname, ckey) = match key_policy {
        Some(k) => (k.name.clone(), Some(k.id.clone())),
        None => ("unknown".to_string(), None),
    };
    let ckey_masked = key_policy.and_then(|k| k.key_prefix.clone());
    let pool = state.pool.clone();
    let engine = state.engine.clone();
    let key = key.to_string();
    let model_req = payload.model.clone();
    let tag = tag.map(str::to_string);
    let client_ip = client_ip.map(str::to_string);
    let user_ip = user_ip.map(str::to_string);
    tokio::spawn(async move {
        let _ = sqlx::query("UPDATE response_cache SET last_used_at = CURRENT_TIMESTAMP, hit_count = hit_count + 1 WHERE key = ?")
            .bind(&key).execute(&*pool).await;
        let _ = log_usage(
            &pool,
            usage::UsageRecord {
                engine,
                model_requested: model_req,
                model_actual: model_actual.clone(),
                provider_name: "cache".to_string(),
                provider_id: None,
                tokens: crate::providers::UsageTokens {
                    prompt: pt,
                    completion: ct,
                    cached,
                    ..Default::default()
                },
                usage_estimated: false,
                quota_lease: None,
                latency_ms: latency,
                ttft_ms: None,
                status_code: 200,
                error_message: None,
                client_name: cname,
                key_id: ckey,
                key_masked: ckey_masked,
                client_ip,
                user_ip,
                connection: None,
                is_stream: is_sse,
                tag,
                attempts: None,
            },
        )
        .await;
    });
    Some(response)
}
#[cfg(test)]
mod tests {
    use super::cache_key;
    use engine::auth::KeyInfo;
    use engine::domain::types::{ChatCompletionRequest, Message};
    use serde_json::json;
    fn key() -> KeyInfo {
        KeyInfo {
            id: "key-1".into(),
            name: "test".into(),
            daily_quota: None,
            expires_at: None,
            token_limit: None,
            rpm: None,
            concurrency: None,
            providers: vec![],
            models: vec![],
            key_prefix: None,
            sealed: false,
        }
    }
    fn request(content: &str) -> ChatCompletionRequest {
        ChatCompletionRequest {
            model: "model-a".into(),
            messages: vec![Message {
                role: "user".into(),
                content: json!(content),
                ..Default::default()
            }],
            temperature: Some(0.0),
            ..Default::default()
        }
    }
    #[test]
    fn cache_key_requires_key_and_respects_bypass() {
        let req = request("hello");
        let policy = key();
        assert!(cache_key(None, &req, false, "p1", 0).is_none());
        assert!(cache_key(Some(&policy), &req, true, "p1", 0).is_none());
        assert!(cache_key(Some(&policy), &req, false, "p1", 0).is_some());
    }
    #[test]
    fn cache_key_rejects_a_nonzero_temperature() {
        let mut req = request("hello");
        req.temperature = Some(1.0);
        assert!(cache_key(Some(&key()), &req, false, "p1", 0).is_none());
        req.temperature = Some(0.0);
        assert!(cache_key(Some(&key()), &req, false, "p1", 0).is_some());
    }
    #[test]
    fn cache_key_changes_for_payload_or_route() {
        let policy = key();
        let first = cache_key(Some(&policy), &request("hello"), false, "p1", 0).unwrap();
        let same = cache_key(Some(&policy), &request("hello"), false, "p1", 0).unwrap();
        let content = cache_key(Some(&policy), &request("goodbye"), false, "p1", 0).unwrap();
        let route = cache_key(Some(&policy), &request("hello"), false, "p2", 0).unwrap();
        let generation = cache_key(Some(&policy), &request("hello"), false, "p1", 1).unwrap();
        assert_eq!(first, same);
        assert_ne!(first, content);
        assert_ne!(first, route);
        assert_ne!(
            first, generation,
            "a bumped generation must miss the old rows"
        );
    }
}
