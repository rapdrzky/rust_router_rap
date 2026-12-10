use super::{normalize_base_url, send_with_retry};
use anyhow::Result;
use engine::domain::types::{
    ChatCompletionRequest, ChatCompletionResponse, Choice, Message, Usage,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
pub const REQUEST_TIMEOUT_SECS: u64 = 300;
pub const STREAM_READ_TIMEOUT_SECS: u64 = 120;
fn build_client(proxy: Option<&engine::egress::EgressProxy>) -> Result<reqwest::Client> {
    crate::providers::client(
        crate::providers::ClientBound::Total(crate::providers::upstream_timeout_secs(
            REQUEST_TIMEOUT_SECS,
        )),
        proxy,
    )
}
fn build_stream_client(proxy: Option<&engine::egress::EgressProxy>) -> Result<reqwest::Client> {
    crate::providers::client(
        crate::providers::ClientBound::Read(STREAM_READ_TIMEOUT_SECS),
        proxy,
    )
}
pub fn messages_headers(
    auth_header: &'static str,
    auth_value: &str,
    extra: &[(&'static str, String)],
) -> Vec<(&'static str, String)> {
    let mut headers: Vec<(&'static str, String)> = vec![
        (auth_header, auth_value.to_string()),
        ("anthropic-version", "2023-06-01".to_string()),
        ("content-type", "application/json".to_string()),
    ];
    for (k, v) in extra {
        if let Some(slot) = headers
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case(k))
        {
            slot.1 = v.clone();
        } else {
            headers.push((k, v.clone()));
        }
    }
    headers
}
fn messages_endpoint(base_url: Option<&str>, suffix: &str) -> String {
    format!(
        "{}/v1/messages{}",
        normalize_base_url(base_url, DEFAULT_BASE_URL),
        suffix
    )
}
fn anthropic_image_block(url: &str) -> Option<Value> {
    if let Some(rest) = url.strip_prefix("data:") {
        let (meta, payload) = rest.split_once(',')?;
        if !meta.split(';').any(|token| token == "base64") {
            return None;
        }
        let media_type = meta.split(';').next().unwrap_or("application/octet-stream");
        return Some(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": media_type,
                "data": payload,
            }
        }));
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        return Some(json!({
            "type": "image",
            "source": { "type": "url", "url": url }
        }));
    }
    None
}

fn openai_content_to_anthropic(content: &Value) -> Value {
    match content {
        Value::String(text) => Value::String(text.clone()),
        Value::Array(parts) => {
            let converted: Vec<Value> = parts
                .iter()
                .filter_map(|part| match part["type"].as_str() {
                    Some("text") | None => part
                        .get("text")
                        .and_then(Value::as_str)
                        .map(|text| json!({ "type": "text", "text": text })),
                    Some("image_url") => {
                        let url = part["image_url"]["url"]
                            .as_str()
                            .or_else(|| part["image_url"].as_str())?;
                        anthropic_image_block(url)
                    }
                    Some("image") if part.get("source").is_some() => Some(part.clone()),
                    _ => None,
                })
                .collect();
            if converted.is_empty() {
                Value::Null
            } else {
                Value::Array(converted)
            }
        }
        other => other.clone(),
    }
}

fn openai_tool_to_anthropic(tool: &Value) -> Option<Value> {
    if tool.get("input_schema").is_some() {
        return Some(tool.clone());
    }
    let function = tool.get("function")?;
    let name = function.get("name")?.clone();
    let mut out = json!({
        "name": name,
        "input_schema": function
            .get("parameters")
            .cloned()
            .unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
    });
    if let Some(description) = function.get("description").filter(|v| !v.is_null()) {
        out["description"] = description.clone();
    }
    if let Some(cache_control) = tool.get("cache_control") {
        out["cache_control"] = cache_control.clone();
    }
    Some(out)
}

fn openai_tools_to_anthropic(tools: &Value) -> Option<Value> {
    let array = tools.as_array()?;
    let converted: Vec<Value> = array.iter().filter_map(openai_tool_to_anthropic).collect();
    (!converted.is_empty()).then_some(Value::Array(converted))
}

