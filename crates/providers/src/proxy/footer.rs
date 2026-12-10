use super::MAX_CACHED_RESPONSE_BYTES;
use axum::body::Body;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use engine::domain::types::ChatCompletionResponse;
use futures_util::{Stream, StreamExt};
use serde_json::{Value, json};
const SEPARATOR: &str = "\n\n";
fn footer_text(footer: &str) -> String {
    format!("{SEPARATOR}{}", footer.trim())
}
pub(super) fn append_to_completion(response: &mut ChatCompletionResponse, footer: &str) {
    let text = footer_text(footer);
    for choice in response.choices.iter_mut() {
        append_content_text(&mut choice.message.content, &text);
    }
}
fn append_content_text(content: &mut Value, text: &str) {
    match content {
        Value::String(s) => s.push_str(text),
        Value::Array(parts) => match parts.iter().rposition(|p| p["text"].is_string()) {
            Some(idx) => {
                let joined = match parts[idx]["text"].as_str() {
                    Some(existing) => format!("{existing}{text}"),
                    None => text.to_string(),
                };
                parts[idx]["text"] = Value::String(joined);
            }
            None => parts.push(json!({ "type": "text", "text": text })),
        },
        _ => {}
    }
}
pub(super) fn strip_from_content(content: &mut Value, footer: &str) -> usize {
    if footer.trim().is_empty() {
        return 0;
    }
    let block = footer_text(footer);
    match content {
        Value::String(s) => strip_from_str(s, &block),
        Value::Array(parts) => parts
            .iter_mut()
            .rev()
            .map(|part| match part.get_mut("text") {
                Some(Value::String(s)) => strip_from_str(s, &block),
                _ => 0,
            })
            .sum(),
        _ => 0,
    }
}
fn strip_from_str(s: &mut String, block: &str) -> usize {
    const MAX_BLOCKS: usize = 16;
    let mut taken = 0;
    while taken < MAX_BLOCKS {
        let end = s.trim_end().len();
        if end < block.len() || !s[..end].ends_with(block) {
            break;
        }
        s.truncate(end - block.len());
        taken += 1;
    }
    taken
}
pub(super) fn sse_body<S>(frames: S, footer: Option<String>, model: &str) -> Body
where
    S: Stream<Item = Result<Bytes, anyhow::Error>> + Send + 'static,
{
    match footer {
        Some(text) => Body::from_stream(attach_sse(frames, text, model.to_string())),
        None => Body::from_stream(frames),
    }
}
pub(super) async fn attach_to_response(
    response: Response,
    footer: Option<String>,
    model: &str,
) -> Response {
    let Some(footer) = footer else {
        return response;
    };
    let is_sse = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"));
    let (parts, body) = response.into_parts();
    if is_sse {
        let frames = body
            .into_data_stream()
            .map(|r| r.map_err(|e| anyhow::anyhow!("cached stream read failed: {e}")));
        return Response::from_parts(parts, sse_body(frames, Some(footer), model));
    }
    let bytes = match axum::body::to_bytes(body, MAX_CACHED_RESPONSE_BYTES).await {
        Ok(b) => b,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let Ok(mut value) = serde_json::from_slice::<Value>(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    let text = footer_text(&footer);
    if let Some(choices) = value["choices"].as_array_mut() {
        for choice in choices {
            append_content_text(&mut choice["message"]["content"], &text);
        }
    }
    match serde_json::to_vec(&value) {
        Ok(body) => Response::from_parts(parts, Body::from(body)),
        Err(_) => Response::from_parts(parts, Body::from(bytes)),
    }
}
fn footer_frame(model: &str, text: &str) -> Vec<u8> {
    let created = chrono::Utc::now().timestamp() as u64;
    let chunk = json!({
        "id": format!("chatcmpl-footer-{created}"),
        "object": "chat.completion.chunk",
        "created": created,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": { "content": text },
            "finish_reason": null
        }]
    });
    format!("data: {chunk}\n\n").into_bytes()
}
pub(super) fn attach_sse<S>(frames: S, footer: String, model: String) -> impl Stream<Item = S::Item>
where
    S: Stream<Item = Result<Bytes, anyhow::Error>>,
{
    let footer_frame = footer_frame(&model, &footer_text(&footer));
    let mut pending = Some(footer_frame);
    let mut carry: Vec<u8> = Vec::new();
    async_stream::stream! {
        futures_util::pin_mut!(frames);
        while let Some(item) = frames.next().await {
            let chunk = match item {
                Ok(chunk) => chunk,
                Err(e) => {
                    yield Err(e);
                    return;
                }
            };
            carry.extend_from_slice(&chunk);
            let mut out: Vec<u8> = Vec::new();
            while let Some(end) = frame_end(&carry) {
                let frame: Vec<u8> = carry.drain(..end).collect();
                if pending.is_some() && closes_answer(&frame) {
                    let footer = pending.take().expect("checked above");
                    match split_closing(&frame) {
                        Some((content, closer)) => {
                            out.extend_from_slice(&content);
                            out.extend_from_slice(&footer);
                            out.extend_from_slice(&closer);
                            continue;
                        }
                        None => out.extend_from_slice(&footer),
                    }
                }
                out.extend_from_slice(&frame);
            }
            if !out.is_empty() {
                yield Ok(Bytes::from(out));
            }
        }
        if !carry.is_empty() {
            yield Ok(Bytes::from(carry));
        }
    }
}
fn frame_end(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\n\n").map(|i| i + 2)
}
fn split_closing(frame: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let text = std::str::from_utf8(frame).ok()?;
    let payload = text
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim)
        .find(|p| !p.is_empty())?;
    let value: Value = serde_json::from_str(payload).ok()?;
    let choices = value["choices"].as_array()?;
    let carries_text = choices.iter().any(|c| {
        c["delta"]["content"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    });
    if !carries_text {
        return None;
    }
    let mut head = value.clone();
    for choice in head["choices"].as_array_mut()? {
        choice["finish_reason"] = Value::Null;
    }
    let mut tail = value;
    for choice in tail["choices"].as_array_mut()? {
        if let Some(delta) = choice["delta"].as_object_mut() {
            delta.remove("content");
        }
    }
    Some((
        format!("data: {head}\n\n").into_bytes(),
        format!("data: {tail}\n\n").into_bytes(),
    ))
}
fn closes_answer(frame: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(frame) else {
        return false;
    };
    let payload = text
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim)
        .find(|p| !p.is_empty());
    let Some(payload) = payload else {
        return false;
    };
    if payload == "[DONE]" {
        return true;
    }
    let Ok(value) = serde_json::from_str::<Value>(payload) else {
        return false;
    };
    value["choices"]
        .as_array()
        .is_some_and(|choices| choices.iter().any(|c| !c["finish_reason"].is_null()))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn completion(content: Value) -> ChatCompletionResponse {
        serde_json::from_value(json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "created": 1,
            "model": "m",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": content },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 }
        }))
        .expect("completion parses")
    }
    #[test]
    fn non_stream_append_keeps_answer_and_trims_footer() {
        let mut c = completion(json!("Hello"));
        append_to_completion(&mut c, "  Powered by Rap Router  ");
        assert_eq!(
            c.choices[0].message.content.as_str(),
            Some("Hello\n\nPowered by Rap Router")
        );
    }
    #[test]
    fn non_stream_append_handles_null_and_multimodal_content() {
        let mut c = completion(Value::Null);
        append_to_completion(&mut c, "footer");
        assert_eq!(c.choices[0].message.content, Value::Null);
        let mut c = completion(json!([
            { "type": "image_url", "image_url": { "url": "x" } },
            { "type": "text", "text": "caption" }
        ]));
        append_to_completion(&mut c, "footer");
        assert_eq!(c.choices[0].message.content[1]["text"], "caption\n\nfooter");
        assert_eq!(c.choices[0].message.content[0]["type"], "image_url");
    }
    async fn run_sse(chunks: Vec<Result<Bytes, anyhow::Error>>) -> String {
        let stream = futures_util::stream::iter(chunks);
        let out = attach_sse(stream, "Rap Router".to_string(), "m".to_string())
            .collect::<Vec<_>>()
            .await;
        out.into_iter()
            .map(|r| String::from_utf8_lossy(&r.expect("no upstream error")).into_owned())
            .collect()
    }
    #[tokio::test]
    async fn sse_footer_precedes_finish_and_keeps_done_last() {
        let out = run_sse(vec![
            Ok(Bytes::from(
                "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n",
            )),
            Ok(Bytes::from(
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            )),
            Ok(Bytes::from("data: [DONE]\n\n")),
        ])
        .await;
        let footer_at = out.find("Rap Router").expect("footer frame present");
        let finish_at = out.find("finish_reason\":\"stop").expect("finish frame");
        assert!(
            footer_at < finish_at,
            "footer must precede the finish chunk"
        );
        assert_eq!(out.matches("[DONE]").count(), 1);
        assert!(out.ends_with("data: [DONE]\n\n"));
        assert_eq!(out.matches("Rap Router").count(), 1);
    }
    #[tokio::test]
    async fn sse_footer_before_done_when_no_finish_chunk() {
        let out = run_sse(vec![
            Ok(Bytes::from(
                "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n",
            )),
            Ok(Bytes::from("data: [DONE]\n\ndata: [DONE]\n\n")),
        ])
        .await;
        assert_eq!(out.matches("Rap Router").count(), 1);
        assert!(
            out.find("Rap Router").unwrap() < out.find("[DONE]").unwrap(),
            "footer must precede the terminator"
        );
    }
    #[tokio::test]
    async fn sse_footer_after_content_packed_into_the_finish_frame() {
        let out = run_sse(vec![
            Ok(Bytes::from(
                "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\n",
            )),
            Ok(Bytes::from(
                "data: {\"choices\":[{\"delta\":{\"content\":\"HELLO\"},\"finish_reason\":\"stop\"}]}\n\n",
            )),
            Ok(Bytes::from("data: [DONE]\n\n")),
        ])
        .await;
        let content_at = out.find("\"HELLO\"").expect("content frame present");
        let footer_at = out.find("Rap Router").expect("footer frame present");
        let finish_at = out
            .rfind("finish_reason\":\"stop")
            .expect("finish frame present");
        assert!(content_at < footer_at, "footer must follow the content");
        assert!(
            footer_at < finish_at,
            "footer must precede the finish frame"
        );
        assert!(out.ends_with("data: [DONE]\n\n"));
        assert_eq!(out.matches("Rap Router").count(), 1);
    }
    #[tokio::test]
    async fn sse_toolcall_finish_frame_takes_the_footer_upfront() {
        let out = run_sse(vec![
            Ok(Bytes::from(
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            )),
            Ok(Bytes::from("data: [DONE]\n\n")),
        ])
        .await;
        let footer_at = out.find("Rap Router").expect("footer frame present");
        let finish_at = out
            .find("finish_reason\":\"tool_calls")
            .expect("finish frame");
        assert!(footer_at < finish_at);
        assert_eq!(
            out.matches("finish_reason\":\"tool_calls").count(),
            1,
            "frame must not be split"
        );
    }
    #[tokio::test]
    async fn sse_reassembles_split_frames_and_skips_truncated_streams() {
        let out = run_sse(vec![
            Ok(Bytes::from(
                "data: {\"choices\":[{\"delta\":{\"content\":\"h",
            )),
            Ok(Bytes::from(
                "i\"},\"finish_reason\":null}]}\n\ndata: [DONE]\n",
            )),
            Ok(Bytes::from("\n")),
        ])
        .await;
        assert!(out.contains("\"content\":\"hi\""));
        assert_eq!(out.matches("Rap Router").count(), 1);
        let truncated = run_sse(vec![Ok(Bytes::from("data: {\"choices\":[]}\n\n"))]).await;
        assert_eq!(truncated, "data: {\"choices\":[]}\n\n");
    }
    #[test]
    fn closes_answer_reads_the_payload_only() {
        assert!(closes_answer(b"data: [DONE]\n\n"));
        assert!(closes_answer(
            b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n"
        ));
        assert!(!closes_answer(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"},\"finish_reason\":null}]}\n\n"
        ));
        assert!(!closes_answer(b": keep-alive\n\n"));
    }
    #[test]
    fn strip_removes_single_and_repeated_blocks() {
        let mut content =
            Value::String("Hello\n\nServed by Rap Router\n\nServed by Rap Router".into());
        assert_eq!(strip_from_content(&mut content, "Served by Rap Router"), 2);
        assert_eq!(content.as_str(), Some("Hello"));
        let mut content = Value::String("Hello\n\nServed by Rap Router\n".into());
        assert_eq!(strip_from_content(&mut content, "Served by Rap Router"), 1);
        assert_eq!(content.as_str(), Some("Hello"));
        let mut content = Value::String("\n\nServed by Rap Router".into());
        assert_eq!(strip_from_content(&mut content, "Served by Rap Router"), 1);
        assert_eq!(content.as_str(), Some(""));
    }
    #[test]
    fn strip_keeps_text_it_did_not_append() {
        let mut content = Value::String("I wrote Served by Rap Router".into());
        assert_eq!(strip_from_content(&mut content, "Served by Rap Router"), 0);
        assert_eq!(content.as_str(), Some("I wrote Served by Rap Router"));
        let mut content = Value::Null;
        assert_eq!(strip_from_content(&mut content, "Served by Rap Router"), 0);
        let mut content = Value::String("answer\n\n   ".into());
        assert_eq!(strip_from_content(&mut content, "   "), 0);
        assert_eq!(content.as_str(), Some("answer\n\n   "));
    }
    #[test]
    fn strip_handles_multimodal_content() {
        let mut content = json!([
            { "type": "text", "text": "caption\n\nfooter" },
            { "type": "image_url", "image_url": { "url": "x" } }
        ]);
        assert_eq!(strip_from_content(&mut content, "footer"), 1);
        assert_eq!(content[0]["text"], "caption");
        assert_eq!(content[1]["type"], "image_url");
    }
}
