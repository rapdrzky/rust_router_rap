mod anthropic_sse;
mod cache;
mod execute;
mod footer;
mod guards;
mod usage;
use crate::router::RoutingEngine;
use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use engine::domain::types::{ChatCompletionRequest, Message, OutputTokenField};
use engine::{SharedState, forwarded_client_ip, resolve_client_ip};
use execute::{ExecOutcome, execute_provider};
use futures_util::StreamExt;
use guards::{
    ActiveRequestGuard, CapturedTtft, CapturedUsage, KeepAlive, ReleaseGuard, StreamLogGuard,
    acquire_cache_flight,
};
use serde::Serialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock, Semaphore};
use tracing::Instrument;
use usage::{log_usage, mock_stream};
/// Time to first upstream response byte. `send_with_retry` moves the cell to
/// `Dispatched` as the request leaves this gateway, and the first response byte
/// settles it on the elapsed milliseconds.
#[derive(Debug, Clone, Copy)]
pub enum TtftSample {
    Unsent,
    Dispatched(std::time::Instant),
    Done(i64),
}
pub type TtftProbe = Arc<std::sync::Mutex<TtftSample>>;
pub fn ttft_ms(sample: TtftSample) -> Option<i64> {
    match sample {
        TtftSample::Unsent | TtftSample::Dispatched(_) => None,
        TtftSample::Done(ms) => Some(ms),
    }
}
pub const MAX_REQUEST_BODY_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_CACHED_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
pub const STATUS_CLIENT_ABORT: i64 = 499;
pub struct AppState {
    pub pool: SharedState,
    pub engine: Arc<RoutingEngine>,
    pub active_requests: ActiveRequests,
    pub cache_flights: CacheFlights,
}
pub type ActiveRequests = Arc<RwLock<Vec<ActiveRequest>>>;