fn openai_tool_choice_to_anthropic(choice: &Value) -> Option<Value> {
    match choice {
        Value::String(name) => match name.as_str() {
            "auto" => Some(json!({ "type": "auto" })),
            "none" => None,
            "required" | "any" => Some(json!({ "type": "any" })),
            _ => None,
        },
        Value::Object(_) => {
            if choice.get("type").and_then(Value::as_str) == Some("function") {
                let name = choice.get("function")?.get("name")?.clone();
                return Some(json!({ "type": "tool", "name": name }));
            }
            Some(choice.clone())
        }
        _ => None,
    }
}

fn openai_to_anthropic(req: &ChatCompletionRequest) -> (Option<String>, Vec<Value>) {
    let mut system_parts: Vec<String> = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    let mut pending_tool_results: Vec<Value> = Vec::new();
    fn text_of(content: &Value) -> String {
        match content {
            Value::String(s) => s.clone(),
            Value::Array(blocks) => blocks
                .iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        }
    }
    fn flush_tools(messages: &mut Vec<Value>, pending: &mut Vec<Value>) {
        if !pending.is_empty() {
            messages.push(json!({
                "role": "user",
                "content": std::mem::take(pending),
            }));
        }
    }
    for msg in &req.messages {
        if msg.role == "system" {
            system_parts.push(text_of(&msg.content));
            continue;
        }
        if msg.role == "tool" {
            if let Some(id) = msg.tool_call_id.as_ref().and_then(Value::as_str) {
                pending_tool_results.push(json!({
                    "type": "tool_result",
                    "tool_use_id": id,
                    "content": text_of(&msg.content),
                }));
            }
            continue;
        }
        flush_tools(&mut messages, &mut pending_tool_results);
        if msg.role == "assistant" {
            let mut content = match &msg.content {
                Value::Array(parts) => Value::Array(
                    parts
                        .iter()
                        .filter_map(|part| {
                            part.get("text")
                                .and_then(Value::as_str)
                                .map(|text| json!({ "type": "text", "text": text }))
                        })
                        .collect(),
                ),
                Value::String(text) if !text.is_empty() => {
                    json!([{ "type": "text", "text": text }])
                }
                _ => json!([]),
            };
            if let Some(Value::Array(calls)) = &msg.tool_calls
                && let Some(blocks) = content.as_array_mut()
            {
                for call in calls {
                    let id = call["id"].as_str().unwrap_or("");
                    let name = call["function"]["name"].as_str().unwrap_or("");
                    let input = call["function"]["arguments"]
                        .as_str()
                        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                        .unwrap_or_else(|| json!({}));
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": id,
                        "name": name,
                        "input": input,
                    }));
                }
            }
            messages.push(json!({ "role": "assistant", "content": content }));
        } else {
            messages.push(json!({
                "role": msg.role,
                "content": openai_content_to_anthropic(&msg.content),
            }));
        }
    }
    flush_tools(&mut messages, &mut pending_tool_results);
    let system = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n"))
    };
    (system, messages)
}

fn anthropic_usage_totals(usage: &Value) -> (i64, i64) {
    let input = usage["input_tokens"].as_i64().unwrap_or(0);
    let cache_creation = usage["cache_creation_input_tokens"].as_i64().unwrap_or(0);
    let cache_read = usage["cache_read_input_tokens"].as_i64().unwrap_or(0);
    (input + cache_creation + cache_read, cache_read)
}

