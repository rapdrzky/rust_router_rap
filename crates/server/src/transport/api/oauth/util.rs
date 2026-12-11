use base64::Engine;
use engine::SharedState;
pub(super) fn redirect_base(host: &str, secure: bool) -> String {
    std::env::var("RAPROUTER_OAUTH_BASE_URL").unwrap_or_else(|_| {
        let scheme = if secure { "https" } else { "http" };
        format!("{scheme}://{host}")
    })
}
pub(super) fn b64url_no_pad(data: &[u8]) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    URL_SAFE_NO_PAD.encode(data)
}
pub(super) fn sha256(data: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().into()
}
pub(super) fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    use rand::RngCore;
    rand::rng().fill_bytes(&mut buf);
    hex::encode(&buf)
}
pub(super) fn pkce_pair() -> (String, String) {
    let verifier = random_hex(32);
    let challenge = b64url_no_pad(&sha256(verifier.as_bytes()));
    (verifier, challenge)
}
pub(super) fn expires_utc(expires_in: i64) -> String {
    use chrono::{Duration, Utc};
    (Utc::now() + Duration::seconds(expires_in))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}
pub(super) fn now_utc() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}
pub(super) async fn oauth_test_probe(
    engine: &providers::router::RoutingEngine,
    pool: &SharedState,
    provider_id: String,
    model: String,
) -> Result<u64, String> {
    let cfg = engine
        .get_all_providers()
        .await
        .into_iter()
        .find(|p| p.id == provider_id)
        .ok_or_else(|| "provider not loaded".to_string())?;
    let Some(connection_id) = engine::domain::ids::oauth_connection_id(&provider_id) else {
        return Err("provider is not an oauth pseudo-provider".to_string());
    };
    let sealed_access: Option<String> =
        sqlx::query_scalar("SELECT access_token FROM oauth_connections WHERE id = ?")
            .bind(connection_id)
            .fetch_optional(&**pool)
            .await
            .map_err(|e| format!("token lookup failed: {e}"))?;
    let Some(sealed_access) = sealed_access else {
        return Err("Connected account has no access token".to_string());
    };
    let token = crypto::secrets::open_in("oauth_connections.access_token", &sealed_access)
        .map_err(|e| format!("unseal access token: {e}"))?;
    if token.is_empty() {
        return Err("Connected account has no access token".to_string());
    }
    let req = engine::domain::types::ChatCompletionRequest {
        model,
        messages: vec![engine::domain::types::Message {
            role: "user".to_string(),
            content: serde_json::Value::String("ping".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let ctx = providers::providers::UpstreamCtx::default();
    let start = std::time::Instant::now();
    let res = match cfg.provider_type.as_str() {
        "antigravity" => {
            providers::providers::antigravity::chat_completion(
                &req,
                &token,
                cfg.base_url.as_deref(),
                None,
                &ctx,
            )
            .await
        }
        "codex" => {
            providers::providers::codex::chat_completion(
                &req,
                &token,
                cfg.base_url.as_deref(),
                None,
                &ctx,
            )
            .await
        }
        _ => {
            providers::providers::openai_generic::chat_completion_with_headers(
                &req,
                &token,
                cfg.base_url.as_deref(),
                &[],
                None,
                &ctx,
            )
            .await
        }
    };
    res.map(|_| start.elapsed().as_millis() as u64)
        .map_err(|e| e.to_string())
}
