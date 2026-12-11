use super::{normalize_base_url, send_with_retry};
use anyhow::Result;
use engine::domain::types::{
    ChatCompletionRequest, ChatCompletionResponse, Choice, Message, OutputTokenField, Usage,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com";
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
fn usage_only_chunk(data: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(data) else {
        return false;
    };
    value.get("usage").is_some()
        && value
            .get("choices")
            .and_then(Value::as_array)
            .is_some_and(|choices| choices.is_empty())
}
fn auth_headers(api_key: &str) -> Vec<(&'static str, String)> {
    vec![("authorization", format!("Bearer {}", api_key))]
}
fn request_body(req: &ChatCompletionRequest) -> Value {
    let mut body = serde_json::to_value(req).unwrap_or_else(|_| json!({}));
    if let Value::Object(map) = &mut body {
        map.remove("store");
        if let Some(max) = req.max_tokens {
            let key = match req.output_token_field {
                OutputTokenField::MaxCompletionTokens => "max_completion_tokens",
                OutputTokenField::MaxTokens => "max_tokens",
            };
            if key != "max_tokens" {
                map.remove("max_tokens");
            }
            map.insert(key.to_string(), json!(max));
        }
        // Without include_usage OpenAI-compatible streams carry no token counts,
        // which turns every streamed answer into a zero-token usage row.
        if req.stream {
            match map.get_mut("stream_options") {
                Some(Value::Object(options)) => {
                    // Force usage reporting even when the client opted out:
                    // the proxy still has to bill the request, and a client
                    // `include_usage: false` used to zero every streamed usage
                    // row.
                    options.insert("include_usage".to_string(), json!(true));
                }
                _ => {
                    map.insert(
                        "stream_options".to_string(),
                        json!({ "include_usage": true }),
                    );
                }
            }
        }
    }
    body
}
pub async fn chat_completion_with_headers(
    req: &ChatCompletionRequest,
    api_key: &str,
    base_url: Option<&str>,
    extra_headers: &[(&'static str, String)],
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<ChatCompletionResponse> {
    let endpoint = format!(
        "{}/v1/chat/completions",
        normalize_base_url(base_url, DEFAULT_BASE_URL)
    );
    chat_completion_at(req, api_key, &endpoint, extra_headers, proxy, ctx).await
}
pub async fn chat_completion_at(
    req: &ChatCompletionRequest,
    api_key: &str,
    endpoint: &str,
    extra_headers: &[(&'static str, String)],
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<ChatCompletionResponse> {
    let text = send_chat_completion(req, api_key, endpoint, extra_headers, proxy, ctx).await?;
    parse_completion_response(&text)
}
async fn send_chat_completion(
    req: &ChatCompletionRequest,
    api_key: &str,
    endpoint: &str,
    extra_headers: &[(&'static str, String)],
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<String> {
    let mut body = request_body(req);
    if body.is_null() {
        body = json!({
            "model": req.model,
            "messages": req.messages,
            "max_tokens": req.max_tokens.unwrap_or(4096),
            "temperature": req.temperature.unwrap_or(1.0),
        });
    }
    let mut headers = auth_headers(api_key);
    headers.extend_from_slice(extra_headers);
    let resp = send_with_retry(
        &build_client(proxy)?,
        reqwest::Method::POST,
        endpoint,
        &headers,
        &body,
        proxy,
        ctx,
    )
    .await?;
    super::read_limited_body(resp).await
}
fn parse_first_json_value(text: &str) -> Result<Value> {
    serde_json::Deserializer::from_str(text)
        .into_iter::<Value>()
        .next()
        .ok_or_else(|| anyhow::anyhow!("upstream returned an empty body"))?
        .map_err(|e| e.into())
}
fn parse_completion_response(text: &str) -> Result<ChatCompletionResponse> {
    parse_completion_value(parse_first_json_value(text)?)
}
fn parse_choice(value: &Value) -> Option<Choice> {
    let message_value = value.get("message")?;
    let mut message: Message = serde_json::from_value(message_value.clone()).unwrap_or_default();
    if message.role.is_empty() {
        message.role = "assistant".to_string();
    }
    if matches!(&message.content, Value::String(text) if text.is_empty())
        && let Some(reasoning) = message
            .reasoning_content
            .as_ref()
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    {
        message.content = Value::String(reasoning.to_string());
    }
    let mut extra = value.as_object()?.clone();
    for key in ["index", "message", "finish_reason"] {
        extra.remove(key);
    }
    Some(Choice {
        index: value["index"].as_u64().unwrap_or(0) as usize,
        message,
        finish_reason: value["finish_reason"]
            .as_str()
            .unwrap_or("stop")
            .to_string(),
        extra,
    })
}
pub fn parse_completion_value(json_resp: Value) -> Result<ChatCompletionResponse> {
    let id = json_resp["id"].as_str().unwrap_or("chatcmpl").to_string();
    let object = json_resp["object"]
        .as_str()
        .unwrap_or("chat.completion")
        .to_string();
    let model = json_resp["model"].as_str().unwrap_or("unknown").to_string();
    let created = json_resp["created"]
        .as_u64()
        .unwrap_or(chrono::Utc::now().timestamp() as u64);
    let choices: Vec<Choice> = json_resp["choices"]
        .as_array()
        .map(|choices| choices.iter().filter_map(parse_choice).collect())
        .unwrap_or_default();
    let pt = u32::try_from(json_resp["usage"]["prompt_tokens"].as_u64().unwrap_or(0))
        .unwrap_or(u32::MAX);
    let ct = u32::try_from(
        json_resp["usage"]["completion_tokens"]
            .as_u64()
            .unwrap_or(0),
    )
    .unwrap_or(u32::MAX);
    let cached =
        u32::try_from(crate::providers::cached_tokens_from_usage(&json_resp["usage"]).max(0))
            .unwrap_or(u32::MAX);
    let mut usage_extra = json_resp["usage"].as_object().cloned().unwrap_or_default();
    for key in [
        "prompt_tokens",
        "completion_tokens",
        "total_tokens",
        "cached_tokens",
    ] {
        usage_extra.remove(key);
    }
    let mut extra = json_resp.as_object().cloned().unwrap_or_default();
    for key in ["id", "object", "created", "model", "choices", "usage"] {
        extra.remove(key);
    }
    Ok(ChatCompletionResponse {
        id,
        object,
        created,
        model,
        choices,
        usage: Usage {
            prompt_tokens: pt,
            completion_tokens: ct,
            total_tokens: pt.saturating_add(ct),
            cached_tokens: cached,
            extra: usage_extra,
        },
        extra,
    })
}
pub async fn stream_chat_completion_with_headers(
    req: &ChatCompletionRequest,
    api_key: &str,
    base_url: Option<&str>,
    extra_headers: &[(&'static str, String)],
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<futures_util::stream::BoxStream<'static, Result<String, anyhow::Error>>> {
    let endpoint = format!(
        "{}/v1/chat/completions",
        normalize_base_url(base_url, DEFAULT_BASE_URL)
    );
    stream_chat_completion_at(req, api_key, &endpoint, extra_headers, proxy, ctx).await
}
pub async fn stream_chat_completion_at(
    req: &ChatCompletionRequest,
    api_key: &str,
    endpoint: &str,
    extra_headers: &[(&'static str, String)],
    proxy: Option<&engine::egress::EgressProxy>,
    ctx: &crate::providers::UpstreamCtx,
) -> Result<futures_util::stream::BoxStream<'static, Result<String, anyhow::Error>>> {
    let mut body = request_body(req);
    if body.is_null() {
        body = json!({
            "model": req.model,
            "messages": req.messages,
            "max_tokens": req.max_tokens.unwrap_or(4096),
            "temperature": req.temperature.unwrap_or(1.0),
        });
    }
    body["stream"] = json!(true);
    let mut headers = auth_headers(api_key);
    headers.extend_from_slice(extra_headers);
    headers.push(("accept", "text/event-stream".to_string()));
    let resp = send_with_retry(
        &build_stream_client(proxy)?,
        reqwest::Method::POST,
        endpoint,
        &headers,
        &body,
        proxy,
        ctx,
    )
    .await?;
    let probe = ctx.ttft.clone();
    let usage_probe = ctx.usage.clone();
    let client_wants_usage = req
        .stream_options
        .as_ref()
        .and_then(|options| options.get("include_usage"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut carry = String::new();
    let mut byte_carry = Vec::new();
    let stream = resp
        .bytes_stream()
        .map(move |chunk| -> Result<String, anyhow::Error> {
            let bytes = chunk?;
            super::stamp_ttft(&probe);
            let text = super::decode_utf8_chunk(&mut byte_carry, &bytes);
            let mut output = String::new();
            for data in super::drain_sse_data(&text, &mut carry) {
                if let Some(usage) = super::usage_in_data_line(&data) {
                    let pt = usage["prompt_tokens"].as_i64().unwrap_or(0);
                    let ct = usage["completion_tokens"].as_i64().unwrap_or(0);
                    let cached = super::cached_tokens_from_usage(&usage);
                    if pt > 0 || ct > 0 {
                        super::record_usage(
                            &usage_probe,
                            super::UsageTokens {
                                prompt: pt,
                                completion: ct,
                                cached,
                                reasoning: super::reasoning_tokens_from_usage(&usage),
                            },
                        );
                    }
                }
                if !client_wants_usage && usage_only_chunk(&data) {
                    continue;
                }
                output.push_str("data: ");
                output.push_str(&data);
                output.push_str("\n\n");
            }
            Ok(output)
        });
    Ok(Box::pin(stream))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parser_preserves_all_choices_and_unknown_response_fields() {
        let parsed = parse_completion_value(json!({
            "id": "cmpl_1",
            "object": "chat.completion",
            "created": 1,
            "model": "m",
            "system_fingerprint": "fp_1",
            "choices": [
                { "index": 0, "message": { "role": "assistant", "content": "one" },
                  "finish_reason": "stop", "logprobs": { "token": "one" } },
                { "index": 1, "message": { "role": "assistant", "content": "two" },
                  "finish_reason": "length" }
            ],
            "usage": {
                "prompt_tokens": 3,
                "completion_tokens": 4,
                "total_tokens": 7,
                "prompt_tokens_details": { "cached_tokens": 2 }
            }
        }))
        .unwrap();
        let rendered = serde_json::to_value(parsed).unwrap();
        assert_eq!(rendered["choices"].as_array().unwrap().len(), 2);
        assert_eq!(rendered["choices"][0]["logprobs"]["token"], "one");
        assert_eq!(rendered["system_fingerprint"], "fp_1");
        assert_eq!(
            rendered["usage"]["prompt_tokens_details"]["cached_tokens"],
            2
        );
    }
    #[test]
    fn oversize_upstream_token_counts_clamp_instead_of_truncating() {
        let parsed = parse_completion_value(json!({
            "id": "cmpl_1",
            "object": "chat.completion",
            "created": 1,
            "model": "m",
            "choices": [
                { "index": 0, "message": { "role": "assistant", "content": "one" },
                  "finish_reason": "stop" }
            ],
            "usage": {
                "prompt_tokens": 5_000_000_000u64,
                "completion_tokens": u64::MAX,
                "total_tokens": u64::MAX,
                "prompt_tokens_details": { "cached_tokens": -3 }
            }
        }))
        .unwrap();
        assert_eq!(parsed.usage.prompt_tokens, u32::MAX);
        assert_eq!(parsed.usage.completion_tokens, u32::MAX);
        assert_eq!(parsed.usage.total_tokens, u32::MAX, "sum must saturate");
        assert_eq!(parsed.usage.cached_tokens, 0);
    }
    #[test]
    fn request_body_strips_store_but_keeps_other_extra_fields() {
        let mut request = ChatCompletionRequest {
            model: "m".into(),
            messages: vec![Message {
                role: "user".into(),
                content: json!("hi"),
                ..Default::default()
            }],
            stream: true,
            ..Default::default()
        };
        request.extra.insert("store".into(), json!(false));
        request
            .extra
            .insert("reasoning_effort".into(), json!("high"));
        let body = request_body(&request);
        assert!(body.as_object().unwrap().get("store").is_none());
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"]["include_usage"], true);
    }
    #[test]
    fn stream_body_forces_usage_inclusion_even_if_client_disables_it() {
        let mut request = ChatCompletionRequest {
            model: "m".into(),
            messages: vec![],
            stream: true,
            ..Default::default()
        };
        assert_eq!(
            request_body(&request)["stream_options"]["include_usage"],
            true
        );
        request.stream_options = Some(json!({ "include_usage": false }));
        assert_eq!(
            request_body(&request)["stream_options"]["include_usage"],
            true
        );
        request.stream_options = Some(json!({ "include_usage": false, "extra": 7 }));
        let body = request_body(&request);
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert_eq!(body["stream_options"]["extra"], 7);
        request.stream_options = Some(json!({}));
        assert_eq!(
            request_body(&request)["stream_options"]["include_usage"],
            true
        );
    }
    #[test]
    fn max_completion_tokens_keeps_its_wire_spelling() {
        let request = ChatCompletionRequest {
            model: "m".into(),
            messages: vec![],
            max_tokens: Some(64),
            output_token_field: OutputTokenField::MaxCompletionTokens,
            ..Default::default()
        };
        let body = request_body(&request);
        assert_eq!(body["max_completion_tokens"], 64);
        assert!(body.get("max_tokens").is_none());

        let request = ChatCompletionRequest {
            model: "m".into(),
            messages: vec![],
            max_tokens: Some(64),
            ..Default::default()
        };
        let body = request_body(&request);
        assert_eq!(body["max_tokens"], 64);
        assert!(body.get("max_completion_tokens").is_none());
    }

    #[test]
    fn usage_only_frames_are_distinguished_from_deltas() {
        assert!(usage_only_chunk(
            r#"{"choices":[],"usage":{"prompt_tokens":1,"completion_tokens":2}}"#
        ));
        assert!(!usage_only_chunk(
            r#"{"choices":[{"delta":{"content":"x"}}],"usage":null}"#
        ));
        assert!(!usage_only_chunk("[DONE]"));
    }
}
