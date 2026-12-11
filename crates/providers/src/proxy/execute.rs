use super::usage;
use super::*;
pub(super) enum ExecOutcome {
    Response(axum::response::Response),
    Retryable(anyhow::Error),
}

struct StreamCacheEntry<'a> {
    key: &'a str,
    payload_model: &'a str,
    body: &'a str,
    tokens: crate::providers::UsageTokens,
    model_actual: &'a str,
    key_id: Option<&'a str>,
}

/// Stores a streamed body for replay, unless the upstream stream failed. A
/// failed stream is truncated by definition, so caching it would replay a
/// broken answer and hide the failure from later requests.
async fn cache_stream_response(
    pool: &SharedState,
    entry: StreamCacheEntry<'_>,
    upstream_failed: bool,
) {
    if upstream_failed || entry.body.is_empty() || entry.body.len() > MAX_CACHED_RESPONSE_BYTES {
        return;
    }
    let ttl = store::db::response_cache_ttl_secs(pool).await;
    if ttl <= 0 {
        return;
    }
    let expiry = store::db::cache_expiry_at(ttl);
    let _ = sqlx::query(
        "INSERT INTO response_cache (key, model, response_json, prompt_tokens, completion_tokens, cached_tokens, response_kind, model_actual, key_id, expires_at) VALUES (?, ?, ?, ?, ?, ?, 'sse', ?, ?, ?) ON CONFLICT(key) DO UPDATE SET response_json = excluded.response_json, prompt_tokens = excluded.prompt_tokens, completion_tokens = excluded.completion_tokens, cached_tokens = excluded.cached_tokens, response_kind = 'sse', model_actual = excluded.model_actual, key_id = excluded.key_id, created_at = CURRENT_TIMESTAMP, expires_at = excluded.expires_at",
    )
    .bind(entry.key)
    .bind(entry.payload_model)
    .bind(entry.body)
    .bind(entry.tokens.prompt)
    .bind(entry.tokens.completion)
    .bind(entry.tokens.cached)
    .bind(entry.model_actual)
    .bind(entry.key_id)
    .bind(expiry)
    .execute(&**pool)
    .await;
}

async fn forget_cached_response(pool: &SharedState, key: &str) {
    let _ = sqlx::query("DELETE FROM response_cache WHERE key = ?")
        .bind(key)
        .execute(&**pool)
        .await;
}

/// Records one provider attempt for the usage row's fallback chain.
fn record_attempt(
    log: &super::usage::AttemptLog,
    provider: &str,
    outcome: &'static str,
    status: Option<u16>,
) {
    if let Ok(mut list) = log.lock() {
        list.push(super::usage::Attempt {
            provider: provider.to_string(),
            outcome,
            status,
        });
    }
}

