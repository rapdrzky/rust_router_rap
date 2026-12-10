use anyhow::Result;
use engine::domain::types::{
    ChatCompletionRequest, ChatCompletionResponse, Choice, Message, Usage,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
pub const DEFAULT_BASE_URL: &str = "https://daily-cloudcode-pa.googleapis.com";
pub const REQUEST_TIMEOUT_SECS: u64 = 300;
pub const STREAM_READ_TIMEOUT_SECS: u64 = 180;
const USER_AGENT: &str = "antigravity/1.15.8 windows/amd64";
const GOOG_API_CLIENT: &str = "google-cloud-sdk vscode_cloudshelleditor/0.1";
const DEFAULT_PROJECT: &str = "aicode-consumers";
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
fn base(base_url: Option<&str>) -> String {
    engine::upstream::trim_base(base_url, DEFAULT_BASE_URL)
}
fn openai_tools_to_gemini(tools: &Value) -> Option<Value> {
    let array = tools.as_array()?;
    let declarations: Vec<Value> = array
        .iter()
        .filter_map(|tool| {
            let function = tool.get("function").unwrap_or(tool);
            let name = function.get("name")?;
            let mut declaration = json!({ "name": name });
            if let Some(description) = function.get("description").filter(|v| !v.is_null()) {
                declaration["description"] = description.clone();
            }
            if let Some(parameters) = function
                .get("parameters")
                .or_else(|| function.get("input_schema"))
            {
                declaration["parameters"] = parameters.clone();
            }
            Some(declaration)
        })
        .collect();
    (!declarations.is_empty()).then(|| json!([{ "functionDeclarations": declarations }]))
}

fn gemini_tool_config(choice: &Value) -> Option<Value> {
    let (mode, allowed) = match choice {
        Value::String(mode) => match mode.as_str() {
            "auto" => ("AUTO", None),
            "none" => ("NONE", None),
            "required" | "any" => ("ANY", None),
            _ => return None,
        },
        Value::Object(_) if choice.get("type").and_then(Value::as_str) == Some("function") => {
            let name = choice.get("function")?.get("name")?.clone();
            ("ANY", Some(json!([name])))
        }
        _ => return None,
    };
    let mut config = json!({ "mode": mode });
    if let Some(allowed) = allowed {
        config["allowedFunctionNames"] = allowed;
    }
    Some(json!({ "functionCallingConfig": config }))
}

fn tool_name_index(messages: &[Message]) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for message in messages {
        if let Some(Value::Array(calls)) = &message.tool_calls {
            for call in calls {
                let (Some(id), Some(name)) =
                    (call["id"].as_str(), call["function"]["name"].as_str())
                else {
                    continue;
                };
                names.insert(id.to_string(), name.to_string());
            }
        }
    }
    names
}