fn anthropic_to_openai(resp: Value) -> Result<ChatCompletionResponse> {
    let id = resp["id"].as_str().unwrap_or("msg-anthropic").to_string();
    let model = resp["model"].as_str().unwrap_or("claude").to_string();
    let mut text = String::new();
    let mut tool_calls: Vec<Value> = Vec::new();
    let mut reasoning = Vec::new();
    if let Some(blocks) = resp["content"].as_array() {
        for block in blocks {
            match block["type"].as_str() {
                Some("text") => {
                    if let Some(chunk) = block["text"].as_str() {
                        text.push_str(chunk);
                    }
                }
                Some("thinking") => {
                    if let Some(chunk) = block["thinking"].as_str() {
                        reasoning.push(chunk.to_string());
                    }
                }
                Some("tool_use") => {
                    let arguments =
                        serde_json::to_string(&block["input"]).unwrap_or_else(|_| "{}".to_string());
                    tool_calls.push(json!({
                        "id": block["id"],
                        "type": "function",
                        "function": {
                            "name": block["name"],
                            "arguments": arguments,
                        }
                    }));
                }
                _ => {}
            }
        }
    }
    let stop_reason = resp["stop_reason"].as_str().unwrap_or("end_turn");
    let finish_reason = match stop_reason {
        "max_tokens" => "length",
        "tool_use" => "tool_calls",
        "refusal" => "content_filter",
        _ => "stop",
    };
    let (prompt_tokens, cached_tokens) = anthropic_usage_totals(&resp["usage"]);
    let completion_tokens = resp["usage"]["output_tokens"].as_u64().unwrap_or(0) as i64;
    Ok(ChatCompletionResponse {
        id,
        object: "chat.completion".to_string(),
        created: chrono::Utc::now().timestamp() as u64,
        model,
        choices: vec![Choice {
            index: 0,
            message: Message {
                role: "assistant".to_string(),
                content: if text.is_empty() {
                    Value::Null
                } else {
                    Value::String(text)
                },
                tool_calls: (!tool_calls.is_empty()).then(|| json!(tool_calls)),
                reasoning_content: (!reasoning.is_empty())
                    .then(|| Value::String(reasoning.join("\n"))),
                ..Default::default()
            },
            finish_reason: finish_reason.to_string(),
            extra: Default::default(),
        }],
        usage: Usage {
            prompt_tokens: prompt_tokens.max(0) as u32,
            completion_tokens: completion_tokens.max(0) as u32,
            total_tokens: (prompt_tokens + completion_tokens).max(0) as u32,
            cached_tokens: cached_tokens.max(0) as u32,
            extra: Default::default(),
        },
        extra: Default::default(),
    })
}
fn request_body(req: &ChatCompletionRequest, stream: bool) -> Value {
    let (system, messages) = openai_to_anthropic(req);
    let mut body = json!({
        "model": req.model,
        "messages": messages,
        "max_tokens": req.max_tokens.unwrap_or(4096),
    });
    if stream {
        body["stream"] = json!(true);
    }
    if let Some(system) = system {
        body["system"] = json!(system);
    }
    let tools_disabled = matches!(
        req.tool_choice.as_ref(),
        Some(Value::String(choice)) if choice == "none"
    );
    if !tools_disabled {
        if let Some(tools) = req.tools.as_ref().and_then(openai_tools_to_anthropic) {
            body["tools"] = tools;
        }
        if let Some(tool_choice) = req
            .tool_choice
            .as_ref()
            .and_then(openai_tool_choice_to_anthropic)
        {
            body["tool_choice"] = tool_choice;
        }
    }
    if let Some(temperature) = req.temperature {
        body["temperature"] = json!(temperature);
    }
    if let Some(top_p) = req.top_p {
        body["top_p"] = json!(top_p);
    }
    if let Some(stop) = &req.stop {
        let stops: Vec<String> = match stop {
            Value::String(one) => vec![one.clone()],
            Value::Array(values) => values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            _ => Vec::new(),
        };
        if !stops.is_empty() {
            body["stop_sequences"] = json!(stops);
        }
    }
    for key in ["top_k", "metadata", "thinking"] {
        if let Some(value) = req.extra.get(key) {
            body[key] = value.clone();
        }
    }
    body
}