fn set_route_header(response: &mut Response, route: &str) {
    if let Ok(value) = axum::http::HeaderValue::from_str(route) {
        response.headers_mut().insert(
            axum::http::HeaderName::from_static("x-raprouter-route"),
            value,
        );
    }
}
pub type CacheFlights = Arc<Mutex<HashMap<String, Arc<Semaphore>>>>;
static NEXT_ACTIVE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
pub fn next_active_id() -> u64 {
    NEXT_ACTIVE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
type ModelRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);
type ProviderModels = Vec<(String, Option<String>, Option<String>, Option<String>)>;
static NEXT_REQUEST_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
pub fn next_request_id() -> u64 {
    NEXT_REQUEST_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
#[derive(Clone, Serialize)]
pub struct ActiveRequest {
    pub id: u64,
    pub client_name: String,
    pub provider_name: String,
    pub model: String,
    pub started_at: String,
    pub started_at_ms: i64,
    pub key_id: Option<String>,
}
impl Clone for AppState {
    fn clone(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            engine: self.engine.clone(),
            active_requests: self.active_requests.clone(),
            cache_flights: self.cache_flights.clone(),
        }
    }
}
pub async fn chat_handler(
    State(state): State<AppState>,
    key_policy: Option<axum::Extension<engine::auth::KeyInfo>>,
    axum::extract::ConnectInfo(addr): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
    Json(payload): Json<ChatCompletionRequest>,
) -> impl IntoResponse {
    let bypass = cache_bypass_from(&headers, &query);
    handle_chat_with_bypass(
        state,
        key_policy.map(|e| e.0),
        Some(resolve_client_ip(&headers, &addr)),
        forwarded_client_ip(&headers, &addr),
        payload,
        bypass,
        request_tag(&headers),
    )
    .await
}
/// Request analytics label from `X-Raprouter-Tag`. Deliberately narrow:
/// 64 bytes, printable, no control characters, so one client cannot forge
/// unbounded analytics dimensions or inject into logs.
const MAX_TAG_BYTES: usize = 64;
fn request_tag(headers: &axum::http::HeaderMap) -> Option<String> {
    let raw = headers.get("x-raprouter-tag")?.to_str().ok()?.trim();
    let ok = !raw.is_empty()
        && raw.len() <= MAX_TAG_BYTES
        && raw
            .chars()
            .all(|c| c.is_ascii_graphic() && c != ',' && c != '"');
    ok.then(|| raw.to_string())
}
fn cache_bypass_from(
    headers: &axum::http::HeaderMap,
    query: &std::collections::HashMap<String, String>,
) -> bool {
    if headers.contains_key("x-no-cache") {
        return true;
    }
    matches!(
        query.get("no_cache").map(|v| v.as_str()),
        Some("1") | Some("true") | Some("yes")
    )
}
pub async fn list_models_v1(
    State(state): State<AppState>,
    key_policy: Option<axum::Extension<engine::auth::KeyInfo>>,
) -> Response {
    let policy = key_policy.map(|e| e.0);
    let scoped = policy
        .as_ref()
        .is_some_and(|k| !k.providers.is_empty() || !k.models.is_empty());
    if !scoped {
        let cached = state.engine.advertised_models().await;
        if let Some(body) = cached
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&body)
        {
            return Json(v).into_response();
        }
    }
    let allowed_providers: Option<HashSet<String>> = policy
        .as_ref()
        .filter(|k| !k.providers.is_empty())
        .map(|k| k.providers.iter().cloned().collect());
    let allowed_models: Option<HashSet<String>> = policy
        .as_ref()
        .filter(|k| !k.models.is_empty())
        .map(|k| k.models.iter().cloned().collect());
    let providers = state.engine.get_all_providers().await;
    let mut models = Vec::new();
    // One query for every provider; a per-provider SELECT is N+1 on the model list.
    let all_models: Vec<ModelRow> = match sqlx::query_as(
        "SELECT provider_id, model_id, display_name, alias, clone_of FROM provider_models \
             WHERE enabled = 1 AND (is_valid = 1 OR clone_of IS NOT NULL)",
    )
    .fetch_all(&*state.pool)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!("listing /v1/models failed: {e}");
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "The model catalog is temporarily unavailable",
                "api_error",
                Some("catalog_unavailable"),
            );
        }
    };
    let mut by_provider: HashMap<String, ProviderModels> = HashMap::new();
    for (pid, mid, display_name, alias, clone_of) in all_models {
        by_provider
            .entry(pid)
            .or_default()
            .push((mid, display_name, alias, clone_of));
    }
    for p in &providers {
        if let Some(allowed) = &allowed_providers
            && !allowed.contains(&p.id)
        {
            continue;
        }
        let db_models = by_provider.remove(&p.id).unwrap_or_default();
        for (mid, display_name, alias, clone_of) in db_models {
            if clone_of.is_some()
                && state
                    .engine
                    .clone_name_for(p.id.clone(), &mid)
                    .await
                    .is_none()
            {
                continue;
            }
            let root = clone_of.clone().unwrap_or_else(|| mid.clone());
            let id = alias
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&mid);
            let label = display_name
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| mid.clone());
            let advertised = format!("{}/{}", p.name, id);
            if let Some(allowed) = &allowed_models
                && !model_in_allowed(allowed, &advertised, &root)
            {
                continue;
            }
            models.push(json!({
                "id": advertised,
                "object": "model",
                "created": chrono::Utc::now().timestamp() as u64,
                "owned_by": p.name,
                "root": root,
                "display_name": label
            }));
        }
    }
    let body = json!({ "object": "list", "data": models });
    if !scoped {
        let rendered = serde_json::to_string(&body).unwrap_or_default();
        state.engine.set_advertised_models(rendered).await;
    }
    Json(body).into_response()
}
fn model_in_allowed(allowed: &HashSet<String>, advertised: &str, root: &str) -> bool {
    let advertised_bare = advertised.rsplit('/').next().unwrap_or(advertised);
    let root_bare = root.rsplit('/').next().unwrap_or(root);
    allowed.iter().any(|a| {
        let a_bare = a.rsplit('/').next().unwrap_or(a);
        a == advertised || a_bare == advertised_bare || a == root || a_bare == root_bare
    })
}
fn anthropic_error(status: StatusCode, message: &str) -> Response {
    let kind = match status.as_u16() {
        400 | 422 => "invalid_request_error",
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        413 => "request_too_large",
        429 => "rate_limit_error",
        503 | 529 => "overloaded_error",
        _ => "api_error",
    };
    (
        status,
        Json(json!({
            "type": "error",
            "error": { "type": kind, "message": message }
        })),
    )
        .into_response()
}
async fn anthropic_error_from_response(resp: Response) -> Response {
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
        .await
        .unwrap_or_default();
    let message = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .and_then(|message| message.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("upstream returned {status}"));
    // 4xx bodies are the caller's own problem and safe to explain; 5xx text
    // can expose provider internals, so never relay it.
    let message = if status.is_server_error() {
        "The upstream provider failed; retry shortly".to_string()
    } else {
        message
    };
    anthropic_error(status, &message)
}
/// Upstreams routinely omit `usage` or `finish_reason`, which the chat path
/// already tolerates. Fill those gaps before the strict deserialisation the
/// Anthropic envelope needs, without loosening the response model itself.
fn anthropic_completion_from_json(
    mut value: serde_json::Value,
) -> Option<engine::domain::types::ChatCompletionResponse> {
    let object = value.as_object_mut()?;
    if !object
        .get("usage")
        .is_some_and(serde_json::Value::is_object)
    {
        object.insert(
            "usage".to_string(),
            json!({ "prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0 }),
        );
    }
    if let Some(choices) = object
        .get_mut("choices")
        .and_then(serde_json::Value::as_array_mut)
    {
        for choice in choices {
            let Some(choice) = choice.as_object_mut() else {
                continue;
            };
            if !choice
                .get("finish_reason")
                .is_some_and(serde_json::Value::is_string)
            {
                choice.insert("finish_reason".to_string(), json!("stop"));
            }
        }
    }
    serde_json::from_value(value).ok()
}
fn anthropic_completion_from_bytes(
    bytes: &[u8],
) -> Option<engine::domain::types::ChatCompletionResponse> {
    anthropic_completion_from_json(serde_json::from_slice(bytes).ok()?)
}
/// A success response without SSE framing still has to reach an Anthropic
/// client as an Anthropic object; anything unrecognisable becomes api_error
/// instead of leaking the upstream body.
async fn anthropic_message_from_body(resp: Response) -> Response {
    let (parts, body) = resp.into_parts();
    let bytes = match axum::body::to_bytes(body, MAX_CACHED_RESPONSE_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return anthropic_error(
                StatusCode::BAD_GATEWAY,
                "The upstream response could not be read",
            );
        }
    };
    match anthropic_completion_from_bytes(&bytes) {
        Some(completion) => (
            parts.status,
            Json(engine::domain::types::openai_to_anthropic_response(
                &completion,
            )),
        )
            .into_response(),
        None => anthropic_error(
            StatusCode::BAD_GATEWAY,
            "The upstream provider answered the stream request without a completion",
        ),
    }
}
pub async fn messages_handler(
    State(state): State<AppState>,
    key_policy: Option<axum::Extension<engine::auth::KeyInfo>>,
    axum::extract::ConnectInfo(addr): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
    Json(req): Json<engine::domain::types::AnthropicMessagesRequest>,
) -> Response {
    let anthropic_shape = req.stream;
    let requested_model = req.model.clone();
    let payload = engine::domain::types::anthropic_to_openai_request(&req);
    let bypass = cache_bypass_from(&headers, &query);
    let resp = handle_chat_with_bypass(
        state,
        key_policy.map(|e| e.0),
        Some(resolve_client_ip(&headers, &addr)),
        forwarded_client_ip(&headers, &addr),
        payload,
        bypass,
        request_tag(&headers),
    )
    .await;
    if anthropic_shape {
        let is_sse = resp
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream"));
        if resp.status().is_success() && is_sse {
            return anthropic_sse::wrap(resp, requested_model);
        }
        if resp.status().is_success() {
            // The caller asked for a stream but the upstream answered with one
            // plain JSON body. Convert it to the Anthropic message shape rather
            // than relaying raw OpenAI JSON.
            return anthropic_message_from_body(resp).await;
        }
        return anthropic_error_from_response(resp).await;
    }
    if !resp.status().is_success() {
        return anthropic_error_from_response(resp).await;
    }
    let (parts, body) = resp.into_parts();
    let bytes = match axum::body::to_bytes(body, 10 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    match anthropic_completion_from_bytes(&bytes) {
        Some(completion) => {
            let wrapped = engine::domain::types::openai_to_anthropic_response(&completion);
            (parts.status, Json(wrapped)).into_response()
        }
        None => axum::http::Response::from_parts(parts, axum::body::Body::from(bytes)),
    }
}
#[cfg(any(test, feature = "test-support"))]
pub async fn handle_chat(
    state: AppState,
    key_policy: Option<engine::auth::KeyInfo>,
    client_ip: Option<String>,
    payload: ChatCompletionRequest,
) -> Response {
    handle_chat_with_bypass(state, key_policy, client_ip, None, payload, false, None).await
}
pub async fn handle_chat_with_bypass(
    state: AppState,
    key_policy: Option<engine::auth::KeyInfo>,
    client_ip: Option<String>,
    user_ip: Option<String>,
    payload: ChatCompletionRequest,
    bypass_cache_requested: bool,
    tag: Option<String>,
) -> Response {
    let client_name = key_policy
        .as_ref()
        .map(|k| k.name.clone())
        .unwrap_or_else(|| "unknown".to_string());
    handle_chat_as(
        state,
        key_policy,
        client_ip,
        user_ip,
        payload,
        bypass_cache_requested,
        client_name,
        tag,
    )
    .await
}
/// Single entry point shared by the data plane, the playground and tests;
/// a parameter struct would only move the same eight values around.
#[allow(clippy::too_many_arguments)]
pub async fn handle_chat_as(
    state: AppState,
    key_policy: Option<engine::auth::KeyInfo>,
    client_ip: Option<String>,
    user_ip: Option<String>,
    payload: ChatCompletionRequest,
    bypass_cache_requested: bool,
    client_name: String,
    tag: Option<String>,
) -> Response {
    let start = std::time::Instant::now();
    if let Some(ip) = &client_ip {
        engine::domain::geo::prefetch_region(ip, Some(&state.pool));
    }
    if let Some(ip) = &user_ip {
        engine::domain::geo::prefetch_region(ip, Some(&state.pool));
    }
    let model_name = payload.model.clone();
    let (timeout_secs, stream_timeout) = store::gateway_settings::timeouts(&state.pool).await;
    let span = tracing::info_span!("request", id = crate::proxy::next_request_id());
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        handle_chat_inner(
            state,
            key_policy,
            client_ip,
            user_ip,
            payload,
            start,
            client_name,
            bypass_cache_requested,
            tag,
        )
        .instrument(span),
    )
    .await;
    match result {
        Ok(response) => {
            if let Some(secs) = stream_timeout {
                let is_sse = response
                    .headers()
                    .get(axum::http::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.starts_with("text/event-stream"));
                if is_sse {
                    let deadline =
                        tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
                    let (parts, body) = response.into_parts();
                    return axum::response::Response::from_parts(
                        parts,
                        deadline_body(body, deadline),
                    );
                }
            }
            response
        }
        Err(_) => {
            tracing::error!(
                "Request timed out after {}s for model '{}'",
                timeout_secs,
                model_name
            );
            (
                StatusCode::GATEWAY_TIMEOUT,
                Json(json!({
                    "error": {
                        "message": format!("Request exceeded {}s limit", timeout_secs),
                        "type": "timeout_error",
                        "code": "request_timeout"
                    }
                })),
            )
                .into_response()
        }
    }
}
const OUTPUT_TOKEN_CEILING: i64 = 131_072;
fn deadline_body(body: axum::body::Body, deadline: tokio::time::Instant) -> axum::body::Body {
    let stream = body.into_data_stream();
    axum::body::Body::from_stream(futures_util::stream::unfold(
        (stream, deadline),
        |(mut stream, deadline)| async move {
            match tokio::time::timeout_at(deadline, stream.next()).await {
                Ok(Some(Ok(chunk))) => Some((Ok::<_, std::io::Error>(chunk), (stream, deadline))),
                Ok(Some(Err(err))) => Some((Err(std::io::Error::other(err)), (stream, deadline))),
                Ok(None) => None,
                Err(_) => Some((
                    Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "stream deadline exceeded",
                    )),
                    (stream, deadline),
                )),
            }
        },
    ))
}
/// Fields the Anthropic adapter cannot translate. Returning a clear client
/// error is better than silently dropping behavior the caller asked for.
fn anthropic_unsupported_parameter(req: &ChatCompletionRequest) -> Option<&'static str> {
    if req
        .response_format
        .as_ref()
        .and_then(|value| value["type"].as_str())
        .is_some_and(|kind| kind != "text")
    {
        return Some("response_format");
    }
    if req.extra.contains_key("reasoning_effort") {
        return Some("reasoning_effort");
    }
    if req.frequency_penalty.is_some_and(|value| value != 0.0) {
        return Some("frequency_penalty");
    }
    if req.presence_penalty.is_some_and(|value| value != 0.0) {
        return Some("presence_penalty");
    }
    if req.seed.is_some() {
        return Some("seed");
    }
    if req
        .n
        .as_ref()
        .and_then(serde_json::Value::as_i64)
        .is_some_and(|value| value != 1)
    {
        return Some("n");
    }
    None
}

