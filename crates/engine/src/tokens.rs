//! Local token estimation used only when an upstream omits `usage`.
//!
//! This is deliberately a heuristic: roughly four Unicode scalar values per
//! token, plus a small per-message framing cost and a flat estimate for image
//! parts. It is not a tokenizer and must never replace provider-reported usage.

use crate::domain::types::{ChatCompletionResponse, Message};
use serde_json::Value;

const MESSAGE_OVERHEAD_TOKENS: i64 = 4;
const IMAGE_TOKENS: i64 = 85;

pub fn estimate_chars(chars: usize) -> i64 {
    if chars == 0 {
        0
    } else {
        ((chars as i64) + 3) / 4
    }
}

pub fn estimate_text_tokens(text: &str) -> i64 {
    estimate_chars(text.chars().count())
}

fn content_shape(content: &Value) -> (usize, i64) {
    match content {
        Value::String(text) => (text.chars().count(), 0),
        Value::Array(parts) => {
            let mut chars = 0;
            let mut images = 0;
            for part in parts {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    chars += text.chars().count();
                }
                let kind = part.get("type").and_then(Value::as_str);
                if matches!(
                    kind,
                    Some("image_url") | Some("image") | Some("input_image")
                ) {
                    images += 1;
                }
            }
            (chars, images)
        }
        Value::Null => (0, 0),
        other => (other.to_string().chars().count(), 0),
    }
}

fn tool_calls_shape(value: Option<&Value>) -> usize {
    let Some(Value::Array(calls)) = value else {
        return 0;
    };
    calls
        .iter()
        .map(|call| {
            let name = call
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let arguments = call
                .pointer("/function/arguments")
                .and_then(Value::as_str)
                .unwrap_or("");
            name.chars().count() + arguments.chars().count()
        })
        .sum()
}

pub fn estimate_message_tokens(message: &Message) -> i64 {
    let (chars, images) = content_shape(&message.content);
    let mut chars = chars + tool_calls_shape(message.tool_calls.as_ref());
    if let Some(reasoning) = message.reasoning_content.as_ref().and_then(Value::as_str) {
        chars += reasoning.chars().count();
    }
    estimate_chars(chars) + MESSAGE_OVERHEAD_TOKENS + images * IMAGE_TOKENS
}

pub fn estimate_messages_tokens(messages: &[Message]) -> i64 {
    messages.iter().map(estimate_message_tokens).sum::<i64>() + MESSAGE_OVERHEAD_TOKENS
}

pub fn estimate_response_tokens(response: &ChatCompletionResponse) -> i64 {
    response
        .choices
        .iter()
        .map(|choice| estimate_message_tokens(&choice.message))
        .sum()
}

/// Characters added by one OpenAI-shaped streaming delta. Used to estimate a
/// completion when the stream never carries a usage chunk.
pub fn delta_chars(data: &Value) -> usize {
    let delta = &data["choices"][0]["delta"];
    let mut chars = match &delta["content"] {
        Value::String(text) => text.chars().count(),
        Value::Array(parts) => content_shape(&Value::Array(parts.clone())).0,
        _ => 0,
    };
    if let Some(reasoning) = delta
        .get("reasoning_content")
        .or_else(|| delta.get("reasoning"))
        .and_then(Value::as_str)
    {
        chars += reasoning.chars().count();
    }
    chars + tool_calls_shape(delta.get("tool_calls"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_estimate_rounds_four_characters_per_token() {
        assert_eq!(estimate_text_tokens(""), 0);
        assert_eq!(estimate_text_tokens("a"), 1);
        assert_eq!(estimate_text_tokens("abcd"), 1);
        assert_eq!(estimate_text_tokens("abcde"), 2);
    }

    #[test]
    fn message_estimate_ignores_image_payload_and_charges_the_image_once() {
        let message = Message {
            role: "user".to_string(),
            content: json!([
                { "type": "text", "text": "hello" },
                { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAAA" } }
            ]),
            ..Default::default()
        };
        let tokens = estimate_message_tokens(&message);
        assert_eq!(tokens, 4 + 2 + IMAGE_TOKENS);
    }

    #[test]
    fn delta_estimate_reads_content_and_tool_arguments() {
        let value = json!({
            "choices": [{
                "delta": {
                    "content": "hello",
                    "tool_calls": [{ "function": { "name": "f", "arguments": "{\"a\":1}" } }]
                }
            }]
        });
        assert_eq!(delta_chars(&value), 5 + 1 + 7);
    }
}