fn to_antigravity_request(req: &ChatCompletionRequest) -> (Option<Value>, Vec<Value>) {
    let mut system: Option<Value> = None;
    let mut contents: Vec<Value> = Vec::new();
    let tool_names = tool_name_index(&req.messages);
    for m in &req.messages {
        if m.role == "tool" || m.role == "function" {
            let call_id = m
                .tool_call_id
                .as_ref()
                .and_then(Value::as_str)
                .unwrap_or("");
            let name = tool_names
                .get(call_id)
                .cloned()
                .unwrap_or_else(|| "tool".to_string());
            let text = match &m.content {
                Value::String(s) => s.clone(),
                Value::Array(parts) => parts
                    .iter()
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            contents.push(json!({
                "role": "user",
                "parts": [{
                    "functionResponse": {
                        "name": name,
                        "response": { "result": text }
                    }
                }]
            }));
            continue;
        }
        let mut parts = match &m.content {
            Value::String(s) if s.is_empty() => Vec::new(),
            Value::String(s) => vec![json!({ "text": s })],
            Value::Array(parts) => {
                let parts = to_gemini_parts(parts);
                if parts.is_empty() { Vec::new() } else { parts }
            }
            other => vec![json!({ "text": other.as_str().unwrap_or("") })],
        };
        if m.role == "system" {
            let text = parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("");
            system = Some(json!({ "parts": [ { "text": text } ] }));
            continue;
        }
        if m.role == "assistant"
            && let Some(Value::Array(calls)) = &m.tool_calls
        {
            for call in calls {
                let args = call["function"]["arguments"]
                    .as_str()
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .unwrap_or_else(|| json!({}));
                parts.push(json!({
                    "functionCall": {
                        "name": call["function"]["name"],
                        "args": args
                    }
                }));
            }
        }
        let role = if m.role == "assistant" {
            "model"
        } else {
            "user"
        };
        contents.push(json!({ "role": role, "parts": parts }));
    }
    (system, contents)
}
fn to_gemini_parts(parts: &[Value]) -> Vec<Value> {
    parts
        .iter()
        .filter_map(|p| match p["text"].as_str() {
            Some(text) => Some(json!({ "text": text })),
            None => to_gemini_image_part(p),
        })
        .collect()
}
fn to_gemini_image_part(part: &Value) -> Option<Value> {
    match part["type"].as_str() {
        Some("image_url") | None => {}
        Some(_) => return None,
    }
    let url = part["image_url"]["url"]
        .as_str()
        .or_else(|| part["image_url"].as_str())?;
    if let Some(rest) = url.strip_prefix("data:") {
        let (meta, payload) = rest.split_once(',')?;
        if !meta.split(';').any(|token| token == "base64") {
            return None;
        }
        let mime = meta.split(';').next().unwrap_or("");
        let mime = if mime.is_empty() {
            "application/octet-stream"
        } else {
            mime
        };
        return Some(json!({
            "inlineData": { "mimeType": mime, "data": payload }
        }));
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        let mime = part["mime_type"]
            .as_str()
            .or_else(|| part["mimeType"].as_str())
            .unwrap_or("application/octet-stream");
        return Some(json!({
            "fileData": { "mimeType": mime, "fileUri": url }
        }));
    }
    None
}
fn envelope(req: &ChatCompletionRequest) -> Value {
    let (system, contents) = to_antigravity_request(req);
    let mut generation_config = json!({ "maxOutputTokens": req.max_tokens.unwrap_or(4096) });
    if let Some(t) = req.temperature {
        generation_config["temperature"] = json!(t);
    }
    let mut inner = json!({ "contents": contents, "generationConfig": generation_config });
    if let Some(s) = system {
        inner["systemInstruction"] = s;
    }
    if let Some(tools) = req.tools.as_ref().and_then(openai_tools_to_gemini) {
        inner["tools"] = tools;
    }
    if let Some(config) = req.tool_choice.as_ref().and_then(gemini_tool_config) {
        inner["toolConfig"] = config;
    }
    json!({
        "project": DEFAULT_PROJECT,
        "model": req.model,
        "request": inner,
        "userAgent": "antigravity",
        "requestId": format!("raprouter-{}", uuid::Uuid::new_v4()),
    })
}
fn candidate_text(candidate: &Value) -> String {
    candidate["content"]["parts"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}
fn inline_image_data(part: &Value) -> Option<(&str, &str)> {
    let data = part.get("inlineData").or_else(|| part.get("inline_data"))?;
    let mime = data["mimeType"]
        .as_str()
        .or_else(|| data["mime_type"].as_str())
        .unwrap_or("application/octet-stream");
    let payload = data["data"].as_str()?;
    Some((mime, payload))
}
fn inline_image_part(part: &Value) -> Option<Value> {
    let (mime, payload) = inline_image_data(part)?;
    Some(json!({
        "type": "image_url",
        "image_url": { "url": format!("data:{};base64,{}", mime, payload) }
    }))
}
fn candidate_images(candidate: &Value) -> Vec<Value> {
    candidate["content"]["parts"]
        .as_array()
        .map(|parts| parts.iter().filter_map(inline_image_part).collect())
        .unwrap_or_default()
}
fn candidate_tool_calls(candidate: &Value) -> Vec<Value> {
    candidate["content"]["parts"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| {
                    let call = part.get("functionCall")?;
                    let name = call["name"].as_str()?;
                    let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
                    Some(json!({
                        "id": format!("call_{}", uuid::Uuid::new_v4().simple()),
                        "type": "function",
                        "function": {
                            "name": name,
                            "arguments": serde_json::to_string(&args)
                                .unwrap_or_else(|_| "{}".to_string()),
                        }
                    }))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn candidate_content(candidate: &Value) -> Value {
    let Some(parts) = candidate["content"]["parts"].as_array() else {
        return Value::String(String::new());
    };
    let has_media = parts.iter().any(|p| inline_image_data(p).is_some());
    if !has_media {
        return Value::String(candidate_text(candidate));
    }
    let mut content = Vec::new();
    for p in parts {
        if let Some(text) = p["text"].as_str()
            && !text.is_empty()
        {
            content.push(json!({ "type": "text", "text": text }));
        }
        if let Some(image) = inline_image_part(p) {
            content.push(image);
        }
    }
    Value::Array(content)
}
fn usage_of(resp: &Value) -> Usage {
    let u = &resp["response"]["usageMetadata"];
    let pt = u["promptTokenCount"].as_u64().unwrap_or(0) as u32;
    let ct = u["candidatesTokenCount"].as_u64().unwrap_or(0) as u32;
    let mut extra = serde_json::Map::new();
    if let Some(thoughts) = u["thoughtsTokenCount"].as_u64() {
        // Gemini reports thinking tokens separately; express them in the
        // OpenAI detail shape so `Usage::reasoning_tokens` can find them.
        extra.insert(
            "completion_tokens_details".to_string(),
            json!({ "reasoning_tokens": thoughts }),
        );
    }
    Usage {
        prompt_tokens: pt,
        completion_tokens: ct,
        total_tokens: pt + ct,
        cached_tokens: u["cachedContentTokenCount"].as_u64().unwrap_or(0) as u32,
        extra,
    }
}
fn finish_of(resp: &Value) -> String {
    match resp["response"]["candidates"]
        .as_array()
        .and_then(|c| c.first())
        .and_then(|c| c["finishReason"].as_str())
    {
        Some("STOP") | None => "stop".to_string(),
        Some("MAX_TOKENS") => "length".to_string(),
        Some(other) => other.to_lowercase(),
    }
}
pub async fn chat_completion(
    req: &ChatCompletionRequest,
    api_key: &str,
    base_url: Option<&str>,
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<ChatCompletionResponse> {
    let endpoint = format!("{}/v1internal:generateContent", base(base_url));
    let body = envelope(req);
    let resp = crate::providers::send_with_retry(
        &build_client(proxy)?,
        reqwest::Method::POST,
        &endpoint,
        &[
            ("authorization", format!("Bearer {}", api_key)),
            ("content-type", "application/json".to_string()),
            ("user-agent", USER_AGENT.to_string()),
            ("x-goog-api-client", GOOG_API_CLIENT.to_string()),
        ],
        &body,
        proxy,
        ctx,
    )
    .await?;
    let json_resp: Value = serde_json::from_str(&crate::providers::read_limited_body(resp).await?)?;
    let candidate = json_resp["response"]["candidates"]
        .as_array()
        .and_then(|c| c.first());
    let content = candidate
        .map(candidate_content)
        .unwrap_or_else(|| Value::String(String::new()));
    let tool_calls = candidate.map(candidate_tool_calls).unwrap_or_default();
    let finish_reason = if tool_calls.is_empty() {
        finish_of(&json_resp)
    } else {
        "tool_calls".to_string()
    };
    Ok(ChatCompletionResponse {
        id: json_resp["response"]["responseId"]
            .as_str()
            .unwrap_or("antigravity")
            .to_string(),
        object: "chat.completion".to_string(),
        created: chrono::Utc::now().timestamp() as u64,
        model: json_resp["response"]["modelVersion"]
            .as_str()
            .unwrap_or(&req.model)
            .to_string(),
        choices: vec![Choice {
            index: 0,
            message: Message {
                role: "assistant".to_string(),
                content,
                tool_calls: (!tool_calls.is_empty()).then(|| json!(tool_calls)),
                ..Default::default()
            },
            finish_reason,
            extra: Default::default(),
        }],
        usage: usage_of(&json_resp),
        extra: Default::default(),
    })
}
fn stream_events(
    ev: &Value,
    model: &str,
    sent_images: &mut HashSet<String>,
    sent_calls: &mut HashSet<String>,
    done_sent: &mut bool,
) -> String {
    let candidate = ev["response"]["candidates"]
        .as_array()
        .and_then(|c| c.first());
    let delta = candidate.map(candidate_text).unwrap_or_default();
    let finish_reason = candidate
        .and_then(|c| c["finishReason"].as_str())
        .filter(|r| !r.is_empty() && *r != "FINISH_REASON_UNSPECIFIED")
        .map(|r| match r {
            "MAX_TOKENS" => "length",
            _ => "stop",
        });
    let mut output = String::new();
    if !delta.is_empty() {
        output.push_str(&format!(
            "data: {}\n\n",
            json!({
                "id": "chatcmpl-antigravity",
                "object": "chat.completion.chunk",
                "created": chrono::Utc::now().timestamp() as u64,
                "model": model,
                "choices": [{ "index": 0, "delta": { "role": "assistant", "content": delta }, "finish_reason": null }]
            })
        ));
    }
    for image in candidate.map(candidate_images).unwrap_or_default() {
        let url = image["image_url"]["url"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if !sent_images.insert(url) {
            continue;
        }
        output.push_str(&format!(
            "data: {}\n\n",
            json!({
                "id": "chatcmpl-antigravity",
                "object": "chat.completion.chunk",
                "created": chrono::Utc::now().timestamp() as u64,
                "model": model,
                "choices": [{ "index": 0, "delta": { "role": "assistant", "content": [ image ] }, "finish_reason": null }]
            })
        ));
    }
    for call in candidate.map(candidate_tool_calls).unwrap_or_default() {
        let key = format!(
            "{}|{}",
            call["function"]["name"].as_str().unwrap_or(""),
            call["function"]["arguments"].as_str().unwrap_or("")
        );
        if !sent_calls.insert(key) {
            continue;
        }
        let index = sent_calls.len() as u64 - 1;
        output.push_str(&format!(
            "data: {}\n\n",
            json!({
                "id": "chatcmpl-antigravity",
                "object": "chat.completion.chunk",
                "created": chrono::Utc::now().timestamp() as u64,
                "model": model,
                "choices": [{ "index": 0, "delta": { "tool_calls": [{
                    "index": index,
                    "id": call["id"],
                    "type": "function",
                    "function": call["function"]
                }] }, "finish_reason": null }]
            })
        ));
    }
    if let Some(reason) = finish_reason
        && !*done_sent
    {
        *done_sent = true;
        output.push_str(&format!(
            "data: {}\n\n",
            json!({
                "id": "chatcmpl-antigravity",
                "object": "chat.completion.chunk",
                "created": chrono::Utc::now().timestamp() as u64,
                "model": model,
                "choices": [{ "index": 0, "delta": {}, "finish_reason": if sent_calls.is_empty() { reason } else { "tool_calls" } }]
            })
        ));
        output.push_str("data: [DONE]\n\n");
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
    let endpoint = format!(
        "{}/v1internal:streamGenerateContent?alt=sse",
        base(base_url)
    );
    let body = envelope(req);
    let model = req.model.clone();
    let resp = crate::providers::send_with_retry(
        &build_stream_client(proxy)?,
        reqwest::Method::POST,
        &endpoint,
        &[
            ("authorization", format!("Bearer {}", api_key)),
            ("content-type", "application/json".to_string()),
            ("user-agent", USER_AGENT.to_string()),
            ("x-goog-api-client", GOOG_API_CLIENT.to_string()),
            ("accept", "text/event-stream".to_string()),
        ],
        &body,
        proxy,
        ctx,
    )
    .await?;
    let mut carry = String::new();
    let mut byte_carry = Vec::new();
    let mut done_sent = false;
    let mut sent_images: HashSet<String> = HashSet::new();
    let mut sent_calls: HashSet<String> = HashSet::new();
    let started = std::time::Instant::now();
    let probe = ctx.ttft.clone();
    let usage_probe = ctx.usage.clone();
    Ok(resp
        .bytes_stream()
        .map(move |chunk| -> Result<String, anyhow::Error> {
            let bytes = chunk?;
            crate::providers::stamp_ttft(&probe, started);
            let text = crate::providers::decode_utf8_chunk(&mut byte_carry, &bytes);
            let mut output = String::new();
            for data in crate::providers::drain_sse_data(&text, &mut carry) {
                if data == "[DONE]" {
                    if !done_sent {
                        done_sent = true;
                        output.push_str("data: [DONE]\n\n");
                    }
                    continue;
                }
                let Ok(ev) = serde_json::from_str::<Value>(&data) else {
                    continue;
                };
                let usage = usage_of(&ev);
                if usage.prompt_tokens > 0 || usage.completion_tokens > 0 {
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
                output.push_str(&stream_events(
                    &ev,
                    &model,
                    &mut sent_images,
                    &mut sent_calls,
                    &mut done_sent,
                ));
            }
            Ok(output)
        })
        .boxed())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn user(content: Value) -> Message {
        Message {
            role: "user".to_string(),
            content,
            ..Default::default()
        }
    }
    fn request(messages: Vec<Message>) -> ChatCompletionRequest {
        ChatCompletionRequest {
            model: "gemini-3.1-flash-image".to_string(),
            messages,
            ..Default::default()
        }
    }
    fn gemini_parts(messages: Vec<Message>) -> Value {
        to_antigravity_request(&request(messages)).1[0]["parts"].clone()
    }
    fn candidate(parts: Value) -> Value {
        json!({ "content": { "parts": parts } })
    }
    fn frame(parts: Value, finish_reason: Option<&str>) -> Value {
        let mut candidate = candidate(parts);
        if let Some(reason) = finish_reason {
            candidate["finishReason"] = json!(reason);
        }
        json!({ "response": { "candidates": [candidate] } })
    }
    #[test]
    fn data_url_image_becomes_inline_data() {
        let out = gemini_parts(vec![user(json!([
            { "type": "text", "text": "look at this" },
            { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAA" } },
        ]))]);
        assert_eq!(
            out,
            json!([
                { "text": "look at this" },
                { "inlineData": { "mimeType": "image/png", "data": "AAA" } },
            ])
        );
    }
    #[test]
    fn data_url_image_keeps_the_declared_mime() {
        let out = gemini_parts(vec![user(json!([
            { "type": "image_url", "image_url": { "url": "data:image/jpeg;base64,BBB" } },
        ]))]);
        assert_eq!(
            out,
            json!([{ "inlineData": { "mimeType": "image/jpeg", "data": "BBB" } }])
        );
    }
    #[test]
    fn remote_image_becomes_file_data() {
        let out = gemini_parts(vec![user(json!([
            { "type": "text", "text": "describe this" },
            {
                "type": "image_url",
                "image_url": { "url": "https://example.com/cat.png" }
            },
        ]))]);
        assert_eq!(
            out,
            json!([
                { "text": "describe this" },
                {
                    "fileData": {
                        "mimeType": "application/octet-stream",
                        "fileUri": "https://example.com/cat.png"
                    }
                },
            ])
        );
    }
    #[test]
    fn text_only_message_stays_a_single_text_part() {
        assert_eq!(
            gemini_parts(vec![user(json!("hello"))]),
            json!([{ "text": "hello" }])
        );
        assert_eq!(
            gemini_parts(vec![user(json!([{ "type": "text", "text": "hello" }]))]),
            json!([{ "text": "hello" }])
        );
    }
    #[test]
    fn unknown_parts_are_dropped_without_losing_the_rest() {
        let out = gemini_parts(vec![
            user(json!([
                { "type": "text", "text": "hi" },
                { "type": "input_audio", "input_audio": { "data": "x" } },
            ])),
            user(json!([
                { "type": "image_url", "image_url": { "url": "file:///tmp/x.png" } },
            ])),
        ]);
        assert_eq!(out, json!([{ "text": "hi" }]));
    }
    #[test]
    fn roles_and_system_instruction_are_unchanged() {
        let req = request(vec![
            Message {
                role: "system".to_string(),
                content: json!("be terse"),
                ..Default::default()
            },
            user(json!("hello")),
            Message {
                role: "assistant".to_string(),
                content: json!("hi"),
                ..Default::default()
            },
        ]);
        let (system, contents) = to_antigravity_request(&req);
        assert_eq!(system, Some(json!({ "parts": [{ "text": "be terse" }] })));
        assert_eq!(
            Value::Array(contents),
            json!([
                { "role": "user", "parts": [{ "text": "hello" }] },
                { "role": "model", "parts": [{ "text": "hi" }] },
            ])
        );
    }
    #[test]
    fn text_and_image_answer_maps_to_openai_parts() {
        let content = candidate_content(&candidate(json!([
            { "text": "here" },
            { "inlineData": { "mimeType": "image/png", "data": "AAA" } },
        ])));
        assert_eq!(
            content,
            json!([
                { "type": "text", "text": "here" },
                {
                    "type": "image_url",
                    "image_url": { "url": "data:image/png;base64,AAA" }
                },
            ])
        );
    }
    #[test]
    fn snake_case_spellings_work_too() {
        let candidate = candidate(json!([
            { "text": "here" },
            { "inline_data": { "mime_type": "image/webp", "data": "CCC" } },
        ]));
        assert_eq!(
            candidate_content(&candidate),
            json!([
                { "type": "text", "text": "here" },
                {
                    "type": "image_url",
                    "image_url": { "url": "data:image/webp;base64,CCC" }
                },
            ])
        );
        assert_eq!(
            candidate_images(&candidate),
            vec![json!({
                "type": "image_url",
                "image_url": { "url": "data:image/webp;base64,CCC" }
            })]
        );
    }
    #[test]
    fn text_only_answer_stays_a_plain_string() {
        let content = candidate_content(&candidate(json!([
            { "text": "just " },
            { "text": "text" },
        ])));
        assert_eq!(content, Value::String("just text".to_string()));
        assert!(candidate_images(&candidate(json!([{ "text": "text" }]))).is_empty());
    }
    #[test]
    fn image_only_answer_still_surfaces_the_media() {
        let content = candidate_content(&candidate(json!([
            { "inlineData": { "mimeType": "image/png", "data": "AAA" } },
        ])));
        assert_eq!(
            content,
            json!([{
                "type": "image_url",
                "image_url": { "url": "data:image/png;base64,AAA" }
            }])
        );
    }
    #[test]
    fn tools_history_and_choice_map_to_gemini() {
        let req: ChatCompletionRequest = serde_json::from_value(json!({
            "model": "gemini-3.1",
            "messages": [
                {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "get", "arguments": "{\"a\":1}" }
                    }]
                },
                {
                    "role": "tool",
                    "tool_call_id": "call_1",
                    "content": "42"
                }
            ],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "get",
                    "description": "Get",
                    "parameters": { "type": "object", "properties": { "a": { "type": "integer" } } }
                }
            }],
            "tool_choice": { "type": "function", "function": { "name": "get" } }
        }))
        .unwrap();
        let (_, contents) = to_antigravity_request(&req);
        assert_eq!(contents[0]["parts"][0]["functionCall"]["name"], "get");
        assert_eq!(contents[0]["parts"][0]["functionCall"]["args"]["a"], 1);
        assert_eq!(contents[1]["parts"][0]["functionResponse"]["name"], "get");
        assert_eq!(
            contents[1]["parts"][0]["functionResponse"]["response"]["result"],
            "42"
        );
        let body = envelope(&req);
        assert_eq!(
            body["request"]["tools"][0]["functionDeclarations"][0]["name"],
            "get"
        );
        assert_eq!(
            body["request"]["toolConfig"]["functionCallingConfig"]["mode"],
            "ANY"
        );
        let calls = candidate_tool_calls(&candidate(json!([
            { "functionCall": { "name": "get", "args": { "a": 1 } } }
        ])));
        assert_eq!(calls[0]["function"]["name"], "get");
        assert_eq!(calls[0]["function"]["arguments"], "{\"a\":1}");
    }
    #[test]
    fn streaming_emits_text_then_image_once_then_the_terminator() {
        let mut sent = HashSet::new();
        let mut sent_calls = HashSet::new();
        let mut done = false;
        let media = json!([
            { "text": "drawing" },
            { "inlineData": { "mimeType": "image/png", "data": "AAA" } },
        ]);
        let first = stream_events(
            &frame(media.clone(), None),
            "gemini-3.1-flash-image",
            &mut sent,
            &mut sent_calls,
            &mut done,
        );
        assert!(first.contains(r#""content":"drawing""#), "{first}");
        assert!(first.contains(r#""type":"image_url""#), "{first}");
        assert!(
            first.contains(r#""url":"data:image/png;base64,AAA""#),
            "{first}"
        );
        assert!(!first.contains("[DONE]"));
        let last = stream_events(
            &frame(media, Some("STOP")),
            "gemini-3.1-flash-image",
            &mut sent,
            &mut sent_calls,
            &mut done,
        );
        assert_eq!(last.matches("data:").count(), 3, "{last}");
        assert!(last.contains(r#""finish_reason":"stop""#), "{last}");
        assert!(last.trim_end().ends_with("data: [DONE]"));
        assert!(!last.contains("base64,AAA"), "{last}");
    }
    #[test]
    fn usage_keeps_gemini_thinking_tokens() {
        let usage = usage_of(&json!({
            "response": {
                "usageMetadata": {
                    "promptTokenCount": 12,
                    "candidatesTokenCount": 5,
                    "cachedContentTokenCount": 4,
                    "thoughtsTokenCount": 9
                }
            }
        }));
        assert_eq!(usage.prompt_tokens, 12);
        assert_eq!(usage.completion_tokens, 5);
        assert_eq!(usage.cached_tokens, 4);
        assert_eq!(usage.reasoning_tokens(), 9);
    }
    #[test]
    fn streaming_keeps_plain_text_frames_text() {
        let mut sent = HashSet::new();
        let mut sent_calls = HashSet::new();
        let mut done = false;
        let out = stream_events(
            &frame(json!([{ "text": "hi" }]), None),
            "m",
            &mut sent,
            &mut sent_calls,
            &mut done,
        );
        assert!(out.contains(r#""content":"hi""#), "{out}");
        assert!(!out.contains("image_url"), "{out}");
    }
}
