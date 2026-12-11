use anyhow::Result;
use engine::domain::types::{
    ChatCompletionRequest, ChatCompletionResponse, Choice, Message, Usage,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
pub const DEFAULT_BASE_URL: &str = "https://chatgpt.com";
pub const RESPONSES_PATH: &str = "/backend-api/codex/responses";
pub const REQUEST_TIMEOUT_SECS: u64 = 300;
pub const STREAM_READ_TIMEOUT_SECS: u64 = 180;
const CODEX_CLI_VERSION: &str = "0.159.0";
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
fn endpoint(base_url: Option<&str>) -> String {
    format!(
        "{}{RESPONSES_PATH}",
        crate::providers::normalize_base_url(base_url, DEFAULT_BASE_URL)
    )
}
#[cfg(test)]
mod endpoint_tests {
    use super::{DEFAULT_BASE_URL, endpoint};

    #[test]
    fn oauth_endpoint_appends_responses_path_once() {
        assert_eq!(
            endpoint(Some("https://chatgpt.com")),
            "https://chatgpt.com/backend-api/codex/responses"
        );
    }

    #[test]
    fn default_endpoint_uses_chatgpt_base() {
        assert_eq!(
            endpoint(None),
            format!("{DEFAULT_BASE_URL}/backend-api/codex/responses")
        );
    }
}
fn headers(api_key: &str) -> Vec<(&'static str, String)> {
    vec![
        ("authorization", format!("Bearer {api_key}")),
        ("content-type", "application/json".to_string()),
        ("openai-beta", "codex-1".to_string()),
        ("originator", "codex_cli_rs".to_string()),
        ("user-agent", format!("codex_cli_rs/{CODEX_CLI_VERSION}")),
        ("version", CODEX_CLI_VERSION.to_string()),
    ]
}
fn responses_message(m: &Message) -> Value {
    if matches!(m.role.as_str(), "tool" | "function") {
        let call_id = m
            .tool_call_id
            .as_ref()
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let output = match &m.content {
            Value::String(s) => s.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|p| {
                    p.get("text")
                        .or_else(|| p.get("input_text"))
                        .and_then(|t| t.as_str())
                })
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        return json!({ "type": "function_call_output", "call_id": call_id, "output": output });
    }
    let role = match m.role.as_str() {
        "system" => "system",
        "assistant" => "assistant",
        _ => "user",
    };
    let content = match &m.content {
        Value::String(s) => json!([{ "type": "input_text", "text": s }]),
        Value::Array(_) => m.content.clone(),
        _ => json!([]),
    };
    let mut msg = json!({ "role": role, "content": content });
    if let Some(tc) = &m.tool_calls {
        msg["tool_calls"] = tc.clone();
    }
    if let Some(tid) = &m.tool_call_id {
        msg["tool_call_id"] = tid.clone();
    }
    msg
}
fn responses_tools(tools: &Value) -> Option<Value> {
    let array = tools.as_array()?;
    let converted: Vec<Value> = array
        .iter()
        .map(|tool| {
            let Some(function) = tool.get("function") else {
                return tool.clone();
            };
            let mut out = json!({
                "type": "function",
                "name": function["name"],
                "parameters": function
                    .get("parameters")
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
            });
            if let Some(description) = function.get("description").filter(|v| !v.is_null()) {
                out["description"] = description.clone();
            }
            out
        })
        .collect();
    (!converted.is_empty()).then_some(Value::Array(converted))
}

fn responses_tool_choice(choice: &Value) -> Option<Value> {
    if choice.get("type").and_then(Value::as_str) == Some("function") {
        return choice
            .get("function")
            .and_then(|function| function.get("name"))
            .map(|name| json!({ "type": "function", "name": name }));
    }
    Some(choice.clone())
}

fn responses_input(messages: &[Message]) -> Vec<Value> {
    let mut input = Vec::new();
    for message in messages {
        let calls = message.tool_calls.as_ref().and_then(Value::as_array);
        if message.role == "assistant" && calls.is_some_and(|calls| !calls.is_empty()) {
            let text = match &message.content {
                Value::String(text) if !text.is_empty() => Some(text.clone()),
                Value::Array(parts) if !parts.is_empty() => Some(
                    parts
                        .iter()
                        .filter_map(|p| p["text"].as_str())
                        .collect::<String>(),
                ),
                _ => None,
            };
            if let Some(text) = text {
                input.push(json!({ "role": "assistant", "content": text }));
            }
            if let Some(calls) = calls {
                for call in calls {
                    input.push(json!({
                        "type": "function_call",
                        "call_id": call["id"],
                        "name": call["function"]["name"],
                        "arguments": call["function"]["arguments"],
                    }));
                }
            }
        } else {
            input.push(responses_message(message));
        }
    }
    input
}

fn responses_body(req: &ChatCompletionRequest) -> Value {
    let input = responses_input(&req.messages);
    let mut body = json!({
        "model": req.model,
        "input": input,
    });
    if req.stream {
        body["stream"] = json!(true);
    }
    if let Some(t) = req.max_tokens {
        body["max_output_tokens"] = json!(t);
    }
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(tools) = req.tools.as_ref().and_then(responses_tools) {
        body["tools"] = tools;
    }
    if let Some(tool_choice) = req.tool_choice.as_ref().and_then(responses_tool_choice) {
        body["tool_choice"] = tool_choice;
    }
    for (k, v) in &req.extra {
        if body.get(k).is_none() {
            body[k] = v.clone();
        }
    }
    body
}
fn response_text(resp: &Value) -> String {
    let mut out = String::new();
    if let Some(output) = resp["output"].as_array() {
        for item in output {
            if item["type"] == "message"
                && let Some(content) = item["content"].as_array()
            {
                for part in content {
                    if let Some(t) = part["text"].as_str() {
                        out.push_str(t);
                    }
                }
            }
        }
    }
    out
}
fn finish_label(ev: &Value, has_tool: bool) -> &'static str {
    if has_tool {
        return "tool_calls";
    }
    if finish_of(ev) == "length" {
        "length"
    } else {
        "stop"
    }
}
fn response_tool_calls(resp: &Value) -> Vec<Value> {
    let mut calls = Vec::new();
    if let Some(output) = resp["output"].as_array() {
        for item in output {
            if item["type"].as_str() != Some("function_call") {
                continue;
            }
            let id = item["call_id"]
                .as_str()
                .or_else(|| item["id"].as_str())
                .unwrap_or("");
            let arguments = item["arguments"].as_str().unwrap_or("{}");
            calls.push(json!({
                "id": id,
                "type": "function",
                "function": {
                    "name": item["name"],
                    "arguments": arguments,
                }
            }));
        }
    }
    calls
}
fn usage_of(resp: &Value) -> Usage {
    let resp = resp.get("response").unwrap_or(resp);
    let u = &resp["usage"];
    let pt = u["input_tokens"].as_u64().unwrap_or(0) as u32;
    let ct = u["output_tokens"].as_u64().unwrap_or(0) as u32;
    let mut extra = serde_json::Map::new();
    if let Some(details) = u.get("output_tokens_details").filter(|v| !v.is_null()) {
        // Keep the reasoning breakdown: without it `Usage::reasoning_tokens`
        // reports zero and thinking tokens are silently unbilled.
        extra.insert("output_tokens_details".to_string(), details.clone());
    }
    Usage {
        prompt_tokens: pt,
        completion_tokens: ct,
        total_tokens: pt + ct,
        cached_tokens: u["input_tokens_details"]["cached_tokens"]
            .as_u64()
            .unwrap_or(0) as u32,
        extra,
    }
}
fn finish_of(resp: &Value) -> String {
    let resp = resp.get("response").unwrap_or(resp);
    match resp["status"].as_str() {
        Some("completed") => "stop",
        Some("incomplete")
            if resp["incomplete_details"]["reason"].as_str() == Some("max_output_tokens") =>
        {
            "length"
        }
        Some("incomplete") => "stop",
        _ => "stop",
    }
    .to_string()
}
pub async fn chat_completion(
    req: &ChatCompletionRequest,
    api_key: &str,
    base_url: Option<&str>,
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<ChatCompletionResponse> {
    let body = responses_body(req);
    let url = endpoint(base_url);
    let resp = crate::providers::send_with_retry(
        &build_client(proxy)?,
        reqwest::Method::POST,
        &url,
        &headers(api_key),
        &body,
        proxy,
        ctx,
    )
    .await?;
    let text = crate::providers::read_limited_body(resp).await?;
    let parsed: Value = serde_json::from_str(&text)?;
    if parsed.get("error").is_some() {
        anyhow::bail!("codex upstream error: {parsed}");
    }
    let tool_calls = response_tool_calls(&parsed);
    let finish_reason = if tool_calls.is_empty() {
        finish_of(&parsed)
    } else {
        "tool_calls".to_string()
    };
    Ok(ChatCompletionResponse {
        id: parsed["id"].as_str().unwrap_or("codex").to_string(),
        object: "chat.completion".to_string(),
        created: parsed["created_at"]
            .as_i64()
            .unwrap_or_else(|| chrono::Utc::now().timestamp()) as u64,
        model: parsed["model"].as_str().unwrap_or(&req.model).to_string(),
        choices: vec![Choice {
            index: 0,
            message: Message {
                role: "assistant".to_string(),
                content: Value::String(response_text(&parsed)),
                tool_calls: (!tool_calls.is_empty()).then(|| json!(tool_calls)),
                ..Default::default()
            },
            finish_reason,
            extra: Default::default(),
        }],
        usage: usage_of(&parsed),
        extra: Default::default(),
    })
}
#[derive(Default)]
struct StreamState {
    done: bool,
    /// Set when the stream ends in an upstream failure. `stream_chat_completion`
    /// turns this into an `Err`, which the proxy layer converts into a
    /// structured `upstream_stream_error` frame plus `record_failure`.
    error: Option<anyhow::Error>,
    has_tool: bool,
    tools: std::collections::HashMap<String, u64>,
    next_tool: u64,
}

fn truncate_utf8(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

/// Pull the code/message out of a `response.failed` or top-level `error` event.
fn failure_detail(ev: &Value) -> String {
    let code = ev["error"]["code"]
        .as_str()
        .or_else(|| ev["response"]["error"]["code"].as_str())
        .or_else(|| ev["code"].as_str());
    let message = ev["error"]["message"]
        .as_str()
        .or_else(|| ev["response"]["error"]["message"].as_str())
        .or_else(|| ev["message"].as_str());
    let detail = match (code, message) {
        (Some(c), Some(m)) => format!("{m} (code: {c})"),
        (Some(c), None) => format!("code: {c}"),
        (None, Some(m)) => m.to_string(),
        (None, None) => ev.to_string(),
    };
    truncate_utf8(&detail, 300)
}

fn event_key(ev: &Value) -> String {
    ev["item_id"]
        .as_str()
        .map(str::to_string)
        .or_else(|| ev["item"]["id"].as_str().map(str::to_string))
        .unwrap_or_else(|| format!("idx:{}", ev["output_index"].as_u64().unwrap_or(0)))
}

impl StreamState {
    fn tool_ordinal(&mut self, key: &str) -> u64 {
        if let Some(ordinal) = self.tools.get(key) {
            return *ordinal;
        }
        let ordinal = self.next_tool;
        self.next_tool += 1;
        self.tools.insert(key.to_string(), ordinal);
        self.has_tool = true;
        ordinal
    }
}

fn stream_events(ev: &Value, model: &str, st: &mut StreamState) -> String {
    let mut output = String::new();
    match ev["type"].as_str() {
        Some("response.output_item.added") => {
            let item = &ev["item"];
            if item["type"].as_str() == Some("function_call") {
                let key = event_key(ev);
                let ordinal = st.tool_ordinal(&key);
                let call = json!({
                    "index": ordinal,
                    "id": item["call_id"].as_str().or(item["id"].as_str()).unwrap_or(""),
                    "type": "function",
                    "function": {
                        "name": item["name"],
                        "arguments": ""
                    }
                });
                output.push_str(&format!(
                    "data: {}\n\n",
                    json!({
                        "id": "chatcmpl-codex",
                        "object": "chat.completion.chunk",
                        "created": chrono::Utc::now().timestamp() as u64,
                        "model": model,
                        "choices": [{ "index": 0, "delta": { "tool_calls": [call] }, "finish_reason": null }]
                    })
                ));
            }
        }
        Some("response.function_call_arguments.delta") => {
            if let Some(delta) = ev["delta"].as_str()
                && !delta.is_empty()
            {
                let key = event_key(ev);
                let ordinal = st.tool_ordinal(&key);
                output.push_str(&format!(
                    "data: {}\n\n",
                    json!({
                        "id": "chatcmpl-codex",
                        "object": "chat.completion.chunk",
                        "created": chrono::Utc::now().timestamp() as u64,
                        "model": model,
                        "choices": [{ "index": 0, "delta": { "tool_calls": [{
                            "index": ordinal,
                            "function": { "arguments": delta }
                        }] }, "finish_reason": null }]
                    })
                ));
            }
        }
        Some("response.output_text.delta") => {
            if let Some(delta) = ev["delta"].as_str()
                && !delta.is_empty()
            {
                output.push_str(&format!(
                        "data: {}\n\n",
                        json!({
                            "id": "chatcmpl-codex",
                            "object": "chat.completion.chunk",
                            "created": chrono::Utc::now().timestamp() as u64,
                            "model": model,
                            "choices": [{ "index": 0, "delta": { "content": delta }, "finish_reason": null }]
                        })
                    ));
            }
        }
        Some("response.completed") => {
            if !st.done {
                st.done = true;
                output.push_str(&format!(
                    "data: {}\n\n",
                    json!({
                        "id": "chatcmpl-codex",
                        "object": "chat.completion.chunk",
                        "created": chrono::Utc::now().timestamp() as u64,
                        "model": model,
                        "choices": [{ "index": 0, "delta": {}, "finish_reason": finish_label(ev, st.has_tool) }]
                    })
                ));
                output.push_str("data: [DONE]\n\n");
            }
        }
        Some("response.failed") | Some("error") if !st.done => {
            st.done = true;
            let kind = ev["type"].as_str().unwrap_or("error");
            st.error = Some(anyhow::anyhow!(
                "codex upstream {kind}: {}",
                failure_detail(ev)
            ));
        }
        _ => {}
    }
    output
}
pub async fn stream_chat_completion(
    req: &ChatCompletionRequest,
    api_key: &str,
    base_url: Option<&str>,
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<futures_util::stream::BoxStream<'static, Result<String, anyhow::Error>>> {
    let body = responses_body(req);
    let url = endpoint(base_url);
    let model = req.model.clone();
    let mut hs = headers(api_key);
    hs.push(("accept", "text/event-stream".to_string()));
    let resp = crate::providers::send_with_retry(
        &build_stream_client(proxy)?,
        reqwest::Method::POST,
        &url,
        &hs,
        &body,
        proxy,
        ctx,
    )
    .await?;
    let mut carry = String::new();
    let mut byte_carry = Vec::new();
    let mut state = StreamState::default();
    let probe = ctx.ttft.clone();
    let usage_probe = ctx.usage.clone();
    Ok(resp
        .bytes_stream()
        .map(move |chunk| -> Result<String, anyhow::Error> {
            let bytes = chunk?;
            crate::providers::stamp_ttft(&probe);
            let text = crate::providers::decode_utf8_chunk(&mut byte_carry, &bytes);
            let mut output = String::new();
            for data in crate::providers::drain_sse_data(&text, &mut carry) {
                if data == "[DONE]" {
                    if !state.done {
                        state.done = true;
                        output.push_str("data: [DONE]\n\n");
                    }
                    continue;
                }
                let Ok(ev) = serde_json::from_str::<Value>(&data) else {
                    continue;
                };
                if matches!(
                    ev["type"].as_str(),
                    Some("response.completed") | Some("response.incomplete")
                ) {
                    let usage = usage_of(&ev);
                    super::record_usage(
                        &usage_probe,
                        super::UsageTokens {
                            prompt: usage.prompt_tokens as i64,
                            completion: usage.completion_tokens as i64,
                            cached: usage.cached_tokens as i64,
                            reasoning: usage.reasoning_tokens(),
                        },
                    );
                }
                output.push_str(&stream_events(&ev, &model, &mut state));
            }
            if let Some(err) = state.error.take() {
                return Err(err);
            }
            Ok(output)
        })
        .boxed())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn responses_body_translates_messages() {
        let req = ChatCompletionRequest {
            model: "gpt-5.6-sol".to_string(),
            messages: vec![
                Message {
                    role: "system".to_string(),
                    content: Value::String("be terse".to_string()),
                    ..Default::default()
                },
                Message {
                    role: "user".to_string(),
                    content: Value::String("hello".to_string()),
                    ..Default::default()
                },
            ],
            stream: true,
            max_tokens: Some(128),
            ..Default::default()
        };
        let body = responses_body(&req);
        assert_eq!(body["model"], "gpt-5.6-sol");
        assert_eq!(body["stream"], true);
        assert_eq!(body["max_output_tokens"], 128);
        let input = body["input"].as_array().unwrap();
        assert_eq!(input.len(), 2);
        assert_eq!(input[0]["role"], "system");
        assert_eq!(input[0]["content"][0]["text"], "be terse");
        assert_eq!(input[1]["content"][0]["text"], "hello");
    }
    #[test]
    fn stream_events_emit_delta_and_done() {
        let mut state = StreamState::default();
        let s = stream_events(
            &json!({ "type": "response.output_text.delta", "delta": "Hi" }),
            "m",
            &mut state,
        );
        assert!(s.contains("\"content\":\"Hi\""));
        assert!(!state.done);
        let s2 = stream_events(&json!({ "type": "response.completed" }), "m", &mut state);
        assert!(s2.contains("\"finish_reason\":\"stop\""));
        assert!(s2.contains("data: [DONE]"));
        assert!(state.done);
    }
    #[test]
    fn responses_body_converts_tool_declarations_and_history() {
        let req: ChatCompletionRequest = serde_json::from_value(json!({
            "model": "gpt-5.6-sol",
            "messages": [{
                "role": "assistant",
                "content": "",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "get", "arguments": "{\"a\":1}" }
                }]
            }],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "get",
                    "description": "Get a thing",
                    "parameters": { "type": "object", "properties": { "a": { "type": "integer" } } }
                }
            }],
            "tool_choice": { "type": "function", "function": { "name": "get" } }
        }))
        .unwrap();
        let body = responses_body(&req);
        assert_eq!(body["tools"][0]["name"], "get");
        assert!(body["tools"][0].get("function").is_none());
        assert_eq!(
            body["tools"][0]["parameters"]["properties"]["a"]["type"],
            "integer"
        );
        assert_eq!(body["tool_choice"]["name"], "get");
        let input = body["input"].as_array().unwrap();
        assert_eq!(input[0]["type"], "function_call");
        assert_eq!(input[0]["call_id"], "call_1");
        assert_eq!(input[0]["arguments"], "{\"a\":1}");
    }
    #[test]
    fn non_stream_response_surfaces_function_calls() {
        let calls = response_tool_calls(&json!({
            "output": [{
                "type": "function_call",
                "call_id": "c1",
                "name": "get",
                "arguments": "{\"a\":1}"
            }]
        }));
        assert_eq!(calls[0]["id"], "c1");
        assert_eq!(calls[0]["function"]["name"], "get");
        assert_eq!(calls[0]["function"]["arguments"], "{\"a\":1}");
        assert_eq!(
            finish_label(&json!({ "response": { "status": "completed" } }), true),
            "tool_calls"
        );
    }
    #[test]
    fn stream_events_emit_tool_call_deltas() {
        let mut state = StreamState::default();
        let start = stream_events(
            &json!({
                "type": "response.output_item.added",
                "output_index": 0,
                "item": {
                    "id": "fc1",
                    "type": "function_call",
                    "call_id": "c1",
                    "name": "get",
                    "arguments": ""
                }
            }),
            "m",
            &mut state,
        );
        assert!(start.contains("\"tool_calls\""), "{start}");
        assert!(start.contains("\"name\":\"get\""), "{start}");
        let args = stream_events(
            &json!({
                "type": "response.function_call_arguments.delta",
                "item_id": "fc1",
                "delta": "{\"a\":1}"
            }),
            "m",
            &mut state,
        );
        assert!(args.contains("\"arguments\":\"{\\\"a\\\":1}\""), "{args}");
        let done = stream_events(
            &json!({ "type": "response.completed", "response": { "status": "completed" } }),
            "m",
            &mut state,
        );
        assert!(done.contains("\"finish_reason\":\"tool_calls\""), "{done}");
    }
    #[test]
    fn failed_event_ends_stream_with_error_and_no_done() {
        let mut state = StreamState::default();
        let created = stream_events(&json!({ "type": "response.created" }), "m", &mut state);
        assert!(created.is_empty(), "{created}");
        let delta = stream_events(
            &json!({ "type": "response.output_text.delta", "delta": "Hi" }),
            "m",
            &mut state,
        );
        assert!(delta.contains("\"content\":\"Hi\""), "{delta}");
        let failed = stream_events(
            &json!({
                "type": "response.failed",
                "response": {
                    "status": "failed",
                    "error": { "code": "server_error", "message": "upstream blew up" }
                }
            }),
            "m",
            &mut state,
        );
        assert!(failed.is_empty(), "{failed}");
        assert!(!failed.contains("[DONE]"), "{failed}");
        let err = state
            .error
            .take()
            .expect("response.failed must set a stream error");
        let text = err.to_string();
        assert!(text.contains("server_error"), "{text}");
        assert!(text.contains("upstream blew up"), "{text}");
        // A later successful event must not resurrect the stream.
        let after = stream_events(&json!({ "type": "response.completed" }), "m", &mut state);
        assert!(after.is_empty(), "{after}");
    }
    #[test]
    fn top_level_error_event_truncates_detail() {
        let long = "x".repeat(400);
        let mut state = StreamState::default();
        let out = stream_events(
            &json!({ "type": "error", "error": { "message": long } }),
            "m",
            &mut state,
        );
        assert!(out.is_empty(), "{out}");
        let err = state
            .error
            .take()
            .expect("error event must set a stream error");
        let text = err.to_string();
        assert!(text.starts_with("codex upstream error: "), "{text}");
        assert!(text.len() <= 340, "{} bytes", text.len());
    }
    #[test]
    fn completed_event_usage_is_nested_under_response() {
        let usage = usage_of(&json!({
            "type": "response.completed",
            "response": {
                "status": "completed",
                "usage": {
                    "input_tokens": 10,
                    "output_tokens": 4,
                    "input_tokens_details": { "cached_tokens": 2 },
                    "output_tokens_details": { "reasoning_tokens": 3 }
                }
            }
        }));
        assert_eq!(usage.prompt_tokens, 10);
        assert_eq!(usage.completion_tokens, 4);
        assert_eq!(usage.cached_tokens, 2);
        assert_eq!(usage.reasoning_tokens(), 3);
        assert_eq!(
            finish_of(&json!({ "response": { "status": "completed" } })),
            "stop"
        );
    }
}