pub async fn chat_completion(
    req: &ChatCompletionRequest,
    api_key: &str,
    base_url: Option<&str>,
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<ChatCompletionResponse> {
    chat_completion_with(req, "x-api-key", api_key, base_url, &[], "", proxy, ctx).await
}
#[allow(clippy::too_many_arguments)]
pub async fn chat_completion_with(
    req: &ChatCompletionRequest,
    auth_header: &'static str,
    auth_value: &str,
    base_url: Option<&str>,
    extra_headers: &[(&'static str, String)],
    path_suffix: &str,
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<ChatCompletionResponse> {
    let endpoint = messages_endpoint(base_url, path_suffix);
    let body = request_body(req, false);
    let resp = send_with_retry(
        &build_client(proxy)?,
        reqwest::Method::POST,
        &endpoint,
        &messages_headers(auth_header, auth_value, extra_headers),
        &body,
        proxy,
        ctx,
    )
    .await?;
    let json_resp: Value = serde_json::from_str(&super::read_limited_body(resp).await?)?;
    anthropic_to_openai(json_resp)
}
pub async fn stream_chat_completion(
    req: &ChatCompletionRequest,
    api_key: &str,
    base_url: Option<&str>,
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<futures_util::stream::BoxStream<'static, Result<String, anyhow::Error>>> {
    stream_chat_completion_with(req, "x-api-key", api_key, base_url, &[], "", proxy, ctx).await
}
#[allow(clippy::too_many_arguments)]
pub async fn stream_chat_completion_with(
    req: &ChatCompletionRequest,
    auth_header: &'static str,
    auth_value: &str,
    base_url: Option<&str>,
    extra_headers: &[(&'static str, String)],
    path_suffix: &str,
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<futures_util::stream::BoxStream<'static, Result<String, anyhow::Error>>> {
    let endpoint = messages_endpoint(base_url, path_suffix);
    let body = request_body(req, true);
    let mut headers = messages_headers(auth_header, auth_value, extra_headers);
    headers.push(("accept", "text/event-stream".to_string()));
    let resp = send_with_retry(
        &build_stream_client(proxy)?,
        reqwest::Method::POST,
        &endpoint,
        &headers,
        &body,
        proxy,
        ctx,
    )
    .await?;
    let mut carry = String::new();
    let mut byte_carry = Vec::new();
    let mut done_sent = false;
    let started = std::time::Instant::now();
    let probe = ctx.ttft.clone();
    let usage_probe = ctx.usage.clone();
    let mut prompt_tokens: i64 = 0;
    let mut cached_tokens: i64 = 0;
    let mut completion_tokens: i64 = 0;
    let mut tool_ordinals: std::collections::HashMap<u64, u64> = std::collections::HashMap::new();
    let mut next_tool: u64 = 0;
    let mut model_name = req.model.clone();
    let stream = resp
        .bytes_stream()
        .map(move |chunk| -> Result<String, anyhow::Error> {
            let bytes = chunk?;
            super::stamp_ttft(&probe, started);
            let text = super::decode_utf8_chunk(&mut byte_carry, &bytes);
            let mut output = String::new();
            for data in super::drain_sse_data(&text, &mut carry) {
                if data == "[DONE]" {
                    if !done_sent {
                        done_sent = true;
                        output.push_str("data: [DONE]\n\n");
                    }
                    continue;
                }
                let Ok(ev) = serde_json::from_str::<Value>(&data) else {
                    tracing::debug!(
                        "anthropic stream: unparseable SSE payload dropped ({} bytes)",
                        data.len()
                    );
                    continue;
                };
                let ev_type = ev["type"].as_str().unwrap_or("");
                let model = model_name.clone();
                if ev_type == "message_start" {
                    if let Some(name) = ev["message"]["model"].as_str() {
                        model_name = name.to_string();
                    }
                    let (prompt, cached) = anthropic_usage_totals(&ev["message"]["usage"]);
                    prompt_tokens = prompt;
                    cached_tokens = cached;
                    super::record_usage(
                        &usage_probe,
                        super::UsageTokens {
                            prompt: prompt_tokens,
                            completion: completion_tokens,
                            cached: cached_tokens,
                            reasoning: 0,
                        },
                    );
                } else if ev_type == "content_block_start"
                    && ev["content_block"]["type"].as_str() == Some("tool_use")
                {
                    let block_index = ev["index"].as_u64().unwrap_or(next_tool);
                    let ordinal = *tool_ordinals.entry(block_index).or_insert_with(|| {
                        let ordinal = next_tool;
                        next_tool += 1;
                        ordinal
                    });
                    let call = json!({
                        "index": ordinal,
                        "id": ev["content_block"]["id"],
                        "type": "function",
                        "function": {
                            "name": ev["content_block"]["name"],
                            "arguments": ""
                        }
                    });
                    let chunk_json = json!({
                        "id": "chatcmpl-anthropic",
                        "object": "chat.completion.chunk",
                        "created": chrono::Utc::now().timestamp() as u64,
                        "model": model,
                        "choices": [{
                            "index": 0,
                            "delta": { "role": "assistant", "tool_calls": [call] },
                            "finish_reason": null
                        }]
                    });
                    output.push_str(&format!("data: {}\n\n", chunk_json));
                } else if ev_type == "content_block_delta" {
                    if let Some(thinking) = ev["delta"]["thinking"].as_str() {
                        let chunk_json = json!({
                            "id": "chatcmpl-anthropic",
                            "object": "chat.completion.chunk",
                            "created": chrono::Utc::now().timestamp() as u64,
                            "model": ev["model"].as_str().unwrap_or("claude"),
                            "choices": [{
                                "index": 0,
                                "delta": { "role": "assistant", "reasoning_content": thinking },
                                "finish_reason": null
                            }]
                        });
                        output.push_str(&format!("data: {}\n\n", chunk_json));
                    } else if let Some(delta_text) = ev["delta"]["text"].as_str() {
                        let chunk_json = json!({
                            "id": "chatcmpl-anthropic",
                            "object": "chat.completion.chunk",
                            "created": chrono::Utc::now().timestamp() as u64,
                            "model": ev["model"].as_str().unwrap_or("claude"),
                            "choices": [{
                                "index": 0,
                                "delta": { "role": "assistant", "content": delta_text },
                                "finish_reason": null
                            }]
                        });
                        output.push_str(&format!("data: {}\n\n", chunk_json));
                    } else if let Some(partial_json) = ev["delta"]["partial_json"].as_str() {
                        let block_index = ev["index"].as_u64().unwrap_or(0);
                        let ordinal = *tool_ordinals.entry(block_index).or_insert_with(|| {
                            let ordinal = next_tool;
                            next_tool += 1;
                            ordinal
                        });
                        let chunk_json = json!({
                            "id": "chatcmpl-anthropic",
                            "object": "chat.completion.chunk",
                            "created": chrono::Utc::now().timestamp() as u64,
                            "model": model,
                            "choices": [{
                                "index": 0,
                                "delta": { "tool_calls": [{
                                    "index": ordinal,
                                    "function": { "arguments": partial_json }
                                }] },
                                "finish_reason": null
                            }]
                        });
                        output.push_str(&format!("data: {}\n\n", chunk_json));
                    }
                } else if ev_type == "message_delta" {
                    if let Some(output) = ev["usage"]["output_tokens"].as_i64() {
                        completion_tokens = output;
                    }
                    if ev["usage"].get("input_tokens").is_some()
                        || ev["usage"].get("cache_read_input_tokens").is_some()
                    {
                        let (prompt, cached) = anthropic_usage_totals(&ev["usage"]);
                        prompt_tokens = prompt;
                        cached_tokens = cached;
                    }
                    super::record_usage(
                        &usage_probe,
                        super::UsageTokens {
                            prompt: prompt_tokens,
                            completion: completion_tokens,
                            cached: cached_tokens,
                            reasoning: 0,
                        },
                    );
                    let finish_reason = match ev["delta"]["stop_reason"].as_str() {
                        Some("max_tokens") => "length",
                        Some("tool_use") => "tool_calls",
                        _ => "stop",
                    };
                    let mut finish_json = json!({
                        "id": "chatcmpl-anthropic",
                        "object": "chat.completion.chunk",
                        "created": chrono::Utc::now().timestamp() as u64,
                        "model": model,
                        "choices": [{
                            "index": 0,
                            "delta": {},
                            "finish_reason": finish_reason
                        }]
                    });
                    if prompt_tokens > 0 || completion_tokens > 0 {
                        finish_json["usage"] = json!({
                            "prompt_tokens": prompt_tokens.max(0),
                            "completion_tokens": completion_tokens.max(0),
                            "total_tokens": (prompt_tokens + completion_tokens).max(0),
                            "cached_tokens": cached_tokens.max(0),
                        });
                    }
                    output.push_str(&format!("data: {}\n\n", finish_json));
                } else if ev_type == "error" {
                    output.push_str(&format!("data: {}\n\n", json!({ "error": ev["error"] })));
                } else if ev_type == "message_stop" && !done_sent {
                    done_sent = true;
                    output.push_str("data: [DONE]\n\n");
                }
            }
            Ok(output)
        });
    Ok(Box::pin(stream))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_converts_openai_tools_and_images() {
        let req: ChatCompletionRequest = serde_json::from_value(json!({
            "model": "claude-x",
            "messages": [{
                "role": "user",
                "content": [
                    { "type": "text", "text": "look" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAA" } }
                ]
            }],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "get_weather",
                    "description": "Weather",
                    "parameters": { "type": "object", "properties": { "city": { "type": "string" } } }
                }
            }],
            "tool_choice": { "type": "function", "function": { "name": "get_weather" } }
        }))
        .unwrap();
        let body = request_body(&req, false);
        assert_eq!(body["tools"][0]["name"], "get_weather");
        assert_eq!(
            body["tools"][0]["input_schema"]["properties"]["city"]["type"],
            "string"
        );
        assert_eq!(body["tool_choice"]["type"], "tool");
        assert_eq!(body["tool_choice"]["name"], "get_weather");
        assert_eq!(body["messages"][0]["content"][1]["type"], "image");
        assert_eq!(
            body["messages"][0]["content"][1]["source"]["media_type"],
            "image/png"
        );
        assert!(body.get("system").is_none());
    }

    #[test]
    fn body_forwards_sampling_and_stop_sequences() {
        let req: ChatCompletionRequest = serde_json::from_value(json!({
            "model": "claude-x",
            "messages": [{ "role": "user", "content": "hi" }],
            "temperature": 0.25,
            "top_p": 0.5,
            "stop": ["END"]
        }))
        .unwrap();
        let body = request_body(&req, false);
        assert_eq!(body["temperature"], 0.25);
        assert_eq!(body["top_p"], 0.5);
        assert_eq!(body["stop_sequences"][0], "END");
    }
    #[test]
    fn response_maps_tool_use_usage_and_stop_reason() {
        let parsed = anthropic_to_openai(json!({
            "id": "msg_1",
            "model": "claude-x",
            "content": [
                { "type": "text", "text": "working" },
                { "type": "tool_use", "id": "tu_1", "name": "get", "input": { "a": 1 } }
            ],
            "stop_reason": "tool_use",
            "usage": {
                "input_tokens": 10,
                "cache_creation_input_tokens": 2,
                "cache_read_input_tokens": 4,
                "output_tokens": 7
            }
        }))
        .unwrap();
        let choice = &parsed.choices[0];
        assert_eq!(choice.finish_reason, "tool_calls");
        assert_eq!(choice.message.content, json!("working"));
        assert_eq!(choice.message.tool_calls.as_ref().unwrap()[0]["id"], "tu_1");
        assert_eq!(
            choice.message.tool_calls.as_ref().unwrap()[0]["function"]["arguments"],
            "{\"a\":1}"
        );
        assert_eq!(parsed.usage.prompt_tokens, 16);
        assert_eq!(parsed.usage.completion_tokens, 7);
        assert_eq!(parsed.usage.cached_tokens, 4);
    }
}
