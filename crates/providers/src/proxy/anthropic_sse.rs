use axum::body::Body;
use axum::response::Response;
use bytes::Bytes;
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::collections::HashMap;
enum OpenBlock {
    Text(u32),
    Tool(u32),
}
struct State {
    model: String,
    message_id: Option<String>,
    started: bool,
    open: Vec<OpenBlock>,
    next_index: u32,
    tools: HashMap<u64, u32>,
    stop_reason: Option<&'static str>,
    input_tokens: i64,
    output_tokens: i64,
    finished: bool,
    carry: Vec<u8>,
}
impl State {
    fn new(model: String) -> Self {
        Self {
            model,
            message_id: None,
            started: false,
            open: Vec::new(),
            next_index: 0,
            tools: HashMap::new(),
            stop_reason: None,
            input_tokens: 0,
            output_tokens: 0,
            finished: false,
            carry: Vec::new(),
        }
    }
    fn event(name: &str, data: Value) -> Bytes {
        Bytes::from(format!("event: {name}\ndata: {data}\n\n"))
    }
    fn message_start(&mut self) -> Option<Bytes> {
        if self.started {
            return None;
        }
        self.started = true;
        let id = self
            .message_id
            .clone()
            .unwrap_or_else(|| "msg_raprouter".to_string());
        Some(Self::event(
            "message_start",
            json!({
                "type": "message_start",
                "message": {
                    "id": id,
                    "type": "message",
                    "role": "assistant",
                    "model": self.model,
                    "content": [],
                    "stop_reason": Value::Null,
                    "stop_sequence": Value::Null,
                    "usage": { "input_tokens": self.input_tokens, "output_tokens": 0 }
                }
            }),
        ))
    }
    fn open_text(&mut self, out: &mut Vec<Bytes>) {
        if matches!(self.open.last(), Some(OpenBlock::Text(_))) {
            return;
        }
        if let Some(start) = self.message_start() {
            out.push(start);
        }
        self.close_text(out);
        let index = self.next_index;
        self.next_index += 1;
        self.open.push(OpenBlock::Text(index));
        out.push(Self::event(
            "content_block_start",
            json!({
                "type": "content_block_start",
                "index": index,
                "content_block": { "type": "text", "text": "" }
            }),
        ));
    }
    fn close_text(&mut self, out: &mut Vec<Bytes>) {
        if matches!(self.open.last(), Some(OpenBlock::Text(_)))
            && let Some(OpenBlock::Text(index)) = self.open.pop()
        {
            out.push(Self::event(
                "content_block_stop",
                json!({ "type": "content_block_stop", "index": index }),
            ));
        }
    }
    fn close_open(&mut self, out: &mut Vec<Bytes>) {
        while let Some(block) = self.open.pop() {
            let index = match block {
                OpenBlock::Text(index) => index,
                OpenBlock::Tool(index) => index,
            };
            out.push(Self::event(
                "content_block_stop",
                json!({ "type": "content_block_stop", "index": index }),
            ));
        }
    }
    fn finish(&mut self, out: &mut Vec<Bytes>) {
        if self.finished {
            return;
        }
        if let Some(start) = self.message_start() {
            out.push(start);
        }
        self.close_open(out);
        let stop_reason = self.stop_reason.unwrap_or("end_turn");
        out.push(Self::event(
            "message_delta",
            json!({
                "type": "message_delta",
                "delta": { "stop_reason": stop_reason, "stop_sequence": Value::Null },
                "usage": { "output_tokens": self.output_tokens }
            }),
        ));
        out.push(Self::event(
            "message_stop",
            json!({ "type": "message_stop" }),
        ));
        self.finished = true;
    }
    fn handle_data(&mut self, data: &str) -> Vec<Bytes> {
        let mut out = Vec::new();
        if data == "[DONE]" {
            self.finish(&mut out);
            return out;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            return out;
        };
        if let Some(err) = value.get("error") {
            out.push(Self::event(
                "error",
                json!({ "type": "error", "error": err }),
            ));
            self.finished = true;
            return out;
        }
        if self.message_id.is_none()
            && let Some(id) = value.get("id").and_then(Value::as_str)
        {
            self.message_id = Some(id.to_string());
        }
        if let Some(model) = value.get("model").and_then(Value::as_str)
            && !model.is_empty()
        {
            self.model = model.to_string();
        }
        if let Some(usage) = value.get("usage") {
            if let Some(n) = usage.get("prompt_tokens").and_then(Value::as_i64) {
                self.input_tokens = n;
            }
            if let Some(n) = usage.get("completion_tokens").and_then(Value::as_i64) {
                self.output_tokens = n;
            }
        }
        let Some(choice) = value.get("choices").and_then(|c| c.get(0)) else {
            return out;
        };
        let delta = choice.get("delta").cloned().unwrap_or(Value::Null);
        if let Some(text) = delta.get("content").and_then(Value::as_str)
            && !text.is_empty()
        {
            self.open_text(&mut out);
            if let Some(OpenBlock::Text(index)) = self.open.last() {
                out.push(Self::event(
                    "content_block_delta",
                    json!({
                        "type": "content_block_delta",
                        "index": index,
                        "delta": { "type": "text_delta", "text": text }
                    }),
                ));
            }
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                let openai_index = call.get("index").and_then(Value::as_u64).unwrap_or(0);
                let name = call
                    .pointer("/function/name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let arguments = call
                    .pointer("/function/arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let index = match self.tools.get(&openai_index) {
                    Some(index) => *index,
                    None => {
                        if let Some(start) = self.message_start() {
                            out.push(start);
                        }
                        self.close_text(&mut out);
                        let index = self.next_index;
                        self.next_index += 1;
                        let id = call
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("toolu_raprouter_{index}"));
                        self.open.push(OpenBlock::Tool(index));
                        self.tools.insert(openai_index, index);
                        out.push(Self::event(
                            "content_block_start",
                            json!({
                                "type": "content_block_start",
                                "index": index,
                                "content_block": {
                                    "type": "tool_use",
                                    "id": id,
                                    "name": name,
                                    "input": {}
                                }
                            }),
                        ));
                        index
                    }
                };
                if !arguments.is_empty() {
                    out.push(Self::event(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": index,
                            "delta": { "type": "input_json_delta", "partial_json": arguments }
                        }),
                    ));
                }
            }
        }
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            self.stop_reason = Some(match reason {
                "length" => "max_tokens",
                "tool_calls" | "function_call" => "tool_use",
                _ => "end_turn",
            });
        }
        out
    }
    fn data_line(line: &[u8]) -> Option<String> {
        let line = String::from_utf8_lossy(line);
        let line = line.trim_end_matches(['\r', '\n']);
        line.strip_prefix("data:")
            .map(|data| data.trim().to_string())
    }
    fn feed(&mut self, chunk: &[u8]) -> Vec<Bytes> {
        self.carry.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.carry.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.carry.drain(..=pos).collect();
            if let Some(data) = Self::data_line(&line) {
                out.extend(self.handle_data(&data));
            }
        }
        out
    }
    /// An upstream body may end without a trailing newline; that last frame is
    /// still a frame and must be handled before the message is closed.
    fn flush_carry(&mut self) -> Vec<Bytes> {
        if self.carry.is_empty() {
            return Vec::new();
        }
        let tail: Vec<u8> = std::mem::take(&mut self.carry);
        match Self::data_line(&tail) {
            Some(data) => self.handle_data(&data),
            None => Vec::new(),
        }
    }
}
pub fn wrap(resp: Response, model: String) -> Response {
    let (parts, body) = resp.into_parts();
    let mut state = State::new(model);
    let stream = async_stream::stream! {
        let mut input = body.into_data_stream();
        while let Some(chunk) = input.next().await {
            match chunk {
                Ok(bytes) => {
                    for event in state.feed(&bytes) {
                        yield Ok::<Bytes, std::io::Error>(event);
                    }
                }
                Err(e) => {
                    let mut out = Vec::new();
                    state.finish(&mut out);
                    for event in out {
                        yield Ok::<Bytes, std::io::Error>(event);
                    }
                    yield Err(std::io::Error::other(e.to_string()));
                    return;
                }
            }
        }
        for event in state.flush_carry() {
            yield Ok::<Bytes, std::io::Error>(event);
        }
        if !state.finished {
            let mut out = Vec::new();
            state.finish(&mut out);
            for event in out {
                yield Ok::<Bytes, std::io::Error>(event);
            }
        }
    };
    Response::from_parts(parts, Body::from_stream(stream))
}
#[cfg(test)]
mod tests {
    use super::State;
    fn text_of(events: &[bytes::Bytes]) -> String {
        events
            .iter()
            .map(|b| String::from_utf8_lossy(b).to_string())
            .collect()
    }
    #[test]
    fn text_stream_becomes_anthropic_events() {
        let mut state = State::new("m".into());
        let events = state.feed(
            br#"data: {"id":"c1","model":"up","choices":[{"delta":{"content":"Hel"}}]}
data: {"id":"c1","choices":[{"delta":{"content":"lo"}}]}
data: {"id":"c1","choices":[{"delta":{},"finish_reason":"stop"}]}
data: [DONE]
"#,
        );
        let text = text_of(&events);
        assert!(text.contains("event: message_start"), "{text}");
        assert!(text.contains("\"text\":\"Hel\""), "{text}");
        assert!(text.contains("\"text\":\"lo\""), "{text}");
        assert!(text.contains("event: content_block_stop"), "{text}");
        assert!(text.contains("\"stop_reason\":\"end_turn\""), "{text}");
        assert!(text.contains("event: message_stop"), "{text}");
        assert_eq!(text.matches("event: message_start").count(), 1);
    }
    #[test]
    fn an_openai_error_frame_becomes_an_anthropic_error_event() {
        let mut state = State::new("m".into());
        let events = state.feed(
            br#"data: {"error":{"message":"boom","type":"server_error","code":"upstream_stream_error"}}
"#,
        );
        let text = text_of(&events);
        assert!(text.contains("event: error"), "{text}");
        assert!(text.contains("\"type\":\"error\""), "{text}");
        assert!(text.contains("upstream_stream_error"), "{text}");
        assert!(
            state.finished,
            "an error frame must close the Anthropic stream"
        );
        assert!(
            !text.contains("message_stop"),
            "an error frame must not be followed by a normal message_stop: {text}"
        );
    }
    #[test]
    fn tool_call_becomes_input_json_delta() {
        let mut state = State::new("m".into());
        let events = state.feed(
            br#"data: {"id":"c2","choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"get","arguments":"{\"a\":"}}]}}]}
data: {"id":"c2","choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]}}]}
data: {"id":"c2","choices":[{"delta":{},"finish_reason":"tool_calls"}]}
data: [DONE]
"#,
        );
        let text = text_of(&events);
        assert!(text.contains("\"type\":\"tool_use\""), "{text}");
        assert!(text.contains("\"name\":\"get\""), "{text}");
        assert!(text.contains("\"partial_json\":\"{\\\"a\\\":\""), "{text}");
        assert!(text.contains("\"partial_json\":\"1}\""), "{text}");
        assert!(text.contains("\"stop_reason\":\"tool_use\""), "{text}");
    }
    #[test]
    fn a_frame_split_across_chunks_is_not_dropped() {
        let mut state = State::new("m".into());
        let mut events = state.feed(b"data: {\"id\":\"c3\",\"choices\":[{\"delta\":");
        assert!(events.is_empty());
        events = state.feed(b"{\"content\":\"hi\"}}]}\ndata: [DONE]\n");
        let text = text_of(&events);
        assert!(text.contains("\"text\":\"hi\""), "{text}");
        assert!(text.contains("message_stop"), "{text}");
    }
    #[test]
    fn a_stream_without_done_is_closed() {
        let mut state = State::new("m".into());
        let events = state.feed(
            br#"data: {"id":"c4","choices":[{"delta":{"content":"x"}}]}
"#,
        );
        let text = text_of(&events);
        assert!(text.contains("content_block_start"), "{text}");
        let mut closed = Vec::new();
        state.finish(&mut closed);
        let closed = text_of(&closed);
        assert!(closed.contains("message_stop"), "{closed}");
    }
    #[test]
    fn a_final_frame_without_a_newline_is_flushed_before_finish() {
        let mut state = State::new("m".into());
        let fed = state.feed(
            b"data: {\"id\":\"c5\",\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\ndata: {\"id\":\"c5\",\"choices\":[{\"delta\":{\"content\":\"y\"}}]}",
        );
        let mut text = text_of(&fed);
        assert!(
            !text.contains("\"text\":\"y\""),
            "the unterminated frame is still buffered: {text}"
        );
        text.push_str(&text_of(&state.flush_carry()));
        assert!(text.contains("\"text\":\"y\""), "{text}");
        let mut out = Vec::new();
        state.finish(&mut out);
        assert!(text_of(&out).contains("event: message_stop"));
    }
    #[test]
    fn a_buffered_done_frame_closes_the_message() {
        let mut state = State::new("m".into());
        state.feed(
            br#"data: {"id":"c6","choices":[{"delta":{"content":"z"}}]}
"#,
        );
        state.feed(b"data: [DONE]");
        let text = text_of(&state.flush_carry());
        assert!(text.contains("event: message_stop"), "{text}");
        assert!(state.finished);
        assert!(state.flush_carry().is_empty(), "carry is only flushed once");
    }
}