fn normalize_output_token_cap(req: &mut ChatCompletionRequest, context: Option<i64>) {
    let limit = context
        .filter(|&c| c > 0)
        .map(|c| c.min(OUTPUT_TOKEN_CEILING))
        .unwrap_or(OUTPUT_TOKEN_CEILING);

    // `max_completion_tokens` (OpenAI's newer spelling) and `max_tokens` are
    // both accepted, but adapters only read `max_tokens`; fold whichever the
    // client sent into the typed field and drop the flattened duplicates so
    // serialization cannot emit the same JSON key twice.
    let from_completion = req
        .extra
        .remove("max_completion_tokens")
        .and_then(|value| value.as_i64())
        .filter(|value| *value >= 1);
    let from_extra = req
        .extra
        .remove("max_tokens")
        .and_then(|value| value.as_i64())
        .filter(|value| *value >= 1);

    let (chosen, field) = if let Some(value) = from_completion {
        (Some(value), OutputTokenField::MaxCompletionTokens)
    } else if let Some(value) = req.max_tokens.map(i64::from).filter(|value| *value >= 1) {
        (Some(value), OutputTokenField::MaxTokens)
    } else if let Some(value) = from_extra {
        (Some(value), OutputTokenField::MaxTokens)
    } else {
        (None, OutputTokenField::MaxTokens)
    };

    req.max_tokens = chosen.map(|value| value.min(limit).max(1) as u32);
    req.output_token_field = field;
}
#[expect(clippy::too_many_arguments)]
#[tracing::instrument(skip_all, fields(key_id = key_policy.as_ref().map(|k| k.id.as_str()), client_ip = client_ip.as_deref(), model = %payload.model))]
async fn handle_chat_inner(
    state: AppState,
    key_policy: Option<engine::auth::KeyInfo>,
    client_ip: Option<String>,
    user_ip: Option<String>,
    mut payload: ChatCompletionRequest,
    start: std::time::Instant,
    client_name: String,
    bypass_cache_requested: bool,
    tag: Option<String>,
) -> Response {
    let quota_lease = if let Some(k) = &key_policy {
        let db_used = if k.daily_quota.is_some() {
            engine::auth::count_requests_today(&state.pool, k.id.clone()).await
        } else {
            0
        };
        let tokens_used = if k.token_limit.is_some() {
            engine::auth::token_total_used(&state.pool, k.id.clone()).await
        } else {
            0
        };
        match engine::auth::admit_request(k, db_used, tokens_used).await {
            Ok(lease) => lease,
            Err(reason) => {
                store::logs::audit(
                    store::logs::SecurityEvent::new(
                        store::logs::SEV_WARN,
                        store::logs::CAT_RATE,
                        "rate_limit_blocked",
                        store::logs::OUT_DENY,
                        "Gateway request refused by the key's rate policy",
                    )
                    .reason(reason.clone())
                    .key(k.name.clone())
                    .client(client_ip.clone(), None)
                    .detail("model", serde_json::json!(payload.model)),
                );
                return error_response(
                    StatusCode::TOO_MANY_REQUESTS,
                    reason,
                    "rate_limit_error",
                    Some("rate_limit_exceeded"),
                );
            }
        }
    } else {
        None
    };
    let release = Arc::new(ReleaseGuard {
        policy: key_policy.clone(),
        quota_lease: quota_lease.clone(),
    });
    if let Some(k) = &key_policy
        && let Some(real) = state
            .engine
            .key_alias_resolve(k.id.clone(), &payload.model)
            .await
    {
        tracing::info!(
            "Per-key alias: '{}' -> '{}' (key_id={})",
            payload.model,
            real,
            k.id
        );
        payload.model = real;
    }
    let affinity = key_policy
        .as_ref()
        .map(|key| key.id.clone())
        .unwrap_or_else(|| "anonymous".to_string());
    let resolved = match state
        .engine
        .resolve_chain_for(&payload.model, &affinity)
        .await
    {
        Ok(entry) => entry,
        Err(e) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                format!("Routing failed: {}", e),
                "invalid_request_error",
                None,
            );
        }
    };
    let mut chain = resolved.providers;
    if let Some(k) = &key_policy
        && let Some(denied) = apply_key_scope(&state, k, &mut chain, &payload.model).await
    {
        return denied;
    }
    let stripped = strip_replayed_footer(&state, &mut payload.messages).await;
    if stripped > 0 {
        tracing::info!(
            "Stripped {stripped} replayed footer block(s) from the history sent for '{}'",
            payload.model
        );
    }
    let routing_sig = {
        let mut ids: Vec<String> = chain.iter().map(|p| p.id.to_string()).collect();
        ids.sort();
        format!("{}|{}", chain[0].id, ids.join(","))
    };
    let cache_key = cache::cache_key(
        key_policy.as_ref(),
        &payload,
        bypass_cache_requested,
        &routing_sig,
        state.engine.cache_generation(),
    );
    let keepalive = KeepAlive {
        flight: match &cache_key {
            Some(key) => Some(Arc::new(
                acquire_cache_flight(&state.cache_flights, key).await,
            )),
            None => None,
        },
        release: Some(release.clone()),
    };
    if let Some(key) = &cache_key
        && let Some(hit) = cache::serve_cached(
            &state,
            key,
            key_policy.as_ref(),
            &payload,
            client_ip.as_deref(),
            user_ip.as_deref(),
            start,
            tag.as_deref(),
        )
        .await
    {
        let footer = route_footer(&state, chain.first(), &payload.model).await;
        let mut response = footer::attach_to_response(hit, footer, &payload.model).await;
        set_route_header(&mut response, "cache");
        return response;
    }
    let chain_len = chain.len();
    let mut any_allowed = false;
    let mut attempted = false;
    let mut paced = false;
    let mut last_err: Option<anyhow::Error> = None;
    let attempts = usage::AttemptLog::default();
    for (idx, provider) in chain.iter().enumerate() {
        if !state.engine.allow_request(provider.id.clone()).await {
            tracing::warn!(
                "Skipping provider '{}' (circuit open, step {}/{})",
                provider.name,
                idx + 1,
                chain_len
            );
            continue;
        }
        any_allowed = true;
        if provider.provider_type.eq_ignore_ascii_case("anthropic")
            && let Some(field) = anthropic_unsupported_parameter(&payload)
        {
            return error_response(
                StatusCode::BAD_REQUEST,
                format!(
                    "Provider '{}' does not support '{field}'; remove it or route this request to an OpenAI-compatible model.",
                    provider.name
                ),
                "invalid_request_error",
                Some("unsupported_parameter"),
            );
        }
        if let Some(rpm) = provider.rpm.filter(|r| *r > 0)
            && let Err(reason) = state.engine.admit_provider(provider.id.clone(), rpm).await
        {
            tracing::warn!(
                "Provider '{}' skipped ({}), step {}/{}; trying next",
                provider.name,
                reason,
                idx + 1,
                chain_len
            );
            state.engine.end_probe(provider.id.clone()).await;
            paced = true;
            last_err = Some(anyhow::anyhow!("{} (pacing)", reason));
            continue;
        }
        tracing::info!(
            "Routing model='{}' to provider='{}' (type={}, step={}/{}) client='{}'",
            payload.model,
            provider.name,
            provider.provider_type,
            idx + 1,
            chain_len,
            client_name
        );
        attempted = true;
        match execute_provider(
            state.clone(),
            &payload,
            provider,
            provider.id == chain[0].id,
            &client_name,
            client_ip.as_deref(),
            user_ip.as_deref(),
            cache_key.as_deref(),
            start,
            key_policy.as_ref(),
            quota_lease.clone(),
            keepalive.clone(),
            tag.clone(),
            attempts.clone(),
        )
        .await
        {
            ExecOutcome::Response(mut resp) => {
                set_route_header(&mut resp, &format!("{}/{}", provider.name, payload.model));
                return resp;
            }
            ExecOutcome::Retryable(err) => {
                tracing::warn!(
                    "Provider '{}' failed retryably for model '{}' (step {}/{}): {}; trying next",
                    provider.name,
                    payload.model,
                    idx + 1,
                    chain_len,
                    err
                );
                last_err = Some(err);
                continue;
            }
        }
    }
    if !attempted && paced {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(axum::http::header::RETRY_AFTER, "1")],
            Json(json!({
                "error": {
                    "message": "All providers are at their RPM ceiling; retry shortly",
                    "type": "rate_limit_error",
                    "code": "provider_paced"
                }
            })),
        )
            .into_response();
    }
    if !any_allowed {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "All providers for model '{}' are in circuit-breaker cooldown; try again shortly",
                payload.model
            ),
            "server_error",
            Some("circuit_open"),
        );
    }
    let e = last_err.unwrap_or_else(|| anyhow::anyhow!("No provider could serve this request"));
    tracing::warn!("All providers failed for model '{}': {}", payload.model, e);
    error_response(
        upstream_failure_status(&e),
        "All providers failed: upstream error",
        "server_error",
        Some("provider_failed"),
    )
}
fn upstream_failure_status(e: &anyhow::Error) -> StatusCode {
    match crate::providers::upstream_status(&format!("{}", e)) {
        Some(400) => StatusCode::BAD_REQUEST,
        Some(404) => StatusCode::NOT_FOUND,
        Some(405) => StatusCode::METHOD_NOT_ALLOWED,
        Some(409) => StatusCode::CONFLICT,
        Some(413) => StatusCode::PAYLOAD_TOO_LARGE,
        Some(415) => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        Some(422) => StatusCode::UNPROCESSABLE_ENTITY,
        Some(429) => StatusCode::TOO_MANY_REQUESTS,
        _ => StatusCode::BAD_GATEWAY,
    }
}
fn error_response(
    status: StatusCode,
    message: impl Into<String>,
    kind: &str,
    code: Option<&str>,
) -> Response {
    let mut error = json!({ "message": message.into(), "type": kind });
    if let Some(code) = code {
        error["code"] = json!(code);
    }
    (status, Json(json!({ "error": error }))).into_response()
}

