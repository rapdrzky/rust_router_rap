use engine::SharedState;
use engine::money::{TokenCounts, cost_micro_usd};
use futures_util::StreamExt;
use serde_json::json;
pub(super) async fn mock_stream(
    model: &str,
    provider_name: &str,
) -> futures_util::stream::BoxStream<'static, Result<String, anyhow::Error>> {
    let chunks = vec![
        json!({"id": "chatcmpl-mock", "object": "chat.completion.chunk", "created": chrono::Utc::now().timestamp() as u64, "model": model,
               "choices": [{"index": 0, "delta": {"role": "assistant", "content": "Mock stream "}, "finish_reason": null}]}).to_string(),
        json!({"id": "chatcmpl-mock", "object": "chat.completion.chunk", "created": chrono::Utc::now().timestamp() as u64, "model": model,
               "choices": [{"index": 0, "delta": {"content": format!("from {}", provider_name)}, "finish_reason": null}]}).to_string(),
        json!({"id": "chatcmpl-mock", "object": "chat.completion.chunk", "created": chrono::Utc::now().timestamp() as u64, "model": model,
               "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
               "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}}).to_string(),
    ];
    let stream =
        futures_util::stream::iter(chunks.into_iter().map(|c| Ok(format!("data: {}\n\n", c))))
            .then(|c| async move {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                c
            })
            .chain(futures_util::stream::once(async {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                Ok("data: [DONE]\n\n".to_string())
            }));
    Box::pin(stream)
}
/// One provider attempt in a fallback chain. Only these fields are persisted
/// (and later published), never a raw upstream error message.
#[derive(Clone, Debug)]
pub(super) struct Attempt {
    pub provider: String,
    pub outcome: &'static str,
    pub status: Option<u16>,
}

pub(super) type AttemptLog = std::sync::Arc<std::sync::Mutex<Vec<Attempt>>>;

/// Renders the collected attempts as a sanitized JSON array.
pub(super) fn attempts_json(log: &AttemptLog) -> Option<String> {
    let list = log.lock().ok()?;
    if list.is_empty() {
        return None;
    }
    let items: Vec<serde_json::Value> = list
        .iter()
        .map(|attempt| {
            json!({
                "provider": attempt.provider,
                "outcome": attempt.outcome,
                "status": attempt.status,
            })
        })
        .collect();
    Some(serde_json::Value::Array(items).to_string())
}

#[allow(clippy::too_many_arguments)]
pub(super) struct UsageRecord {
    pub engine: std::sync::Arc<crate::router::RoutingEngine>,
    pub model_requested: String,
    pub model_actual: String,
    pub provider_name: String,
    pub provider_id: Option<String>,
    pub tokens: crate::providers::UsageTokens,
    pub usage_estimated: bool,
    pub quota_lease: Option<std::sync::Arc<engine::auth::QuotaLease>>,
    pub latency_ms: i64,
    pub ttft_ms: Option<i64>,
    pub status_code: i64,
    pub error_message: Option<String>,
    pub client_name: String,
    pub key_id: Option<String>,
    pub key_masked: Option<String>,
    pub client_ip: Option<String>,
    pub user_ip: Option<String>,
    pub connection: Option<String>,
    pub is_stream: bool,
    pub tag: Option<String>,
    /// Sanitized JSON snapshot of the fallback chain, built with
    /// [`attempts_json`]. `None` for cache hits and rows without attempts.
    pub attempts: Option<String>,
}
pub(super) async fn log_usage(pool: &SharedState, rec: UsageRecord) -> Result<(), sqlx::Error> {
    let provider = rec.provider_name.as_str();
    let bare = |m: &str| -> String {
        if provider == "cache" {
            return match m.split_once('/') {
                Some((_, base)) => base.to_string(),
                None => m.to_string(),
            };
        }
        match (provider, m.split_once('/')) {
            (p, Some((prefix, base))) if !p.is_empty() && prefix == p => base.to_string(),
            _ => m.to_string(),
        }
    };
    let model_req = bare(&rec.model_requested);
    let model_act = bare(&rec.model_actual);
    let id = engine::domain::ids::new_id();
    let timestamp = engine::domain::time::now_wib();
    let client: Option<&str> = match rec.client_name.as_str() {
        "anonymous" | "cache" | "unknown" | "" => None,
        c => Some(c),
    };
    let client_region = engine::domain::geo::cached_region(rec.user_ip.as_deref())
        .or_else(|| engine::domain::geo::cached_region(rec.client_ip.as_deref()));
    let row_cost = if provider == "cache" || rec.tokens.total() == 0 {
        0
    } else if let Some(provider_id) = rec.provider_id.as_deref().filter(|id| !id.is_empty()) {
        rec.engine
            .price_for(provider_id, &model_act, &timestamp)
            .await
            .map(|prices| {
                cost_micro_usd(
                    TokenCounts {
                        prompt: rec.tokens.prompt,
                        cached: rec.tokens.cached,
                        completion: rec.tokens.completion,
                        reasoning: rec.tokens.reasoning,
                    },
                    prices,
                )
            })
            .unwrap_or(0)
    } else {
        0
    };
    let row = store::db::UsageRow {
        id: id.clone(),
        timestamp: timestamp.clone(),
        model_requested: model_req.clone(),
        model_actual: model_act.clone(),
        provider_name: provider.to_string(),
        provider_id: rec.provider_id.clone(),
        prompt_tokens: rec.tokens.prompt,
        completion_tokens: rec.tokens.completion,
        cached_tokens: rec.tokens.cached,
        reasoning_tokens: rec.tokens.reasoning,
        cost_micro_usd: row_cost,
        usage_estimated: rec.usage_estimated as i64,
        quota_lease: rec.quota_lease.clone(),
        latency_ms: rec.latency_ms,
        ttft_ms: rec.ttft_ms,
        status_code: rec.status_code,
        error_message: rec.error_message.clone(),
        client_name: client.map(str::to_string),
        key_id: rec.key_id.clone(),
        client_ip: rec.client_ip.clone(),
        user_ip: rec.user_ip.clone(),
        connection: rec.connection.clone(),
        is_stream: rec.is_stream as i64,
        client_region: client_region.clone(),
        tag: rec.tag.clone(),
        attempts: rec.attempts.clone(),
    };
    store::db::usage_ingest(pool, row).await?;
    if provider != "cache"
        && let Some(kid) = rec.key_id.clone()
    {
        engine::auth::add_token_usage(pool, kid, rec.tokens.total()).await;
    }
    let key_masked: Option<String> = rec
        .key_masked
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    if rec.status_code >= 400 {
        let title = match rec.status_code {
            429 => "Request rate limited",
            401 | 403 => "Request rejected",
            500..=599 => "Upstream failed",
            _ => "Request failed",
        };
        let mut body = format!("{model_req} via {provider}. HTTP {}", rec.status_code);
        if let Some(message) = rec.error_message.as_deref().filter(|v| !v.is_empty()) {
            body.push_str(". ");
            body.push_str(&message.chars().take(400).collect::<String>());
        }
        let severity = if rec.status_code >= 500 {
            store::notifications::SEV_ALERT
        } else {
            store::notifications::SEV_WARN
        };
        let notification =
            store::notifications::NewNotification::new("request", severity, title, body)
                .link("fetching")
                .meta(json!({
                    "usage_id": id,
                    "provider": provider,
                    "model": model_req,
                    "status_code": rec.status_code,
                    "key_id": rec.key_id,
                }));
        if let Err(e) = store::notifications::create(pool.as_ref(), &notification).await {
            tracing::warn!("request notification failed: {e}");
        }
    }
    engine::domain::events::publish(engine::domain::events::UsageEvent {
        id: id.clone(),
        timestamp,
        model_requested: model_req,
        model_actual: model_act,
        provider_name: provider.to_string(),
        prompt_tokens: rec.tokens.prompt,
        completion_tokens: rec.tokens.completion,
        cached_tokens: rec.tokens.cached,
        latency_ms: rec.latency_ms,
        ttft_ms: rec.ttft_ms,
        status_code: rec.status_code,
        error_message: rec.error_message,
        client_name: client.map(|c| c.to_string()),
        client_ip: rec.client_ip,
        user_ip: rec.user_ip,
        client_region,
        connection: rec.connection,
        is_stream: rec.is_stream as i64,
        usage_estimated: rec.usage_estimated as i64,
        key_masked,
        key_id: rec.key_id,
    });
    Ok(())
}
