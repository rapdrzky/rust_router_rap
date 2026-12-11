pub mod anthropic;
pub mod antigravity;
pub mod codex;
pub mod openai_generic;
use engine::egress::EgressProxy;
use engine::upstream::trim_base;
const MAX_BACKOFF_SECS: u64 = 5;
/// Env override for the upstream request total-timeout, resolved once at
/// startup rather than parsed on every provider request. Invalid or zero
/// values fall back to the caller's default.
static UPSTREAM_TIMEOUT_OVERRIDE: std::sync::LazyLock<Option<u64>> =
    std::sync::LazyLock::new(|| {
        std::env::var("RAPROUTER_UPSTREAM_TIMEOUT_SECS")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|value| *value > 0)
    });
pub fn upstream_timeout_secs(default: u64) -> u64 {
    UPSTREAM_TIMEOUT_OVERRIDE.unwrap_or(default)
}
pub fn normalize_base_url(base_url: Option<&str>, default: &str) -> String {
    let mut trimmed = trim_base(base_url, default);
    while let Some(stripped) = trimmed.strip_suffix("/v1") {
        if stripped.is_empty() || !stripped.contains("://") {
            break;
        }
        trimmed = stripped.to_string();
    }
    trimmed
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderAdapterKind {
    Mock,
    Anthropic,
    Antigravity,
    Codex,
    OpenAiCompatible,
}
impl ProviderAdapterKind {
    pub fn parse(provider_type: &str) -> Self {
        match provider_type {
            "mock" => Self::Mock,
            "anthropic" => Self::Anthropic,
            "antigravity" => Self::Antigravity,
            "codex" => Self::Codex,
            _ => Self::OpenAiCompatible,
        }
    }
}
/// Attempts per provider call. The caller's failover chain already covers
/// "another provider can serve this request"; a second identical attempt on
/// the same endpoint mostly burns latency for the same failure.
const MAX_ATTEMPTS: u32 = 2;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderCapabilities {
    pub chat: bool,
    pub streaming: bool,
    pub tools: bool,
    pub vision: bool,
    pub reasoning: bool,
    pub embeddings: bool,
    pub audio: bool,
    pub image_generation: bool,
    pub structured_output: bool,
}
pub fn capabilities_for(provider_type: &str) -> ProviderCapabilities {
    match ProviderAdapterKind::parse(provider_type) {
        ProviderAdapterKind::Mock => ProviderCapabilities {
            chat: true,
            streaming: true,
            tools: false,
            vision: false,
            reasoning: false,
            embeddings: false,
            audio: false,
            image_generation: false,
            structured_output: false,
        },
        ProviderAdapterKind::Anthropic => ProviderCapabilities {
            chat: true,
            streaming: true,
            tools: true,
            vision: true,
            reasoning: true,
            embeddings: false,
            audio: false,
            image_generation: false,
            structured_output: true,
        },
        ProviderAdapterKind::Antigravity => ProviderCapabilities {
            chat: true,
            streaming: true,
            tools: true,
            vision: true,
            reasoning: true,
            embeddings: false,
            audio: false,
            image_generation: true,
            structured_output: true,
        },
        ProviderAdapterKind::Codex => ProviderCapabilities {
            chat: true,
            streaming: true,
            tools: true,
            vision: true,
            reasoning: true,
            embeddings: false,
            audio: false,
            image_generation: false,
            structured_output: true,
        },
        ProviderAdapterKind::OpenAiCompatible => ProviderCapabilities {
            chat: true,
            streaming: true,
            tools: true,
            vision: true,
            reasoning: true,
            embeddings: true,
            audio: true,
            image_generation: true,
            structured_output: true,
        },
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClientBound {
    Total(u64),
    Read(u64),
}
type ClientKey = (Option<String>, ClientBound);
const CLIENT_SHARDS: usize = 8;
static CLIENTS: std::sync::LazyLock<
    Vec<std::sync::Mutex<std::collections::HashMap<ClientKey, reqwest::Client>>>,
> = std::sync::LazyLock::new(|| {
    (0..CLIENT_SHARDS)
        .map(|_| std::sync::Mutex::new(std::collections::HashMap::new()))
        .collect()
});
fn client_shard(key: &ClientKey) -> usize {
    let mut h: u64 = 0xcbf29ce484222325;
    if let Some(url) = &key.0 {
        for b in url.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    let (bound_tag, secs) = match key.1 {
        ClientBound::Total(s) => (0x01u64, s),
        ClientBound::Read(s) => (0x02u64, s),
    };
    h ^= bound_tag;
    h = h.wrapping_mul(0x100000001b3);
    h ^= secs;
    (h as usize) & (CLIENT_SHARDS - 1)
}
fn socket_proxy_url(proxy: Option<&EgressProxy>) -> Option<String> {
    proxy.filter(|p| !p.kind.is_relay()).map(|p| p.url.clone())
}
pub fn client(bound: ClientBound, proxy: Option<&EgressProxy>) -> anyhow::Result<reqwest::Client> {
    let proxy_url = socket_proxy_url(proxy);
    let key: ClientKey = (proxy_url.clone(), bound);
    if let Ok(cache) = CLIENTS[client_shard(&key)].lock()
        && let Some(existing) = cache.get(&key)
    {
        return Ok(existing.clone());
    }
    let mut builder = reqwest::Client::builder();
    builder = builder.dns_resolver(std::sync::Arc::new(engine::upstream::GuardedResolver));
    builder = builder.redirect(reqwest::redirect::Policy::custom(|attempt| {
        // Same origin, not merely the same host: a host-only comparison lets
        // an `https` hop downgrade to `http`, sending the provider's
        // Authorization header over a weaker connection. This mirrors the
        // shared gateway client's policy (`engine::http::same_origin`).
        let same_origin = attempt
            .previous()
            .last()
            .map(|last| engine::http::same_origin(last, attempt.url()))
            .unwrap_or(true);
        if attempt.previous().len() >= 5 || !same_origin {
            attempt.stop()
        } else {
            attempt.follow()
        }
    }));
    builder = match bound {
        ClientBound::Total(secs) => builder.timeout(std::time::Duration::from_secs(secs)),
        ClientBound::Read(secs) => builder.read_timeout(std::time::Duration::from_secs(secs)),
    };
    if let Some(p) = proxy {
        tracing::debug!(
            "Egress via {} '{}' (id={}, url={})",
            if p.kind.is_relay() { "relay" } else { "proxy" },
            p.name,
            p.id,
            p.url
        );
    }
    if let Some(url) = &proxy_url {
        builder = builder.proxy(reqwest::Proxy::all(url)?);
    }
    let built = builder.build()?;
    if let Ok(mut cache) = CLIENTS[client_shard(&key)].lock() {
        cache.insert(key, built.clone());
    }
    Ok(built)
}
const RELAY_TARGET_HEADER: &str = "x-relay-target";
const RELAY_PATH_HEADER: &str = "x-relay-path";
const RELAY_TOKEN_HEADER: &str = "x-relay-token";
fn relay_rewrite(
    egress: &EgressProxy,
    endpoint: &str,
) -> Option<(String, Vec<(&'static str, String)>)> {
    if !egress.kind.is_relay() {
        return None;
    }
    let url = reqwest::Url::parse(endpoint).ok()?;
    let host = url.host_str()?;
    let target = match url.port() {
        Some(port) => format!("{}://{}:{}", url.scheme(), host, port),
        None => format!("{}://{}", url.scheme(), host),
    };
    let path = match url.query() {
        Some(q) => format!("{}?{}", url.path(), q),
        None => url.path().to_string(),
    };
    let mut headers = vec![(RELAY_TARGET_HEADER, target), (RELAY_PATH_HEADER, path)];
    if let Some(token) = egress.relay_token.as_ref() {
        headers.push((RELAY_TOKEN_HEADER, token.clone()));
    }
    Some((egress.url.clone(), headers))
}
pub fn relay_request_for(
    egress: &EgressProxy,
    endpoint: &str,
) -> Option<(String, Vec<(&'static str, String)>)> {
    relay_rewrite(egress, endpoint)
}
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max).collect();
    format!("{}…", head)
}
pub fn usage_in_data_line(data: &str) -> Option<serde_json::Value> {
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    value.get("usage").cloned()
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageTokens {
    pub prompt: i64,
    pub completion: i64,
    pub cached: i64,
    pub reasoning: i64,
}
impl UsageTokens {
    pub fn total(&self) -> i64 {
        self.prompt + self.completion
    }
}
pub fn reasoning_tokens_from_usage(usage: &serde_json::Value) -> i64 {
    usage["completion_tokens_details"]["reasoning_tokens"]
        .as_i64()
        .or_else(|| usage["output_tokens_details"]["reasoning_tokens"].as_i64())
        .unwrap_or(0)
}
pub fn usage_tokens_from_json(usage: &serde_json::Value) -> UsageTokens {
    UsageTokens {
        prompt: usage["prompt_tokens"].as_i64().unwrap_or(0),
        completion: usage["completion_tokens"].as_i64().unwrap_or(0),
        cached: cached_tokens_from_usage(usage),
        reasoning: reasoning_tokens_from_usage(usage),
    }
}
pub fn cached_tokens_from_usage(usage: &serde_json::Value) -> i64 {
    usage["prompt_tokens_details"]["cached_tokens"]
        .as_i64()
        .or_else(|| usage["prompt_cache_hit_tokens"].as_i64())
        .or_else(|| usage["cache_read_input_tokens"].as_i64())
        .unwrap_or(0)
}
/// Retryable at the HTTP layer: a retry may succeed or the request should fail
/// over to another provider. 429 is included so rate limiting triggers
/// failover, but it is not a provider outage and must not open the breaker.
pub fn is_retryable(status: u16) -> bool {
    matches!(status, 408 | 425 | 429 | 500 | 502 | 503 | 504)
}
pub fn upstream_status(msg: &str) -> Option<u16> {
    let mut rest = msg;
    while let Some(pos) = rest.find("HTTP ") {
        let after = &rest[pos + "HTTP ".len()..];
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(status) = digits.parse::<u16>() {
            return Some(status);
        }
        rest = after;
    }
    None
}
/// Decodes a byte chunk that may end in the middle of a UTF-8 code point.
/// Incomplete trailing bytes stay in `carry` until the next chunk; only
/// genuinely invalid bytes become U+FFFD. This prevents multibyte text split
/// across upstream chunks from being corrupted before SSE line parsing.
pub(crate) fn decode_utf8_chunk(carry: &mut Vec<u8>, bytes: &[u8]) -> String {
    if carry.is_empty()
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return text.to_string();
    }
    carry.extend_from_slice(bytes);
    let mut out = String::new();
    loop {
        let (valid, error_len) = match std::str::from_utf8(carry) {
            Ok(text) => {
                out.push_str(text);
                carry.clear();
                break;
            }
            Err(e) => (e.valid_up_to(), e.error_len()),
        };
        if valid > 0 {
            out.push_str(
                std::str::from_utf8(&carry[..valid])
                    .expect("valid prefix was reported by UTF-8 validator"),
            );
            carry.drain(..valid);
        }
        match error_len {
            Some(len) => {
                out.push('\u{FFFD}');
                carry.drain(..len);
            }
            None => break,
        }
    }
    out
}
pub fn drain_sse_data(chunk: &str, carry: &mut String) -> Vec<String> {
    carry.push_str(chunk);
    let mut out = Vec::new();
    let mut consumed = 0usize;
    while let Some(rel) = carry[consumed..].find('\n') {
        let end = consumed + rel;
        let line = &carry[consumed..end];
        consumed = end + 1;
        if let Some(data) = line.strip_prefix("data:") {
            let data = data.trim();
            if !data.is_empty() {
                out.push(data.to_string());
            }
        }
    }
    carry.drain(..consumed);
    out
}
pub fn flush_sse_data(carry: &mut String) -> Option<String> {
    let data = carry.trim().to_string();
    carry.clear();
    data.strip_prefix("data:")
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
}
fn retry_after_secs(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok()
}
fn backoff_for(attempt: u32, retry_after: Option<u64>) -> u64 {
    let base = retry_after.unwrap_or_else(|| 1u64 << (attempt - 1).min(4));
    base.min(MAX_BACKOFF_SECS)
}
pub async fn read_limited_body(response: reqwest::Response) -> anyhow::Result<String> {
    read_body_limit(response, 16 * 1024 * 1024).await
}
async fn read_body_limit(mut response: reqwest::Response, limit: usize) -> anyhow::Result<String> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        anyhow::bail!("upstream response exceeds {} bytes", limit);
    }
    let mut body = bytes::BytesMut::with_capacity(limit.min(64 * 1024));
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > limit.saturating_sub(body.len()) {
            anyhow::bail!("upstream response exceeds {} bytes", limit);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}
async fn read_error_body(response: reqwest::Response) -> String {
    read_body_limit(response, 64 * 1024)
        .await
        .unwrap_or_else(|e| e.to_string())
}
pub const RESERVED_UPSTREAM_HEADERS: &[&str] = &[
    "authorization",
    "x-api-key",
    "content-length",
    "transfer-encoding",
    "connection",
    "host",
    "content-type",
    "x-forwarded-for",
    "x-real-ip",
    "forwarded",
    "cookie",
    "x-relay-token",
    "x-relay-target",
    "x-relay-path",
];
pub fn is_reserved_upstream_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    RESERVED_UPSTREAM_HEADERS.contains(&lower.as_str())
}
#[derive(Debug, Default, Clone)]
pub struct UpstreamCtx {
    pub timeout_secs: Option<u64>,
    pub headers: Vec<(String, String)>,
    /// Set by the proxy layer on streaming requests. `send_with_retry` records
    /// when the request left this gateway; the adapter stamps the elapsed time
    /// on the first upstream response byte.
    pub ttft: Option<crate::proxy::TtftProbe>,
    /// Set by the proxy layer on streaming requests; adapters that see a usage
    /// payload (Anthropic, Responses, Gemini) record it here so token accounting
    /// does not depend on the upstream emitting an OpenAI usage chunk.
    pub usage: Option<UsageProbe>,
}
pub type UsageProbe = std::sync::Arc<std::sync::Mutex<Option<UsageTokens>>>;
impl UpstreamCtx {
    pub fn from_provider(p: &engine::config::ProviderConfig) -> Self {
        Self {
            timeout_secs: p.timeout_secs.filter(|t| *t > 0).map(|t| t as u64),
            headers: p.custom_headers.clone(),
            ttft: None,
            usage: None,
        }
    }
}
pub fn record_usage(probe: &Option<UsageProbe>, tokens: UsageTokens) {
    if let Some(cell) = probe
        && let Ok(mut slot) = cell.lock()
    {
        *slot = Some(tokens);
    }
}
pub fn stamp_ttft(probe: &Option<crate::proxy::TtftProbe>) {
    use crate::proxy::TtftSample;
    if let Some(cell) = probe
        && let Ok(mut slot) = cell.lock()
        && let TtftSample::Dispatched(at) = *slot
    {
        *slot = TtftSample::Done(at.elapsed().as_millis() as i64);
    }
}
/// Record when an attempt left this gateway, so the first response byte can be
/// measured against it.
pub fn mark_dispatched(probe: &Option<crate::proxy::TtftProbe>) {
    use crate::proxy::TtftSample;
    if let Some(cell) = probe
        && let Ok(mut slot) = cell.lock()
    {
        *slot = TtftSample::Dispatched(std::time::Instant::now());
    }
}
pub async fn send_with_retry(
    client: &reqwest::Client,
    method: reqwest::Method,
    endpoint: &str,
    headers: &[(&str, String)],
    body: &serde_json::Value,
    egress: Option<&EgressProxy>,
    ctx: &UpstreamCtx,
) -> Result<reqwest::Response, anyhow::Error> {
    let mut last_error = String::from("no attempt was made");
    let relay = egress.and_then(|p| relay_rewrite(p, endpoint));
    let (send_url, relay_headers) = match &relay {
        Some((url, extra)) => (url.as_str(), extra.as_slice()),
        None => (endpoint, &[][..]),
    };
    for attempt in 1..=MAX_ATTEMPTS {
        let mut req = client.request(method.clone(), send_url).json(body);
        if let Some(secs) = ctx.timeout_secs {
            req = req.timeout(std::time::Duration::from_secs(secs));
        }
        for (name, value) in headers {
            req = req.header(*name, value.as_str());
        }
        for (name, value) in &ctx.headers {
            if is_reserved_upstream_header(name) {
                continue;
            }
            req = req.header(name.as_str(), value.as_str());
        }
        for (name, value) in relay_headers {
            req = req.header(*name, value.as_str());
        }
        mark_dispatched(&ctx.ttft);
        match req.send().await {
            Ok(resp) if resp.status().is_success() => return Ok(resp),
            Ok(resp) => {
                let status = resp.status();
                // A 429 is another provider's problem, not this endpoint's:
                // fail over instead of burning retries on the same URL.
                if status.as_u16() == 429 {
                    let text = truncate(&read_error_body(resp).await, 300);
                    return Err(anyhow::anyhow!("HTTP {}: {}", status.as_u16(), text));
                }
                let retry_after = resp
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(retry_after_secs);
                let text = read_error_body(resp).await;
                last_error = format!("HTTP {}: {}", status.as_u16(), truncate(&text, 300));
                if !is_retryable(status.as_u16()) || attempt == MAX_ATTEMPTS {
                    return Err(anyhow::anyhow!(last_error));
                }
                tokio::time::sleep(std::time::Duration::from_secs(backoff_for(
                    attempt,
                    retry_after,
                )))
                .await;
            }
            Err(e) => {
                last_error = format!("transport error: {}", e);
                if attempt == MAX_ATTEMPTS {
                    return Err(anyhow::anyhow!(last_error));
                }
                tokio::time::sleep(std::time::Duration::from_secs(backoff_for(attempt, None)))
                    .await;
            }
        }
    }
    Err(anyhow::anyhow!(last_error))
}
pub async fn chat_completion(
    provider_type: &str,
    req: &engine::domain::types::ChatCompletionRequest,
    api_key: &str,
    base_url: Option<&str>,
    proxy: Option<&EgressProxy>,
    ctx: &UpstreamCtx,
) -> anyhow::Result<engine::domain::types::ChatCompletionResponse> {
    match ProviderAdapterKind::parse(provider_type) {
        ProviderAdapterKind::Anthropic => {
            anthropic::chat_completion(req, api_key, base_url, proxy, ctx).await
        }
        ProviderAdapterKind::Antigravity => {
            antigravity::chat_completion(req, api_key, base_url, proxy, ctx).await
        }
        ProviderAdapterKind::Codex => {
            codex::chat_completion(req, api_key, base_url, proxy, ctx).await
        }
        ProviderAdapterKind::OpenAiCompatible => {
            openai_generic::chat_completion_with_headers(req, api_key, base_url, &[], proxy, ctx)
                .await
        }
        ProviderAdapterKind::Mock => {
            anyhow::bail!("mock provider requires the mock execution path")
        }
    }
}
pub async fn stream_chat_completion(
    provider_type: &str,
    req: &engine::domain::types::ChatCompletionRequest,
    api_key: &str,
    base_url: Option<&str>,
    proxy: Option<&EgressProxy>,
    ctx: &UpstreamCtx,
) -> anyhow::Result<futures_util::stream::BoxStream<'static, Result<String, anyhow::Error>>> {
    match ProviderAdapterKind::parse(provider_type) {
        ProviderAdapterKind::Anthropic => {
            anthropic::stream_chat_completion(req, api_key, base_url, proxy, ctx).await
        }
        ProviderAdapterKind::Antigravity => {
            antigravity::stream_chat_completion(req, api_key, base_url, proxy, ctx).await
        }
        ProviderAdapterKind::Codex => {
            codex::stream_chat_completion(req, api_key, base_url, proxy, ctx).await
        }
        ProviderAdapterKind::OpenAiCompatible => {
            openai_generic::stream_chat_completion_with_headers(
                req,
                api_key,
                base_url,
                &[],
                proxy,
                ctx,
            )
            .await
        }
        ProviderAdapterKind::Mock => {
            anyhow::bail!("mock provider requires the mock execution path")
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{
        ProviderAdapterKind, cached_tokens_from_usage, capabilities_for, decode_utf8_chunk,
        drain_sse_data, flush_sse_data, is_retryable, relay_rewrite, upstream_status,
    };
    use engine::egress::{EgressProxy, ProxyKind};
    use serde_json::json;
    #[test]
    fn utf8_chunk_decoder_preserves_split_multibyte_text() {
        let message = "data: {\"text\":\"é😀\"}\n\n";
        let bytes = message.as_bytes();
        for split in 1..bytes.len() {
            let mut carry = Vec::new();
            let mut decoded = decode_utf8_chunk(&mut carry, &bytes[..split]);
            decoded.push_str(&decode_utf8_chunk(&mut carry, &bytes[split..]));
            assert_eq!(decoded, message, "split at byte {split}");
            assert!(
                carry.is_empty(),
                "carry must be empty after the final chunk"
            );
        }
    }
    #[test]
    fn utf8_chunk_decoder_keeps_an_incomplete_tail() {
        let bytes = "é".as_bytes();
        let mut carry = Vec::new();
        assert_eq!(decode_utf8_chunk(&mut carry, &bytes[..1]), "");
        assert_eq!(carry, &bytes[..1]);
        assert_eq!(decode_utf8_chunk(&mut carry, &bytes[1..]), "é");
        assert!(carry.is_empty());
    }

    #[test]
    fn adapter_registry_normalizes_known_and_custom_types() {
        assert_eq!(
            ProviderAdapterKind::parse("mock"),
            ProviderAdapterKind::Mock
        );
        assert_eq!(
            ProviderAdapterKind::parse("anthropic"),
            ProviderAdapterKind::Anthropic
        );
        assert_eq!(
            ProviderAdapterKind::parse("codex"),
            ProviderAdapterKind::Codex
        );
        assert_eq!(
            ProviderAdapterKind::parse("custom-openai"),
            ProviderAdapterKind::OpenAiCompatible
        );
    }
    #[test]
    fn capabilities_are_explicit_per_adapter() {
        let anthropic = capabilities_for("anthropic");
        assert!(anthropic.chat && anthropic.streaming && anthropic.tools);
        assert!(!anthropic.embeddings && !anthropic.image_generation);
        let openai = capabilities_for("openai");
        assert!(openai.chat && openai.streaming && openai.tools && openai.embeddings);
        let mock = capabilities_for("mock");
        assert!(mock.chat && mock.streaming);
        assert!(!mock.tools && !mock.embeddings);
    }
    fn relay(kind: ProxyKind, url: &str) -> EgressProxy {
        EgressProxy {
            id: "1".into(),
            name: "r".into(),
            url: url.into(),
            kind,
            relay_token: Some("shared-secret".into()),
        }
    }
    #[test]
    fn relay_rewrite_splits_target_and_path() {
        let egress = relay(ProxyKind::Cloudflare, "https://relay.example.workers.dev");
        let (url, headers) =
            relay_rewrite(&egress, "https://api.openai.com/v1/chat/completions?x=1")
                .expect("a relay kind must rewrite");
        assert_eq!(url, "https://relay.example.workers.dev");
        assert_eq!(
            headers[0],
            ("x-relay-target", "https://api.openai.com".to_string())
        );
        assert_eq!(
            headers[1],
            ("x-relay-path", "/v1/chat/completions?x=1".to_string())
        );
    }
    #[test]
    fn relay_token_is_added_only_for_relay_kind() {
        let relay_proxy = relay(ProxyKind::Deno, "https://relay.example");
        let (_, relay_headers) = relay_rewrite(&relay_proxy, "https://api.example/v1").unwrap();
        assert!(
            relay_headers
                .iter()
                .any(|(name, value)| { *name == "x-relay-token" && value == "shared-secret" })
        );

        let forward_proxy = relay(ProxyKind::Forward, "http://proxy.example");
        assert!(relay_rewrite(&forward_proxy, "https://api.example/v1").is_none());
    }
    #[tokio::test]
    async fn send_with_retry_sends_relay_token_with_upstream_authorization() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let request = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = vec![0; 16 * 1024];
            let count = socket.read(&mut bytes).await.unwrap();
            let request = String::from_utf8_lossy(&bytes[..count]).to_ascii_lowercase();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                .await
                .unwrap();
            request
        });
        let egress = relay(ProxyKind::Cloudflare, &format!("http://{address}"));
        let client = super::client(super::ClientBound::Total(10), Some(&egress)).unwrap();
        super::send_with_retry(
            &client,
            reqwest::Method::POST,
            "https://api.example/v1/chat/completions",
            &[("authorization", "Bearer upstream-secret".into())],
            &json!({"model": "test"}),
            Some(&egress),
            &super::UpstreamCtx::default(),
        )
        .await
        .unwrap();

        let request = request.await.unwrap();
        assert!(request.contains("x-relay-token: shared-secret"));
        assert!(request.contains("authorization: bearer upstream-secret"));
        assert!(request.contains("x-relay-target: https://api.example"));
        assert!(request.contains("x-relay-path: /v1/chat/completions"));
    }
    #[test]
    fn relay_rewrite_keeps_explicit_port() {
        let egress = relay(ProxyKind::Vercel, "https://relay.vercel.app");
        let (_, headers) = relay_rewrite(&egress, "http://host.internal:8443/v1/messages").unwrap();
        assert_eq!(
            headers[0],
            ("x-relay-target", "http://host.internal:8443".to_string())
        );
        assert_eq!(headers[1], ("x-relay-path", "/v1/messages".to_string()));
    }
    #[test]
    fn forward_proxy_is_never_rewritten() {
        let egress = relay(ProxyKind::Forward, "http://127.0.0.1:9");
        assert!(relay_rewrite(&egress, "https://api.openai.com/v1/chat/completions").is_none());
    }
    #[test]
    fn unparseable_endpoint_is_not_rewritten() {
        let egress = relay(ProxyKind::Deno, "https://relay.deno.dev");
        assert!(relay_rewrite(&egress, "not a url").is_none());
    }
    #[test]
    fn unknown_kind_degrades_to_forward() {
        assert_eq!(ProxyKind::parse("netlify"), ProxyKind::Forward);
        assert_eq!(ProxyKind::parse(""), ProxyKind::Forward);
        assert_eq!(ProxyKind::parse("cloudflare"), ProxyKind::Cloudflare);
        assert!(ProxyKind::parse("deno").is_relay());
        assert!(!ProxyKind::parse("forward").is_relay());
    }
    #[test]
    fn split_sse_frame_is_carried_not_dropped() {
        let mut carry = String::new();
        let full = "data: {\"a\":1}\n\n";
        let (head, tail) = full.split_at(9);
        assert_eq!(drain_sse_data(head, &mut carry), Vec::<String>::new());
        assert_eq!(carry, head, "unterminated line stays buffered");
        assert_eq!(
            drain_sse_data(tail, &mut carry),
            vec!["{\"a\":1}".to_string()]
        );
        assert!(
            carry.is_empty(),
            "consumed lines are dropped from the buffer"
        );
    }
    #[test]
    fn data_prefix_accepts_with_and_without_space() {
        let mut carry = String::new();
        let got = drain_sse_data("data:{\"a\":1}\n\ndata: {\"b\":2}\n\n", &mut carry);
        assert_eq!(got, vec!["{\"a\":1}".to_string(), "{\"b\":2}".to_string()]);
    }
    #[test]
    fn multiple_frames_in_one_chunk_are_all_returned() {
        let mut carry = String::new();
        let got = drain_sse_data("data: one\n\ndata: two\n\n", &mut carry);
        assert_eq!(got, vec!["one".to_string(), "two".to_string()]);
    }
    #[test]
    fn trailing_unterminated_frame_flushes() {
        let mut carry = String::new();
        assert!(drain_sse_data("data: {\"z\":1}", &mut carry).is_empty());
        assert_eq!(flush_sse_data(&mut carry), Some("{\"z\":1}".to_string()));
        assert!(carry.is_empty());
        assert_eq!(
            flush_sse_data(&mut carry),
            None,
            "an empty buffer flushes nothing"
        );
    }
    #[test]
    fn openai_format() {
        let u = json!({"prompt_tokens_details": {"cached_tokens": 640}});
        assert_eq!(cached_tokens_from_usage(&u), 640);
    }
    #[test]
    fn deepseek_format() {
        let u = json!({"prompt_cache_hit_tokens": 512});
        assert_eq!(cached_tokens_from_usage(&u), 512);
    }
    #[test]
    fn anthropic_format() {
        let u = json!({"cache_read_input_tokens": 128});
        assert_eq!(cached_tokens_from_usage(&u), 128);
    }
    #[test]
    fn none_reported() {
        let u = json!({"prompt_tokens": 10});
        assert_eq!(cached_tokens_from_usage(&u), 0);
    }
    #[test]
    fn retryable_statuses_include_rate_limits() {
        for status in [408u16, 425, 429, 500, 502, 503, 504] {
            assert!(is_retryable(status), "{status} must fail over");
        }
        for status in [400u16, 401, 403, 404, 422] {
            assert!(!is_retryable(status), "{status} must surface");
        }
    }
    #[test]
    fn upstream_status_is_parsed_from_any_message_shape() {
        assert_eq!(upstream_status("HTTP 429: slow down"), Some(429));
        assert_eq!(
            upstream_status("Zed POST /x failed: HTTP 503: overloaded"),
            Some(503)
        );
        assert_eq!(upstream_status("cursor HTTP 400: bad model"), Some(400));
        assert_eq!(upstream_status("transport error: reset"), None);
        assert_eq!(upstream_status("HTTP: no digits"), None);
    }
}