/// Lease held for the lifetime of a playground request that admitted a key
/// policy; dropping it releases the concurrency slot and quota reservation.
pub struct PlaygroundLease(#[allow(dead_code)] Arc<ReleaseGuard>);

/// Admit a playground request against its key policy (RPM, concurrency, daily
/// quota, token budget) and return the release lease.
pub async fn admit_playground(
    state: &AppState,
    key_policy: &Option<engine::auth::KeyInfo>,
    model: &str,
) -> Result<Option<PlaygroundLease>, Response> {
    let Some(k) = key_policy else {
        return Ok(None);
    };
    let db_used = if k.daily_quota.is_some() {
        engine::auth::count_requests_today(&state.pool, k.id.clone()).await
    } else {
        0
    };
    let tokens_used = if k.token_limit.is_some() {
        engine::auth::token_total_used(&state.pool, k.id.clone()).await
    } else {
        0
    };
    let quota_lease = match engine::auth::admit_request(k, db_used, tokens_used).await {
        Ok(lease) => lease,
        Err(reason) => {
            tracing::warn!(
                key = %k.name,
                model = %model,
                reason = %reason,
                "playground request refused by the key's rate policy"
            );
            return Err(error_response(
                StatusCode::TOO_MANY_REQUESTS,
                reason,
                "rate_limit_error",
                Some("rate_limit_exceeded"),
            ));
        }
    };
    Ok(Some(PlaygroundLease(Arc::new(ReleaseGuard {
        policy: Some(k.clone()),
        quota_lease,
    }))))
}

/// Apply a playground key's provider/model allow-list to an already resolved
/// chain. `Some(response)` means the key may not use this model.
pub async fn scope_filter(
    state: &AppState,
    key_policy: &Option<engine::auth::KeyInfo>,
    chain: &mut Vec<engine::config::ProviderConfig>,
    model: &str,
) -> Option<Response> {
    let k = key_policy.as_ref()?;
    apply_key_scope(state, k, chain, model).await
}
async fn upstream_model_for(
    state: &AppState,
    first: &engine::config::ProviderConfig,
    requested: &str,
) -> Option<String> {
    state.engine.map_model(first.id.clone(), requested).await
}
async fn route_footer(
    state: &AppState,
    first: Option<&engine::config::ProviderConfig>,
    requested: &str,
) -> Option<String> {
    let Some(first) = first else {
        return state.engine.global_footer().await;
    };
    let upstream = upstream_model_for(state, first, requested).await;
    let clone_name = state
        .engine
        .clone_name_for(first.id.clone(), requested)
        .await;
    let footer_model = clone_name.as_deref().or(upstream.as_deref());
    state
        .engine
        .response_footer_for(first.id.clone(), footer_model, None)
        .await
}
async fn strip_replayed_footer(state: &AppState, messages: &mut [Message]) -> usize {
    let footers = state.engine.footer_texts().await;
    if footers.is_empty() {
        return 0;
    }
    let mut taken = 0;
    for message in messages.iter_mut().filter(|m| m.role == "assistant") {
        for footer in &footers {
            taken += footer::strip_from_content(&mut message.content, footer);
        }
    }
    taken
}
async fn apply_key_scope(
    state: &AppState,
    k: &engine::auth::KeyInfo,
    chain: &mut Vec<engine::config::ProviderConfig>,
    requested: &str,
) -> Option<Response> {
    if !k.providers.is_empty() {
        chain.retain(|p| k.providers.contains(&p.id));
        if chain.is_empty() {
            return Some(error_response(
                StatusCode::FORBIDDEN,
                format!(
                    "Key '{}' is not allowed to use any provider serving model '{}'",
                    k.name, requested
                ),
                "invalid_request_error",
                Some("key_scope_denied"),
            ));
        }
    }
    if !k.models.is_empty() {
        let bare = requested.rsplit('/').next().unwrap_or(requested);
        let upstream = match chain.first() {
            Some(first) => upstream_model_for(state, first, requested).await,
            None => None,
        };
        let clone_name = match chain.first() {
            Some(first) => {
                state
                    .engine
                    .clone_name_for(first.id.clone(), requested)
                    .await
            }
            None => None,
        };
        let pinned = |m: &str| -> bool {
            let m_bare = m.rsplit('/').next().unwrap_or(m);
            m_bare == bare
                || m == requested
                || upstream.as_deref().is_some_and(|u| {
                    let u_bare = u.rsplit('/').next().unwrap_or(u);
                    u_bare == m_bare || u == m
                })
                || clone_name.as_deref().is_some_and(|c| {
                    let c_bare = c.rsplit('/').next().unwrap_or(c);
                    c_bare == m_bare || c == m
                })
        };
        if !k.models.iter().any(|m| pinned(m)) {
            return Some(error_response(
                StatusCode::FORBIDDEN,
                format!(
                    "Key '{}' is not allowed to use model '{}'",
                    k.name, requested
                ),
                "invalid_request_error",
                Some("model_not_allowed"),
            ));
        }
    }
    None
}
pub(super) async fn inject_system_prompt(
    state: &AppState,
    first: &engine::config::ProviderConfig,
    upstream: Option<&str>,
    requested: &str,
    key_id: Option<String>,
    payload: &mut ChatCompletionRequest,
) {
    let single = |name: &str, p: String| Some((name.to_string(), vec![p]));
    let clone_name = state
        .engine
        .clone_name_for(first.id.clone(), requested)
        .await;
    let model_prompt = match (clone_name.as_deref(), upstream) {
        (Some(name), _) => {
            let key_prompt = match key_id.clone() {
                Some(k) => state
                    .engine
                    .key_override_for(k, first.id.clone(), name)
                    .await
                    .and_then(|ov| ov.system_prompt)
                    .filter(|x| !x.trim().is_empty()),
                None => None,
            };
            match key_prompt {
                Some(p) => Some(p),
                None => state.engine.system_prompt_for(first.id.clone(), name).await,
            }
        }
        (None, Some(u)) => {
            if let Some(k) = key_id {
                if let Some(ov) = state.engine.key_override_for(k, first.id.clone(), u).await {
                    if let Some(p) = ov.system_prompt.clone().filter(|x| !x.trim().is_empty()) {
                        Some(p)
                    } else {
                        state.engine.system_prompt_for(first.id.clone(), u).await
                    }
                } else {
                    state.engine.system_prompt_for(first.id.clone(), u).await
                }
            } else {
                state.engine.system_prompt_for(first.id.clone(), u).await
            }
        }
        (None, None) => None,
    };
    let prompts = match model_prompt {
        Some(p) => single("model", p),
        None => match state.engine.provider_prompt_for(first.id.clone()).await {
            Some(p) => single("provider", p),
            None => {
                let lib = state.engine.library_prompts().await;
                if lib.is_empty() {
                    None
                } else {
                    Some((
                        "library".to_string(),
                        lib.into_iter().map(|(_, c)| c).collect(),
                    ))
                }
            }
        },
    };
    let Some((source, texts)) = prompts else {
        return;
    };
    for text in texts {
        let chars = text.len();
        payload.messages.insert(
            0,
            Message {
                role: "system".to_string(),
                content: serde_json::Value::String(text),
                ..Default::default()
            },
        );
        tracing::info!(
            "Injected system prompt from {} for model '{}' (provider={}, {} chars, message count now {})",
            source,
            requested,
            first.name,
            chars,
            payload.messages.len()
        );
    }
}
#[cfg(test)]
mod tests {
    #[cfg(test)]
    use super::anthropic_message_from_body;
    #[cfg(test)]
    use super::request_tag;
    #[test]
    fn request_tag_accepts_a_plain_label() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-raprouter-tag", "team-a/prod:1".parse().unwrap());
        assert_eq!(request_tag(&headers).as_deref(), Some("team-a/prod:1"));
    }
    #[test]
    fn request_tag_rejects_oversize_and_control_bytes() {
        let mut headers = axum::http::HeaderMap::new();
        assert_eq!(request_tag(&headers), None, "absent tag is no tag");
        headers.insert("x-raprouter-tag", "x".repeat(65).parse().unwrap());
        assert_eq!(request_tag(&headers), None, "over 64 bytes is refused");
        headers.insert("x-raprouter-tag", "   ".parse().unwrap());
        assert_eq!(request_tag(&headers), None, "blank is refused");
    }
    #[cfg(test)]
    use super::*;
    #[cfg(test)]
    use serde_json::json;
    #[cfg(test)]
    fn req_with_extra(key: &str, value: Option<serde_json::Value>) -> ChatCompletionRequest {
        let mut r = ChatCompletionRequest::default();
        if let Some(v) = value {
            r.extra.insert(key.into(), v);
        }
        r
    }
    #[test]
    fn drops_non_positive_max_completion_tokens() {
        for bad in [json!(0), json!(-5), json!("garbage"), json!(1.5)] {
            let mut r = req_with_extra("max_completion_tokens", Some(bad));
            normalize_output_token_cap(&mut r, None);
            assert!(r.max_tokens.is_none());
            assert!(!r.extra.contains_key("max_completion_tokens"));
            assert!(!r.extra.contains_key("max_tokens"));
        }
    }
    #[test]
    fn drops_non_positive_max_tokens() {
        for bad in [json!(0), json!(-1), json!("garbage")] {
            let mut r = req_with_extra("max_tokens", Some(bad));
            normalize_output_token_cap(&mut r, None);
            assert!(r.max_tokens.is_none());
            assert!(!r.extra.contains_key("max_tokens"));
        }
    }
    #[test]
    fn anthropic_rejects_fields_it_cannot_translate() {
        let mut req = ChatCompletionRequest::default();
        assert_eq!(anthropic_unsupported_parameter(&req), None);
        req.response_format = Some(json!({ "type": "json_object" }));
        assert_eq!(
            anthropic_unsupported_parameter(&req),
            Some("response_format")
        );
        req.response_format = Some(json!({ "type": "text" }));
        assert_eq!(anthropic_unsupported_parameter(&req), None);
        req.extra.insert("reasoning_effort".into(), json!("high"));
        assert_eq!(
            anthropic_unsupported_parameter(&req),
            Some("reasoning_effort")
        );
        req.extra.remove("reasoning_effort");
        req.frequency_penalty = Some(0.2);
        assert_eq!(
            anthropic_unsupported_parameter(&req),
            Some("frequency_penalty")
        );
        req.frequency_penalty = Some(0.0);
        req.seed = Some(json!(7));
        assert_eq!(anthropic_unsupported_parameter(&req), Some("seed"));
    }

    #[test]
    fn folds_max_completion_tokens_into_max_tokens() {
        let mut r = req_with_extra("max_completion_tokens", Some(json!(4096)));
        normalize_output_token_cap(&mut r, Some(200000));
        assert_eq!(r.max_tokens, Some(4096));
        assert_eq!(r.output_token_field, OutputTokenField::MaxCompletionTokens);
        assert!(!r.extra.contains_key("max_completion_tokens"));
        assert!(!r.extra.contains_key("max_tokens"));
    }
    #[test]
    fn zero_context_means_unknown_not_an_invalid_zero_cap() {
        let mut r = req_with_extra("max_completion_tokens", Some(json!(64)));
        normalize_output_token_cap(&mut r, Some(0));
        assert_eq!(r.max_tokens, Some(64));
        assert!(!r.extra.contains_key("max_completion_tokens"));
    }
    #[test]
    fn clamps_oversize_max_completion_tokens_to_context() {
        let mut r = req_with_extra("max_completion_tokens", Some(json!(989461)));
        normalize_output_token_cap(&mut r, Some(131072));
        assert_eq!(r.max_tokens, Some(131072));
        assert!(!r.extra.contains_key("max_completion_tokens"));
    }
    #[test]
    fn clamps_oversize_explicit_max_tokens_to_context() {
        let mut r = ChatCompletionRequest {
            max_tokens: Some(989461),
            ..Default::default()
        };
        normalize_output_token_cap(&mut r, Some(131072));
        assert_eq!(r.max_tokens, Some(131072));
    }
    #[test]
    fn max_completion_tokens_wins_over_max_tokens() {
        let mut r = ChatCompletionRequest {
            max_tokens: Some(32),
            ..Default::default()
        };
        r.extra.insert("max_completion_tokens".into(), json!(64));
        normalize_output_token_cap(&mut r, None);
        assert_eq!(r.max_tokens, Some(64));
        assert!(!r.extra.contains_key("max_completion_tokens"));
    }
    #[test]
    fn large_context_does_not_widen_output_past_ceiling() {
        let mut r = req_with_extra("max_completion_tokens", Some(json!(989461)));
        normalize_output_token_cap(&mut r, Some(1_000_000));
        assert_eq!(r.max_tokens, Some(131072));
        assert!(!r.extra.contains_key("max_completion_tokens"));
    }
    #[test]
    fn leaves_max_tokens_absent_when_the_client_did_not_set_it() {
        let mut r = req_with_extra("max_completion_tokens", None);
        normalize_output_token_cap(&mut r, None);
        assert!(r.max_tokens.is_none());
        assert!(!r.extra.contains_key("max_tokens"));
    }
    #[test]
    fn keeps_explicit_max_tokens_under_the_cap() {
        let mut r = ChatCompletionRequest {
            max_tokens: Some(2048),
            ..Default::default()
        };
        normalize_output_token_cap(&mut r, Some(131072));
        assert_eq!(r.max_tokens, Some(2048));
        assert_eq!(r.output_token_field, OutputTokenField::MaxTokens);
    }
    #[test]
    fn serialized_body_carries_max_tokens_once() {
        let mut r = ChatCompletionRequest {
            model: "m".into(),
            max_tokens: Some(64),
            ..Default::default()
        };
        r.extra.insert("max_completion_tokens".into(), json!(999));
        normalize_output_token_cap(&mut r, None);
        let rendered = serde_json::to_string(&r).unwrap();
        assert_eq!(rendered.matches("\"max_tokens\"").count(), 1, "{rendered}");
        let value: serde_json::Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(value["max_tokens"], 999);
    }
    #[tokio::test]
    async fn anthropic_error_redacts_upstream_5xx_detail() {
        let upstream = (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": { "message": "internal host secret" } })),
        )
            .into_response();
        let response = anthropic_error_from_response(upstream).await;
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let message = value["error"]["message"].as_str().unwrap();
        assert!(!message.contains("secret"), "{message}");
        assert_eq!(value["error"]["type"], "api_error");
    }
    #[tokio::test]
    async fn anthropic_error_uses_the_sdk_shape() {
        let response = anthropic_error(StatusCode::BAD_REQUEST, "bad model");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["type"], "error");
        assert_eq!(value["error"]["type"], "invalid_request_error");
        assert_eq!(value["error"]["message"], "bad model");
    }
    #[tokio::test]
    async fn deadline_body_terminates_an_idle_stream() {
        use futures_util::StreamExt;
        let stream = futures_util::stream::once(async {
            Ok::<_, std::io::Error>(bytes::Bytes::from_static(b"first"))
        })
        .chain(futures_util::stream::pending());
        let body = deadline_body(
            axum::body::Body::from_stream(stream),
            tokio::time::Instant::now() + std::time::Duration::from_millis(20),
        );
        let result = axum::body::to_bytes(body, usize::MAX).await;
        assert!(result.is_err(), "idle stream must be cut by the deadline");
    }
    fn body_response(bytes: &'static [u8]) -> Response {
        axum::http::Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(bytes))
            .unwrap()
    }
    #[tokio::test]
    async fn a_completion_without_usage_or_finish_reason_is_accepted() {
        let upstream = body_response(
            br#"{"id":"c1","object":"chat.completion","created":0,"model":"m","choices":[{"index":0,"message":{"role":"assistant","content":"hi"}}]}"#,
        );
        let response = anthropic_message_from_body(upstream).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["type"], "message");
        assert_eq!(value["content"][0]["text"], "hi");
        assert_eq!(value["stop_reason"], "end_turn");
        assert_eq!(value["usage"]["input_tokens"], 0);
        assert_eq!(value["usage"]["output_tokens"], 0);
    }
    #[tokio::test]
    async fn a_non_sse_stream_success_becomes_an_anthropic_message() {
        let upstream = body_response(
            br#"{"id":"c1","object":"chat.completion","created":0,"model":"m","choices":[{"index":0,"message":{"role":"assistant","content":"hi"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":2,"total_tokens":12,"cached_tokens":4}}"#,
        );
        let response = anthropic_message_from_body(upstream).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["type"], "message");
        assert_eq!(value["content"][0]["text"], "hi");
        assert_eq!(value["usage"]["input_tokens"], 6);
        assert_eq!(value["usage"]["cache_read_input_tokens"], 4);
    }
    #[tokio::test]
    async fn an_unrecognisable_stream_success_becomes_api_error() {
        let response = anthropic_message_from_body(body_response(b"not a completion")).await;
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["type"], "error");
        assert_eq!(value["error"]["type"], "api_error");
    }
}