/// A stream that already sent headers cannot change its HTTP status. Emit a
/// structured error frame instead of aborting the body, so clients still see
/// why the stream ended. Anthropic clients get `event: error` from the
/// translation layer, which recognises the same `error` object.
fn stream_error_frame() -> bytes::Bytes {
    let chunk = json!({
        "error": {
            "message": "The upstream provider failed while streaming the response",
            "type": "server_error",
            "code": "upstream_stream_error"
        }
    });
    bytes::Bytes::from(format!("data: {chunk}\n\n"))
}
#[allow(clippy::too_many_arguments)]
#[tracing::instrument(skip_all, fields(provider = %provider.name, model = %payload.model))]
pub(super) async fn execute_provider(
    state: AppState,
    payload: &ChatCompletionRequest,
    provider: &engine::config::ProviderConfig,
    is_primary: bool,
    client_name: &str,
    client_ip: Option<&str>,
    user_ip: Option<&str>,
    cache_key: Option<&str>,
    start: std::time::Instant,
    key_policy: Option<&engine::auth::KeyInfo>,
    quota_lease: Option<std::sync::Arc<engine::auth::QuotaLease>>,
    keepalive: KeepAlive,
    tag: Option<String>,
    attempts: super::usage::AttemptLog,
) -> ExecOutcome {
    let client_ip: Option<String> = client_ip.map(|s| s.to_string());
    let user_ip: Option<String> = user_ip.map(|s| s.to_string());
    let upstream_model = match state
        .engine
        .map_model(provider.id.clone(), &payload.model)
        .await
    {
        Some(m) => {
            if m != payload.model {
                tracing::info!(
                    "Model mapping: '{}' -> '{}' (provider={})",
                    payload.model,
                    m,
                    provider.name
                );
            }
            m
        }
        None => {
            let bare = payload
                .model
                .split_once('/')
                .map(|(_, r)| r.to_string())
                .unwrap_or_else(|| payload.model.clone());
            tracing::info!(
                "Model mapping: '{}' -> '{}' (provider={}, no provider_models match)",
                payload.model,
                bare,
                provider.name
            );
            bare
        }
    };
    let mut req_payload = ChatCompletionRequest {
        model: upstream_model,
        ..payload.clone()
    };
    let upstream_for_prompt = req_payload.model.clone();
    inject_system_prompt(
        &state,
        provider,
        Some(&upstream_for_prompt),
        &payload.model,
        key_policy.map(|key| key.id.clone()),
        &mut req_payload,
    )
    .await;
    let cache_key = if is_primary { cache_key } else { None };
    let ctx_len = state
        .engine
        .model_context_for(provider.id.clone(), &req_payload.model)
        .await;
    normalize_output_token_cap(&mut req_payload, ctx_len);
    let estimated_prompt_tokens = engine::tokens::estimate_messages_tokens(&req_payload.messages);
    let footer_model = match state
        .engine
        .clone_name_for(provider.id.clone(), &payload.model)
        .await
    {
        Some(name) => name,
        None => req_payload.model.clone(),
    };
    let footer = state
        .engine
        .response_footer_for(
            provider.id.clone(),
            Some(&footer_model),
            key_policy.map(|k| k.id.clone()),
        )
        .await;
    tracing::info!(
        "Upstream call: provider='{}' model='{}' url='{}'",
        provider.name,
        req_payload.model,
        provider.base_url.as_deref().unwrap_or("default")
    );
    let active = ActiveRequest {
        id: crate::proxy::next_active_id(),
        client_name: client_name.to_string(),
        provider_name: provider.name.clone(),
        model: req_payload.model.clone(),
        started_at: { engine::domain::time::now_wib()[11..].to_string() },
        started_at_ms: engine::domain::time::now_epoch_ms(),
        key_id: key_policy.as_ref().map(|k| k.id.clone()),
    };
    let active_id = active.id;
    state.active_requests.write().await.push(active);
    engine::domain::events::publish_active();
    let active_guard = Arc::new(ActiveRequestGuard {
        tracker: state.active_requests.clone(),
        id: active_id,
    });
    let egress = state.engine.egress_proxy_for(provider).await;
    let connection = engine::egress::EgressProxy::connection_label(egress.as_ref());
    let ctx = crate::providers::UpstreamCtx::from_provider(provider);
    let capabilities = crate::providers::capabilities_for(&provider.provider_type);
    tracing::debug!(
        provider = %provider.name,
        chat = capabilities.chat,
        streaming = capabilities.streaming,
        tools = capabilities.tools,
        vision = capabilities.vision,
        reasoning = capabilities.reasoning,
        "provider capabilities selected"
    );
    let result = match provider.provider_type.as_str() {
        "mock" if payload.stream => {
            let stream = mock_stream(&req_payload.model, &provider.name).await;
            let pool = state.pool.clone();
            let mreq = payload.model.clone();
            let model_actual = req_payload.model.clone();
            let cname = client_name.to_string();
            let pname = provider.name.clone();
            let latency = start.elapsed().as_millis() as i64;
            let key_id = key_policy.as_ref().map(|k| k.id.clone());
            let key_masked = key_policy.as_ref().and_then(|k| k.key_prefix.clone());
            let engine_for_log = state.engine.clone();
            let logged = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let ttft_cell: CapturedTtft =
                std::sync::Arc::new(std::sync::Mutex::new(super::TtftSample::Dispatched(start)));
            let provider_id_for_log = provider.id.clone();
            let usage_guard = std::sync::Arc::new(StreamLogGuard {
                pool: pool.clone(),
                model_req: mreq.clone(),
                model_act: model_actual.clone(),
                provider: pname.clone(),
                provider_id: provider.id.clone(),
                engine: state.engine.clone(),
                connection: connection.clone(),
                client_name: cname.clone(),
                client_ip: client_ip.clone(),
                user_ip: user_ip.clone(),
                key_id: key_id.clone(),
                key_masked: key_masked.clone(),
                is_stream: true,
                tag: tag.clone(),
                start,
                ttft: ttft_cell.clone(),
                captured: None,
                usage_probe: None,
                quota_lease: quota_lease.clone(),
                fallback: crate::providers::UsageTokens {
                    prompt: 10,
                    completion: 5,
                    ..Default::default()
                },
                estimated_prompt: 0,
                completion_chars: None,
                usage_estimated: false,
                upstream_error: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                logged: logged.clone(),
            });
            let payload_model = payload.model.clone();
            let stream_cache_key = cache_key.map(|s| s.to_string());
            // Accumulate the response body only when it is going to be cached;
            // otherwise the buffer would hold every streamed answer for nothing.
            let sse_buf: Option<std::sync::Arc<tokio::sync::Mutex<String>>> = stream_cache_key
                .as_ref()
                .map(|_| std::sync::Arc::new(tokio::sync::Mutex::new(String::new())));
            let sse_cell = sse_buf.clone();
            let sse_done = sse_buf.clone();
            let attempts_for_log = attempts.clone();
            let frames = stream
                .map({
                    let active_guard = active_guard.clone();
                    let usage_guard = usage_guard.clone();
                    let ttft_note = ttft_cell.clone();
                    move |chunk| {
                        let _keep_active = &active_guard;
                        let _keep_usage = &usage_guard;
                        if chunk.is_ok() {
                            crate::providers::stamp_ttft(&Some(ttft_note.clone()));
                        }
                        chunk.map(|text| {
                            if let Some(cell) = &sse_cell
                                && let Ok(mut buf) = cell.try_lock()
                                && buf.len() <= MAX_CACHED_RESPONSE_BYTES
                            {
                                buf.push_str(&text);
                            }
                            bytes::Bytes::from(text.into_bytes())
                        })
                    }
                })
                .chain(futures_util::stream::once({
                    let usage_guard = usage_guard.clone();
                    async move {
                        let _keepalive = &keepalive;
                        let _usage_guard = &usage_guard;
                        if !logged.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            if let (Some(cell), Some(key)) =
                                (&sse_done, stream_cache_key.as_deref())
                            {
                                let body_stored = {
                                    let mut buf = cell.lock().await;
                                    // Move the body out instead of cloning it: the guard
                                    // drops right after, so a second full copy is waste.
                                    std::mem::take(&mut *buf)
                                };
                                cache_stream_response(
                                    &pool,
                                    StreamCacheEntry {
                                        key,
                                        payload_model: &payload_model,
                                        body: &body_stored,
                                        tokens: crate::providers::UsageTokens {
                                            prompt: 10,
                                            completion: 5,
                                            ..Default::default()
                                        },
                                        model_actual: &model_actual,
                                        key_id: key_id.as_deref(),
                                    },
                                    false,
                                )
                                .await;
                            }
                            let ttft_ms = ttft_cell.lock().ok().and_then(|g| super::ttft_ms(*g));
                            let _ = log_usage(
                                &pool,
                                usage::UsageRecord {
                                    engine: engine_for_log.clone(),
                                    model_requested: mreq,
                                    model_actual,
                                    provider_name: pname,
                                    provider_id: Some(provider_id_for_log),
                                    tokens: crate::providers::UsageTokens {
                                        prompt: 10,
                                        completion: 5,
                                        ..Default::default()
                                    },
                                    usage_estimated: false,
                                    quota_lease: quota_lease.clone(),
                                    latency_ms: latency,
                                    ttft_ms,
                                    status_code: 200,
                                    error_message: None,
                                    client_name: cname,
                                    key_id,
                                    key_masked,
                                    client_ip,
                                    user_ip,
                                    connection,
                                    is_stream: true,
                                    tag,
                                    attempts: super::usage::attempts_json(&attempts_for_log),
                                },
                            )
                            .await;
                        }
                        Ok::<bytes::Bytes, anyhow::Error>(bytes::Bytes::new())
                    }
                }));
            let body = footer::sse_body(frames, footer.clone(), &req_payload.model);
            record_attempt(&attempts, &provider.name, "ok", Some(200));
            state.engine.record_success(provider.id.clone()).await;
            let resp = Response::builder()
                .header(axum::http::header::CONTENT_TYPE, "text/event-stream")
                .header(axum::http::header::CACHE_CONTROL, "no-cache")
                .header(axum::http::header::CONNECTION, "keep-alive")
                .body(body)
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
                .into_response();
            return ExecOutcome::Response(resp);
        }
        "mock" => Ok(engine::domain::types::ChatCompletionResponse {
            id: "chatcmpl-mock".to_string(),
            object: "chat.completion".to_string(),
            created: chrono::Utc::now().timestamp() as u64,
            model: req_payload.model.clone(),
            choices: vec![engine::domain::types::Choice {
                index: 0,
                message: engine::domain::types::Message {
                    role: "assistant".to_string(),
                    content: serde_json::Value::String(format!(
                        "Mock response from {}",
                        provider.name
                    )),
                    ..Default::default()
                },
                finish_reason: "stop".to_string(),
                extra: Default::default(),
            }],
            usage: engine::domain::types::Usage {
                prompt_tokens: 10,
                completion_tokens: 5,
                total_tokens: 15,
                cached_tokens: 0,
                extra: Default::default(),
            },
            extra: Default::default(),
        }),
        _ if payload.stream => {
            let captured: CapturedUsage = Arc::new(Mutex::new(None));
            let capture_cell = captured.clone();
            let upstream_error = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let upstream_error_chunk = upstream_error.clone();
            let logged = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let key_id = key_policy.as_ref().map(|k| k.id.clone());
            let key_masked = key_policy.as_ref().and_then(|k| k.key_prefix.clone());
            let ttft_cell: CapturedTtft =
                std::sync::Arc::new(std::sync::Mutex::new(super::TtftSample::Unsent));
            let ttft_chunk = ttft_cell.clone();
            let usage_probe: crate::providers::UsageProbe =
                std::sync::Arc::new(std::sync::Mutex::new(None));
            let completion_chars = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let usage_guard = std::sync::Arc::new(StreamLogGuard {
                pool: state.pool.clone(),
                model_req: payload.model.clone(),
                model_act: req_payload.model.clone(),
                provider: provider.name.clone(),
                provider_id: provider.id.clone(),
                engine: state.engine.clone(),
                client_name: client_name.to_string(),
                connection: connection.clone(),
                client_ip: client_ip.clone(),
                user_ip: user_ip.clone(),
                key_id: key_id.clone(),
                key_masked: key_masked.clone(),
                is_stream: true,
                tag: tag.clone(),
                start,
                ttft: ttft_cell.clone(),
                captured: Some(captured.clone()),
                usage_probe: Some(usage_probe.clone()),
                quota_lease: quota_lease.clone(),
                fallback: crate::providers::UsageTokens::default(),
                estimated_prompt: estimated_prompt_tokens,
                completion_chars: Some(completion_chars.clone()),
                usage_estimated: true,
                upstream_error: upstream_error.clone(),
                logged: logged.clone(),
            });
            let api_key = state.engine.upstream_key_for(provider).await;
            let mut stream_ctx = ctx.clone();
            stream_ctx.ttft = Some(ttft_cell.clone());
            stream_ctx.usage = Some(usage_probe.clone());
            let upstream = crate::providers::stream_chat_completion(
                &provider.provider_type,
                &req_payload,
                &api_key,
                provider.base_url.as_deref(),
                egress.as_ref(),
                &stream_ctx,
            )
            .await;
            match upstream {
                Ok(stream) => {
                    let latency = start.elapsed().as_millis() as i64;
                    let pool = state.pool.clone();
                    let pname = provider.name.clone();
                    let mreq = payload.model.clone();
                    let stream_model = req_payload.model.clone();
                    let pool_after = pool.clone();
                    let pname_after = pname.clone();
                    let mreq_after = mreq.clone();
                    let model_after = stream_model.clone();
                    let client_after = client_name.to_string();
                    let provider_id_after = provider.id.clone();
                    let tag_after = tag.clone();
                    let payload_model = payload.model.clone();
                    let key_masked_after = key_masked.clone();
                    let stream_cache_key = cache_key.map(|s| s.to_string());
                    let sse_buf: Option<std::sync::Arc<tokio::sync::Mutex<String>>> =
                        stream_cache_key
                            .as_ref()
                            .map(|_| std::sync::Arc::new(tokio::sync::Mutex::new(String::new())));
                    let sse_cell = sse_buf.clone();
                    let sse_done = sse_buf.clone();
                    let usage_carry: std::sync::Arc<std::sync::Mutex<String>> =
                        std::sync::Arc::new(std::sync::Mutex::new(String::new()));
                    let usage_cell = usage_carry.clone();
                    let usage_tail = usage_carry.clone();
                    let completion_chars_cell = completion_chars.clone();
                    let completion_chars_after = completion_chars.clone();
                    let upstream_error_after = upstream_error_chunk.clone();
                    let engine_after = state.engine.clone();
                    let attempts_for_log = attempts.clone();
                    let frames = stream.map({
                        let active_guard = active_guard.clone();
                        move |chunk| {
                            let _keep_active = &active_guard;
                            // The adapter already stamps ttft on the first upstream
                            // response byte; keep the first-frame fallback only.
                            if let Ok(text) = &chunk
                                && text.lines().any(|l| !l.trim().is_empty() && !l.starts_with(':'))
                            {
                                crate::providers::stamp_ttft(&Some(ttft_chunk.clone()));
                            }
                            chunk.inspect(|text| {
                                let mut parsed = Vec::new();
                                if let Ok(mut carry) = usage_cell.lock() {
                                    parsed = crate::providers::drain_sse_data(text, &mut carry);
                                }
                                for data in parsed {
                                    let Ok(value) =
                                        serde_json::from_str::<serde_json::Value>(&data)
                                    else {
                                        continue;
                                    };
                                    if let Some(usage) = value.get("usage") {
                                        let tokens =
                                            crate::providers::usage_tokens_from_json(usage);
                                        if let Ok(mut cell) = capture_cell.try_lock() {
                                            *cell = Some(tokens);
                                        }
                                    }
                                    completion_chars_cell.fetch_add(
                                        engine::tokens::delta_chars(&value),
                                        std::sync::atomic::Ordering::Relaxed,
                                    );
                                }
                            })
                        }
                    }).map(|res| res.map(|t| bytes::Bytes::from(t.into_bytes())))
                    .map(move |res: Result<bytes::Bytes, anyhow::Error>| {
                        if upstream_error_chunk.load(std::sync::atomic::Ordering::SeqCst) {
                            return Ok(bytes::Bytes::new());
                        }
                        match res {
                            Ok(text) => {
                                if let Some(cell) = &sse_cell
                                    && let Ok(mut buf) = cell.try_lock()
                                    && buf.len() <= MAX_CACHED_RESPONSE_BYTES
                                {
                                    buf.push_str(&String::from_utf8_lossy(&text));
                                }
                                Ok(text)
                            }
                            Err(e) => {
                                upstream_error_chunk
                                    .store(true, std::sync::atomic::Ordering::SeqCst);
                                tracing::warn!(
                                    error = %e,
                                    "Upstream stream failed; emitting a structured SSE error frame"
                                );
                                Ok(stream_error_frame())
                            }
                        }
                    }).chain(futures_util::stream::once(async move {
                        let _keepalive = &keepalive;
                        let _usage_guard = &usage_guard;
                        if !logged.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            let upstream_failed =
                                upstream_error_after.load(std::sync::atomic::Ordering::SeqCst);
                            // A stream is only successful once its body has ended
                            // without an upstream error. Recording success as soon
                            // as the response headers arrive would reset the
                            // breaker and hide a mid-stream failure.
                            if upstream_failed {
                                engine_after
                                    .record_failure(provider_id_after.clone())
                                    .await;
                            } else {
                                engine_after
                                    .record_success(provider_id_after.clone())
                                    .await;
                            }
                            if let Ok(mut carry) = usage_tail.lock()
                                && let Some(data) = crate::providers::flush_sse_data(&mut carry)
                                    && let Ok(value) =
                                        serde_json::from_str::<serde_json::Value>(&data)
                                    {
                                        if let Some(usage) = value.get("usage") {
                                            let tokens =
                                                crate::providers::usage_tokens_from_json(usage);
                                            if let Ok(mut cell) = captured.try_lock() {
                                                *cell = Some(tokens);
                                            }
                                        }
                                        completion_chars_after.fetch_add(
                                            engine::tokens::delta_chars(&value),
                                            std::sync::atomic::Ordering::Relaxed,
                                        );
                                    }
                            let usage = captured
                                .lock()
                                .await
                                .take()
                                .or_else(|| usage_probe.lock().ok().and_then(|g| *g));
                            let mut tokens = usage.unwrap_or_default();
                            let mut usage_estimated = false;
                            if tokens.prompt <= 0 {
                                tokens.prompt = estimated_prompt_tokens;
                                usage_estimated |= tokens.prompt > 0;
                            }
                            if tokens.completion <= 0 {
                                let chars = completion_chars_after
                                    .load(std::sync::atomic::Ordering::Relaxed);
                                tokens.completion = engine::tokens::estimate_chars(chars);
                                usage_estimated |= tokens.completion > 0;
                            }
                            if !upstream_failed && tokens.total() == 0 {
                                tracing::warn!(
                                    "Stream for model '{}' ended without usable usage or content",
                                    model_after
                                );
                            }
                            if let (Some(cell), Some(key)) =
                                (&sse_done, stream_cache_key.as_deref())
                            {
                                let body_stored = {
                                    let mut buf = cell.lock().await;
                                    std::mem::take(&mut *buf)
                                };
                                cache_stream_response(
                                    &pool_after,
                                    StreamCacheEntry {
                                        key,
                                        payload_model: &payload_model,
                                        body: &body_stored,
                                        tokens,
                                        model_actual: &model_after,
                                        key_id: key_id.as_deref(),
                                    },
                                    upstream_failed,
                                )
                                .await;
                            }
                            let (status_code, error_message) = if upstream_failed {
                                (502, Some("upstream stream error"))
                            } else {
                                (200, None)
                            };
                            let ttft_ms = ttft_cell.lock().ok().and_then(|g| super::ttft_ms(*g));
                            let _ = log_usage(
                                &pool_after,
                                usage::UsageRecord {
                                    engine: engine_after.clone(),
                                    model_requested: mreq_after,
                                    model_actual: model_after,
                                    provider_name: pname_after,
                                    provider_id: Some(provider_id_after.clone()),
                                    tokens,
                                    usage_estimated,
                                    quota_lease: quota_lease.clone(),
                                    latency_ms: latency,
                                    ttft_ms,
                                    status_code,
                                    error_message: error_message.map(str::to_string),
                                    client_name: client_after,
                                    key_id,
                                    key_masked: key_masked_after,
                                    client_ip,
                                    user_ip,
                                    connection,
                                    is_stream: true,
                                    tag: tag_after,
                                    attempts: super::usage::attempts_json(&attempts_for_log),
                                },
                            )
                            .await;
                        }
                        Ok::<bytes::Bytes, anyhow::Error>(bytes::Bytes::new())
                    }));
                    let body = footer::sse_body(frames, footer.clone(), &stream_model);
                    record_attempt(&attempts, &provider.name, "ok", Some(200));
                    let resp = Response::builder()
                        .header(axum::http::header::CONTENT_TYPE, "text/event-stream")
                        .header(axum::http::header::CACHE_CONTROL, "no-cache")
                        .header(axum::http::header::CONNECTION, "keep-alive")
                        .body(body)
                        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
                        .into_response();
                    return ExecOutcome::Response(resp);
                }
                Err(e) => {
                    usage_guard.disarm();
                    Err(e)
                }
            }
        }
        _ => {
            let api_key = state.engine.upstream_key_for(provider).await;
            crate::providers::chat_completion(
                &provider.provider_type,
                &req_payload,
                &api_key,
                provider.base_url.as_deref(),
                egress.as_ref(),
                &ctx,
            )
            .await
        }
    };
    {
        let mut active = state.active_requests.write().await;
        if let Some(pos) = active.iter().position(|a| a.id == active_id) {
            active.remove(pos);
        }
    }
    engine::domain::events::publish_active();
    match result {
        Ok(response) => {
            record_attempt(&attempts, &provider.name, "ok", Some(200));
            let latency = start.elapsed().as_millis() as i64;
            let model_actual = response.model.clone();
            let pt = response.usage.prompt_tokens as i64;
            let ct = response.usage.completion_tokens as i64;
            let cached = response.usage.cached_tokens as i64;
            let estimated_completion_tokens = engine::tokens::estimate_response_tokens(&response);
            let mut tokens = crate::providers::UsageTokens {
                prompt: pt,
                completion: ct,
                cached,
                reasoning: response.usage.reasoning_tokens(),
            };
            let mut usage_estimated = false;
            if tokens.prompt <= 0 {
                tokens.prompt = estimated_prompt_tokens;
                usage_estimated |= tokens.prompt > 0;
            }
            if tokens.completion <= 0 {
                tokens.completion = estimated_completion_tokens;
                usage_estimated |= tokens.completion > 0;
            }
            if let Some(key) = cache_key
                && let Ok(body_json) = serde_json::to_string(&response)
            {
                if body_json.len() <= MAX_CACHED_RESPONSE_BYTES {
                    let ttl = store::db::response_cache_ttl_secs(&state.pool).await;
                    if ttl > 0 {
                        let expiry = store::db::cache_expiry_at(ttl);
                        let _ = sqlx::query(
                                "INSERT INTO response_cache (key, model, response_json, prompt_tokens, completion_tokens, cached_tokens, response_kind, model_actual, key_id, expires_at) VALUES (?, ?, ?, ?, ?, ?, 'json', ?, ?, ?) ON CONFLICT(key) DO UPDATE SET response_json = excluded.response_json, prompt_tokens = excluded.prompt_tokens, completion_tokens = excluded.completion_tokens, cached_tokens = excluded.cached_tokens, response_kind = 'json', model_actual = excluded.model_actual, key_id = excluded.key_id, created_at = CURRENT_TIMESTAMP, expires_at = excluded.expires_at"
                            ).bind(key).bind(&payload.model).bind(&body_json).bind(pt).bind(ct).bind(cached).bind(&model_actual).bind(key_policy.map(|k| k.id.clone())).bind(expiry)
                            .execute(&*state.pool).await;
                    }
                } else {
                    tracing::warn!(
                        "Skipping response cache for model '{}' because response is {} bytes",
                        payload.model,
                        body_json.len()
                    );
                }
            }
            if let Err(e) = log_usage(
                &state.pool,
                usage::UsageRecord {
                    engine: state.engine.clone(),
                    model_requested: payload.model.clone(),
                    model_actual: model_actual.clone(),
                    provider_name: provider.name.clone(),
                    provider_id: Some(provider.id.clone()),
                    tokens,
                    usage_estimated,
                    quota_lease: quota_lease.clone(),
                    latency_ms: latency,
                    ttft_ms: None,
                    status_code: 200,
                    error_message: None,
                    client_name: client_name.to_string(),
                    key_id: key_policy.map(|k| k.id.clone()),
                    key_masked: key_policy.and_then(|k| k.key_prefix.clone()),
                    client_ip: client_ip.clone(),
                    user_ip: user_ip.clone(),
                    connection: connection.clone(),
                    is_stream: false,
                    tag: tag.clone(),
                    attempts: super::usage::attempts_json(&attempts),
                },
            )
            .await
            {
                tracing::error!(
                    "Failed to persist usage for model '{}': {}",
                    payload.model,
                    e
                );
                // The request is reported as failed, so the row written above
                // must not serve a later request as a successful answer.
                if let Some(key) = cache_key {
                    forget_cached_response(&state.pool, key).await;
                }
                return ExecOutcome::Response((StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":{"message":"Usage persistence failed","type":"server_error","code":"usage_persistence_failed"}}))).into_response());
            }
            state.engine.record_success(provider.id.clone()).await;
            let mut response = response;
            if let Some(text) = &footer {
                footer::append_to_completion(&mut response, text);
            }
            ExecOutcome::Response(Json(response).into_response())
        }
        Err(e) => {
            tracing::error!(
                "Provider '{}' failed for model '{}': {}",
                provider.name,
                payload.model,
                e
            );
            let retryable = provider_is_retryable(&e);
            let status = crate::providers::upstream_status(&format!("{}", e));
            record_attempt(
                &attempts,
                &provider.name,
                if retryable { "retryable" } else { "error" },
                status,
            );
            if counts_toward_breaker(retryable, status) {
                state.engine.record_failure(provider.id.clone()).await;
            }
            if retryable {
                ExecOutcome::Retryable(e)
            } else {
                state.engine.end_probe(provider.id.clone()).await;
                ExecOutcome::Response(
                    (
                        super::upstream_failure_status(&e),
                        Json(json!({
                            "error": {
                                "message": format!("Provider '{}' failed: upstream error", provider.name),
                                "type": "server_error",
                                "code": "provider_failed"
                            }
                        })),
                    )
                        .into_response(),
                )
            }
        }
    }
}
/// Whether a provider failure should count against the circuit breaker. A 429
/// is handled by failover to another provider; it is not a provider outage, so
/// it must not open the breaker. Transport errors carry no status and still
/// count, as do retryable upstream 5xx responses.
fn counts_toward_breaker(retryable: bool, status: Option<u16>) -> bool {
    retryable && status != Some(429)
}
fn provider_is_retryable(e: &anyhow::Error) -> bool {
    let msg = format!("{}", e);
    if msg.contains("transport error") {
        return true;
    }
    crate::providers::upstream_status(&msg)
        .map(crate::providers::is_retryable)
        .unwrap_or(false)
}
#[cfg(test)]
mod tests {
    use super::{StreamCacheEntry, cache_stream_response, forget_cached_response};
    use super::{counts_toward_breaker, provider_is_retryable};
    use engine::SharedState;
    use std::sync::Arc;

    async fn temp_pool(tag: &str) -> SharedState {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "raprouter-providers-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        Arc::new(store::db::init_db(path.to_str().unwrap()).await.unwrap())
    }

    fn cache_entry() -> StreamCacheEntry<'static> {
        StreamCacheEntry {
            key: "cache-key",
            payload_model: "m",
            body: "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n",
            tokens: crate::providers::UsageTokens {
                prompt: 7,
                completion: 2,
                ..Default::default()
            },
            model_actual: "m",
            key_id: None,
        }
    }

    #[tokio::test]
    async fn failed_upstream_stream_is_not_cached() {
        let pool = temp_pool("stream-cache-error").await;
        cache_stream_response(&pool, cache_entry(), true).await;
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM response_cache")
            .fetch_one(&*pool)
            .await
            .unwrap();
        assert_eq!(
            rows, 0,
            "a truncated stream must not be replayed from cache"
        );

        cache_stream_response(&pool, cache_entry(), false).await;
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM response_cache")
            .fetch_one(&*pool)
            .await
            .unwrap();
        assert_eq!(rows, 1, "a healthy stream is still cached");

        forget_cached_response(&pool, "cache-key").await;
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM response_cache")
            .fetch_one(&*pool)
            .await
            .unwrap();
        assert_eq!(rows, 0, "failed usage persistence must drop the cached row");
    }

    #[test]
    fn retryable_status_is_read_from_any_position_in_the_message() {
        for msg in [
            "HTTP 429: slow down",
            "Cursor HTTP 429: rate limited",
            "Zed POST /client/llm_tokens failed: HTTP 429: too many requests",
            "HTTP 503: overloaded",
        ] {
            assert!(
                provider_is_retryable(&anyhow::anyhow!(msg.to_string())),
                "{msg} must fail over"
            );
        }
        for msg in [
            "HTTP 400: unknown model",
            "Cursor HTTP 400: bad request",
            "Zed GET /client/users/me failed: HTTP 401: unauthorized",
            "HTTP 404: no such model",
        ] {
            assert!(
                !provider_is_retryable(&anyhow::anyhow!(msg.to_string())),
                "{msg} must surface, not fail over"
            );
        }
        assert!(provider_is_retryable(&anyhow::anyhow!(
            "transport error: connection reset by peer"
        )));
    }

    #[test]
    fn breaker_ignores_rate_limits_but_counts_real_failures() {
        assert!(!counts_toward_breaker(true, Some(429)));
        assert!(counts_toward_breaker(true, Some(503)));
        assert!(counts_toward_breaker(true, None));
        assert!(!counts_toward_breaker(false, None));
        assert!(!counts_toward_breaker(false, Some(500)));

        let limited = anyhow::anyhow!("HTTP 429: slow down");
        let outage = anyhow::anyhow!("HTTP 503: overloaded");
        let transport = anyhow::anyhow!("transport error: connection reset by peer");
        for (error, counts) in [(&limited, false), (&outage, true), (&transport, true)] {
            let retryable = provider_is_retryable(error);
            let status = crate::providers::upstream_status(&format!("{error}"));
            assert_eq!(
                counts_toward_breaker(retryable, status),
                counts,
                "unexpected breaker decision for {error}"
            );
        }
    }
}
