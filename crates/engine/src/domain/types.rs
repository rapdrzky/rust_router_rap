use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OutputTokenField {
    #[default]
    MaxTokens,
    MaxCompletionTokens,
}
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct ChatCompletionRequest {
    pub model: String,
    pub messages: Vec<Message>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// The spelling the client used for the output-token cap. Adapters that
    /// speak a different field name translate it; OpenAI-compatible adapters
    /// preserve `max_completion_tokens` when that is what the client sent.
    #[serde(skip)]
    pub output_token_field: OutputTokenField,
    #[serde(default)]
    pub stream: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_tool_calls: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_format: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_penalty: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_options: Option<Value>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct Message {
    pub role: String,
    #[serde(default, deserialize_with = "deserialize_content")]
    pub content: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<Value>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}
fn deserialize_content<'de, D>(deserializer: D) -> Result<Value, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Value::deserialize(deserializer).unwrap_or(Value::Null))
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ChatCompletionResponse {
    pub id: String,
    pub object: String,
    pub created: u64,
    pub model: String,
    pub choices: Vec<Choice>,
    pub usage: Usage,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Choice {
    pub index: usize,
    pub message: Message,
    pub finish_reason: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
    #[serde(default)]
    pub cached_tokens: u32,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}
impl Usage {
    /// Thinking tokens, when the provider reports them separately. They are a
    /// slice of `completion_tokens`, not an addition to it.
    pub fn reasoning_tokens(&self) -> i64 {
        let detail = self
            .extra
            .get("completion_tokens_details")
            .or_else(|| self.extra.get("output_tokens_details"));
        detail
            .and_then(|d| d.get("reasoning_tokens"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    }
}
#[derive(Debug, Deserialize, Clone)]
pub struct AnthropicMessagesRequest {
    pub model: String,
    pub messages: Vec<AnthropicMessage>,
    #[serde(default)]
    pub system: Option<Value>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub top_p: Option<f32>,
    #[serde(default)]
    pub stream: bool,
    #[serde(default)]
    pub tools: Option<Value>,
    #[serde(default)]
    pub tool_choice: Option<Value>,
    #[serde(default)]
    pub stop_sequences: Option<Vec<String>>,
    #[serde(default)]
    pub top_k: Option<i64>,
    #[serde(default)]
    pub metadata: Option<Value>,
    #[serde(default)]
    pub thinking: Option<Value>,
}
#[derive(Debug, Deserialize, Clone)]
pub struct AnthropicMessage {
    pub role: String,
    pub content: Value,
}
fn anthropic_tools_to_openai(tools: &Value) -> Option<Value> {
    let array = tools.as_array()?;
    let converted: Vec<Value> = array
        .iter()
        .map(|tool| {
            if tool.get("function").is_some() {
                return tool.clone();
            }
            let name = tool.get("name").cloned().unwrap_or(Value::Null);
            let description = tool.get("description").cloned().unwrap_or(Value::Null);
            let parameters = tool
                .get("input_schema")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            json!({
                "type": "function",
                "function": {
                    "name": name,
                    "description": description,
                    "parameters": parameters,
                }
            })
        })
        .collect();
    Some(Value::Array(converted))
}
fn anthropic_tool_choice_to_openai(choice: &Value) -> Option<Value> {
    match choice.get("type").and_then(Value::as_str) {
        Some("auto") => Some(json!("auto")),
        Some("any") => Some(json!("required")),
        Some("tool") => choice
            .get("name")
            .map(|name| json!({ "type": "function", "function": { "name": name } })),
        Some("none") => Some(json!("none")),
        _ => Some(choice.clone()),
    }
}
fn anthropic_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| match block["type"].as_str() {
                Some("text") => block["text"].as_str(),
                Some("thinking") => block["thinking"].as_str(),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}
fn anthropic_block_part(block: &Value) -> Option<Value> {
    match block["type"].as_str() {
        Some("text") => Some(json!({ "type": "text", "text": block["text"] })),
        Some("image") => {
            let source = &block["source"];
            let url = match source["type"].as_str() {
                Some("base64") => format!(
                    "data:{};base64,{}",
                    source["media_type"]
                        .as_str()
                        .unwrap_or("application/octet-stream"),
                    source["data"].as_str().unwrap_or("")
                ),
                Some("url") => source["url"].as_str().unwrap_or("").to_string(),
                _ => return None,
            };
            Some(json!({ "type": "image_url", "image_url": { "url": url } }))
        }
        _ => None,
    }
}
fn anthropic_content_value(parts: Vec<Value>) -> Value {
    if parts.is_empty() {
        Value::Null
    } else if parts.len() == 1 && parts[0]["type"] == "text" {
        parts[0]["text"].clone()
    } else {
        Value::Array(parts)
    }
}
pub fn anthropic_to_openai_request(req: &AnthropicMessagesRequest) -> ChatCompletionRequest {
    let mut messages: Vec<Message> = Vec::new();
    if let Some(system) = &req.system {
        let text = anthropic_text(system);
        if !text.trim().is_empty() {
            messages.push(Message {
                role: "system".to_string(),
                content: Value::String(text),
                ..Default::default()
            });
        }
    }
    for message in &req.messages {
        match (&message.content, message.role.as_str()) {
            (Value::String(text), _) => messages.push(Message {
                role: message.role.clone(),
                content: Value::String(text.clone()),
                ..Default::default()
            }),
            (Value::Array(blocks), "assistant") => {
                let mut parts = Vec::new();
                let mut tool_calls = Vec::new();
                let mut reasoning = Vec::new();
                for block in blocks {
                    match block["type"].as_str() {
                        Some("tool_use") => {
                            let arguments = match &block["input"] {
                                Value::Null => json!({}),
                                input => input.clone(),
                            };
                            tool_calls.push(json!({
                                "id": block["id"],
                                "type": "function",
                                "function": {
                                    "name": block["name"],
                                    "arguments": serde_json::to_string(&arguments)
                                        .unwrap_or_else(|_| "{}".to_string()),
                                }
                            }));
                        }
                        Some("thinking") => {
                            if let Some(text) = block["thinking"].as_str() {
                                reasoning.push(text.to_string());
                            }
                        }
                        _ => {
                            if let Some(part) = anthropic_block_part(block) {
                                parts.push(part);
                            }
                        }
                    }
                }
                messages.push(Message {
                    role: "assistant".to_string(),
                    content: anthropic_content_value(parts),
                    tool_calls: (!tool_calls.is_empty()).then(|| json!(tool_calls)),
                    reasoning_content: (!reasoning.is_empty())
                        .then(|| Value::String(reasoning.join("\n"))),
                    ..Default::default()
                });
            }
            (Value::Array(blocks), _) => {
                let mut parts = Vec::new();
                let mut tool_messages = Vec::new();
                for block in blocks {
                    if block["type"].as_str() == Some("tool_result") {
                        if let Some(tool_use_id) = block["tool_use_id"].as_str() {
                            tool_messages.push(Message {
                                role: "tool".to_string(),
                                content: Value::String(anthropic_text(&block["content"])),
                                tool_call_id: Some(json!(tool_use_id)),
                                ..Default::default()
                            });
                        }
                    } else if let Some(part) = anthropic_block_part(block) {
                        parts.push(part);
                    }
                }
                messages.extend(tool_messages);
                if !parts.is_empty() {
                    messages.push(Message {
                        role: message.role.clone(),
                        content: anthropic_content_value(parts),
                        ..Default::default()
                    });
                }
            }
            (_, _) => messages.push(Message {
                role: message.role.clone(),
                content: message.content.clone(),
                ..Default::default()
            }),
        }
    }
    let mut extra = serde_json::Map::new();
    if let Some(top_k) = req.top_k {
        extra.insert("top_k".to_string(), json!(top_k));
    }
    if let Some(metadata) = &req.metadata {
        extra.insert("metadata".to_string(), metadata.clone());
    }
    if let Some(thinking) = &req.thinking {
        extra.insert("thinking".to_string(), thinking.clone());
    }
    ChatCompletionRequest {
        model: req.model.clone(),
        messages,
        temperature: req.temperature,
        top_p: req.top_p,
        max_tokens: req.max_tokens,
        stream: req.stream,
        tools: req.tools.as_ref().and_then(anthropic_tools_to_openai),
        tool_choice: req
            .tool_choice
            .as_ref()
            .and_then(anthropic_tool_choice_to_openai),
        stop: req
            .stop_sequences
            .as_ref()
            .filter(|s| !s.is_empty())
            .map(|s| json!(s)),
        extra,
        ..Default::default()
    }
}
fn openai_part_to_anthropic(part: &Value) -> Option<Value> {
    match part["type"].as_str() {
        Some("text") | None => part
            .get("text")
            .map(|text| json!({ "type": "text", "text": text })),
        Some("image") => Some(part.clone()),
        Some("image_url") => {
            let url = part["image_url"]["url"]
                .as_str()
                .or_else(|| part["image_url"].as_str())?;
            if let Some(rest) = url.strip_prefix("data:") {
                let (meta, data) = rest.split_once(',')?;
                let media_type = meta.split(';').next().unwrap_or("application/octet-stream");
                return Some(json!({
                    "type": "image",
                    "source": { "type": "base64", "media_type": media_type, "data": data }
                }));
            }
            Some(json!({
                "type": "image",
                "source": { "type": "url", "url": url }
            }))
        }
        _ => None,
    }
}

pub fn openai_to_anthropic_response(resp: &ChatCompletionResponse) -> Value {
    let mut content_blocks: Vec<Value> = resp
        .choices
        .first()
        .map(|c| match &c.message.content {
            Value::String(s) if !s.is_empty() => vec![json!({ "type": "text", "text": s })],
            Value::Array(blocks) => blocks.iter().filter_map(openai_part_to_anthropic).collect(),
            _ => vec![],
        })
        .unwrap_or_default();
    let mut used_tool = false;
    if let Some(c) = resp.choices.first()
        && let Some(Value::Array(calls)) = &c.message.tool_calls
    {
        for call in calls {
            let id = call.get("id").cloned().unwrap_or(Value::Null);
            let name = call
                .pointer("/function/name")
                .cloned()
                .unwrap_or(Value::Null);
            let input = call
                .pointer("/function/arguments")
                .and_then(Value::as_str)
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .unwrap_or_else(|| json!({}));
            content_blocks.push(json!({
                "type": "tool_use",
                "id": id,
                "name": name,
                "input": input,
            }));
            used_tool = true;
        }
    }
    let finish = resp.choices.first().map(|c| c.finish_reason.as_str());
    let stop_reason = if used_tool {
        "tool_use"
    } else if finish == Some("length") {
        "max_tokens"
    } else if finish == Some("content_filter") {
        "refusal"
    } else {
        "end_turn"
    };
    json!({
        "id": resp.id,
        "type": "message",
        "role": "assistant",
        "model": resp.model,
        "content": content_blocks,
        "stop_reason": stop_reason,
        "stop_sequence": Value::Null,
        "usage": {
            // Anthropic reports cache reads separately; billing counts them
            // once, so they must not also sit inside `input_tokens`.
            "input_tokens": resp.usage.prompt_tokens.saturating_sub(resp.usage.cached_tokens),
            "output_tokens": resp.usage.completion_tokens,
            "cache_read_input_tokens": resp.usage.cached_tokens,
        }
    })
}
#[cfg(test)]
mod reasoning_tests {
    use super::*;
    #[test]
    fn reasoning_tokens_come_from_the_usage_details() {
        let usage: Usage = serde_json::from_value(serde_json::json!({
            "prompt_tokens": 10,
            "completion_tokens": 40,
            "total_tokens": 50,
            "completion_tokens_details": { "reasoning_tokens": 25 }
        }))
        .unwrap();
        assert_eq!(usage.reasoning_tokens(), 25);
    }
    #[test]
    fn missing_reasoning_details_read_as_zero() {
        let usage: Usage = serde_json::from_value(serde_json::json!({
            "prompt_tokens": 10,
            "completion_tokens": 40,
            "total_tokens": 50
        }))
        .unwrap();
        assert_eq!(usage.reasoning_tokens(), 0);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_openai_fields_survive_the_round_trip() {
        let request: ChatCompletionRequest = serde_json::from_value(json!({
            "model": "m",
            "messages": [{ "role": "user", "content": "hi", "refusal": null }],
            "max_completion_tokens": 64,
            "reasoning_effort": "high",
            "logit_bias": { "12": -5 }
        }))
        .unwrap();
        let out = serde_json::to_value(&request).unwrap();
        assert_eq!(out["max_completion_tokens"], 64);
        assert_eq!(out["reasoning_effort"], "high");
        assert_eq!(out["logit_bias"]["12"], -5);
        assert!(out["messages"][0].get("refusal").is_some());
    }
    #[test]
    fn anthropic_tools_and_choice_map_to_openai() {
        let req: AnthropicMessagesRequest = serde_json::from_value(json!({
            "model": "m",
            "max_tokens": 10,
            "messages": [{ "role": "user", "content": "hi" }],
            "stop_sequences": ["END"],
            "tools": [{
                "name": "get_weather",
                "description": "Weather",
                "input_schema": { "type": "object", "properties": { "city": { "type": "string" } } }
            }],
            "tool_choice": { "type": "tool", "name": "get_weather" }
        }))
        .unwrap();
        let payload = anthropic_to_openai_request(&req);
        let tools = payload.tools.unwrap();
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["function"]["name"], "get_weather");
        assert_eq!(
            tools[0]["function"]["parameters"]["properties"]["city"]["type"],
            "string"
        );
        assert_eq!(
            payload.tool_choice.unwrap()["function"]["name"],
            "get_weather"
        );
        assert_eq!(payload.stop.unwrap()[0], "END");
    }
    #[test]
    fn anthropic_tool_use_without_input_serializes_empty_arguments() {
        let req: AnthropicMessagesRequest = serde_json::from_value(json!({
            "model": "m",
            "max_tokens": 10,
            "messages": [
                { "role": "assistant", "content": [
                    { "type": "tool_use", "id": "tu1", "name": "lookup" }
                ]},
                { "role": "assistant", "content": [
                    { "type": "tool_use", "id": "tu2", "name": "lookup", "input": null }
                ]}
            ]
        }))
        .unwrap();
        let payload = anthropic_to_openai_request(&req);
        for (index, message) in payload.messages.iter().enumerate() {
            let arguments = message.tool_calls.as_ref().unwrap()[0]["function"]["arguments"]
                .as_str()
                .unwrap();
            assert_eq!(arguments, "{}", "message {index}");
        }
    }
    #[test]
    fn anthropic_content_blocks_convert_images_tools_and_metadata() {
        let req: AnthropicMessagesRequest = serde_json::from_value(json!({
            "model": "m",
            "max_tokens": 32,
            "top_k": 5,
            "metadata": { "user_id": "u1" },
            "thinking": { "type": "enabled", "budget_tokens": 128 },
            "messages": [
                { "role": "user", "content": [
                    { "type": "text", "text": "inspect" },
                    { "type": "image", "source": {
                        "type": "base64", "media_type": "image/png", "data": "AAAA"
                    }}
                ]},
                { "role": "assistant", "content": [
                    { "type": "thinking", "thinking": "checking" },
                    { "type": "tool_use", "id": "tu1", "name": "lookup", "input": { "q": "x" } }
                ]},
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "tu1", "content": "found" }
                ]}
            ]
        }))
        .unwrap();
        let payload = anthropic_to_openai_request(&req);
        assert_eq!(payload.messages[0].content[1]["type"], "image_url");
        assert_eq!(
            payload.messages[0].content[1]["image_url"]["url"],
            "data:image/png;base64,AAAA"
        );
        assert_eq!(
            payload.messages[1].reasoning_content.as_ref().unwrap(),
            &json!("checking")
        );
        assert_eq!(
            payload.messages[1].tool_calls.as_ref().unwrap()[0]["id"],
            "tu1"
        );
        assert_eq!(payload.messages[2].role, "tool");
        assert_eq!(
            payload.messages[2].tool_call_id.as_ref().unwrap(),
            &json!("tu1")
        );
        assert_eq!(payload.messages[2].content, "found");
        assert_eq!(payload.extra["top_k"], 5);
        assert_eq!(payload.extra["metadata"]["user_id"], "u1");
        assert_eq!(payload.extra["thinking"]["budget_tokens"], 128);
    }

    #[test]
    fn anthropic_response_converts_image_url_parts() {
        let resp = ChatCompletionResponse {
            id: "c1".into(),
            object: "chat.completion".into(),
            created: 0,
            model: "m".into(),
            choices: vec![Choice {
                index: 0,
                message: Message {
                    role: "assistant".into(),
                    content: json!([{
                        "type": "image_url",
                        "image_url": { "url": "data:image/png;base64,AAA" }
                    }]),
                    ..Default::default()
                },
                finish_reason: "stop".into(),
                extra: Default::default(),
            }],
            usage: Usage::default(),
            extra: Default::default(),
        };
        let wrapped = openai_to_anthropic_response(&resp);
        assert_eq!(wrapped["content"][0]["type"], "image");
        assert_eq!(wrapped["content"][0]["source"]["type"], "base64");
        assert_eq!(wrapped["content"][0]["source"]["media_type"], "image/png");
        assert_eq!(wrapped["content"][0]["source"]["data"], "AAA");
    }
    #[test]
    fn anthropic_response_carries_tool_use_blocks() {
        let resp = ChatCompletionResponse {
            id: "c1".into(),
            object: "chat.completion".into(),
            created: 0,
            model: "m".into(),
            choices: vec![Choice {
                index: 0,
                message: Message {
                    role: "assistant".into(),
                    content: Value::Null,
                    tool_calls: Some(json!([{
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "get", "arguments": "{\"a\":1}" }
                    }])),
                    ..Default::default()
                },
                finish_reason: "tool_calls".into(),
                extra: Default::default(),
            }],
            usage: Usage {
                prompt_tokens: 1,
                completion_tokens: 2,
                total_tokens: 3,
                cached_tokens: 0,
                extra: Default::default(),
            },
            extra: Default::default(),
        };
        let wrapped = openai_to_anthropic_response(&resp);
        assert_eq!(wrapped["stop_reason"], "tool_use");
        assert_eq!(wrapped["content"][0]["type"], "tool_use");
        assert_eq!(wrapped["content"][0]["input"]["a"], 1);
    }
    #[test]
    fn anthropic_usage_counts_cached_tokens_only_as_cache_reads() {
        let resp = ChatCompletionResponse {
            id: "c1".into(),
            object: "chat.completion".into(),
            created: 0,
            model: "m".into(),
            choices: vec![],
            usage: Usage {
                prompt_tokens: 100,
                completion_tokens: 20,
                total_tokens: 120,
                cached_tokens: 40,
                extra: Default::default(),
            },
            extra: Default::default(),
        };
        let wrapped = openai_to_anthropic_response(&resp);
        assert_eq!(wrapped["usage"]["input_tokens"], 60);
        assert_eq!(wrapped["usage"]["cache_read_input_tokens"], 40);
        assert_eq!(wrapped["usage"]["output_tokens"], 20);
    }
    #[test]
    fn anthropic_usage_saturates_when_cache_reads_exceed_the_prompt() {
        let resp = ChatCompletionResponse {
            id: "c1".into(),
            object: "chat.completion".into(),
            created: 0,
            model: "m".into(),
            choices: vec![],
            usage: Usage {
                prompt_tokens: 10,
                completion_tokens: 2,
                total_tokens: 12,
                cached_tokens: 25,
                extra: Default::default(),
            },
            extra: Default::default(),
        };
        let wrapped = openai_to_anthropic_response(&resp);
        assert_eq!(wrapped["usage"]["input_tokens"], 0);
        assert_eq!(wrapped["usage"]["cache_read_input_tokens"], 25);
    }
}
