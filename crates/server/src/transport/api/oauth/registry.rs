use engine::SharedState;
pub(super) fn host_from(headers: &axum::http::HeaderMap) -> String {
    headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost")
        .to_string()
}
pub(super) struct OAuthProvider {
    pub(super) id: &'static str,
    pub(super) name: &'static str,
    pub(super) flow: Flow,
    pub(super) client_id: &'static str,
    pub(super) client_secret: Option<&'static str>,
    pub(super) authorize_url: &'static str,
    pub(super) token_url: &'static str,
    pub(super) scopes: &'static [&'static str],
    pub(super) extra_params: &'static [(&'static str, &'static str)],
    pub(super) models: &'static [(&'static str, &'static str)],
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Flow {
    AuthorizationCodePkce,
}
pub(super) const ANTIGRAVITY_CLIENT_ID: &str =
    "1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com";
const ANTIGRAVITY_MODELS: &[(&str, &str)] = &[
    ("gemini-4-argon-high", "Gemini 4 Argon (High)"),
    ("gemini-4-argon-medium", "Gemini 4 Argon (Medium)"),
    ("gemini-4-argon-low", "Gemini 4 Argon (Low)"),
    ("gemini-3.8-flash-high", "Gemini 3.8 Flash (High)"),
    ("gemini-3.8-flash-medium", "Gemini 3.8 Flash (Medium)"),
    ("gemini-3.8-flash-low", "Gemini 3.8 Flash (Low)"),
    ("gemini-3.8-flash", "Gemini 3.8 Flash"),
    ("gemini-3.7-flash-high", "Gemini 3.7 Flash (High)"),
    ("gemini-3.7-flash-medium", "Gemini 3.7 Flash (Medium)"),
    ("gemini-3.7-flash-low", "Gemini 3.7 Flash (Low)"),
    ("gemini-3.6-flash-high", "Gemini 3.6 Flash (High)"),
    ("gemini-3.6-flash-medium", "Gemini 3.6 Flash (Medium)"),
    ("gemini-3.6-flash-low", "Gemini 3.6 Flash (Low)"),
    ("gemini-pro-agent", "Gemini 3.1 Pro (High)"),
    ("gemini-3.1-pro-low", "Gemini 3.1 Pro (Low)"),
    ("claude-sonnet-5-5-high", "Claude Sonnet 5.5 (High)"),
    ("claude-sonnet-5-5-medium", "Claude Sonnet 5.5 (Medium)"),
    ("claude-sonnet-5-5-low", "Claude Sonnet 5.5 (Low)"),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5 (Thinking)"),
    ("claude-opus-5-5-high", "Claude Opus 5.5 (High)"),
    ("claude-opus-5-5-medium", "Claude Opus 5.5 (Medium)"),
    ("claude-opus-5-5-low", "Claude Opus 5.5 (Low)"),
    ("claude-opus-5-5", "Claude Opus 5.5 (Thinking)"),
    ("claude-sonnet-4-6", "Claude Sonnet 4.6 (Thinking)"),
    ("claude-opus-4-6-thinking", "Claude Opus 4.6 (Thinking)"),
    ("gpt-oss-120b-medium", "GPT-OSS 120B (Medium)"),
];
pub(super) const CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const CODEX_MODELS: &[(&str, &str)] = &[
    ("gpt-6.1-sol", "GPT 6.1 Sol"),
    ("gpt-6-astra", "GPT 6.0 Astra"),
    ("gpt-6-astra[1m]", "GPT 6.0 Astra (extended context)"),
    ("gpt-6-sol", "GPT 6.0 Sol"),
    ("gpt-6-sol[1m]", "GPT 6.0 Sol (extended context)"),
    ("gpt-6-luna", "GPT 6.0 Luna"),
    ("gpt-6-luna[1m]", "GPT 6.0 Luna (extended context)"),
    ("gpt-5.6-sol", "GPT 5.6 Sol"),
    ("gpt-5.6-sol[1m]", "GPT 5.6 Sol (extended context)"),
    ("gpt-5.6-terra", "GPT 5.6 Terra"),
    ("gpt-5.6-terra[1m]", "GPT 5.6 Terra (extended context)"),
    ("gpt-5.6-luna", "GPT 5.6 Luna"),
    ("gpt-5.6-luna[1m]", "GPT 5.6 Luna (extended context)"),
    ("gpt-daybreak-blue-latest", "GPT Daybreak Blue"),
    ("gpt-reserve", "GPT Reserve"),
    ("codex-auto-review", "Codex Auto Review"),
];
pub(super) fn provider_registry(id: &str) -> Option<OAuthProvider> {
    match id {
        "antigravity" => Some(OAuthProvider {
            id: "antigravity",
            name: "Antigravity",
            flow: Flow::AuthorizationCodePkce,
            client_id: ANTIGRAVITY_CLIENT_ID,
            client_secret: None,
            authorize_url: "https://accounts.google.com/o/oauth2/v2/auth",
            token_url: "https://oauth2.googleapis.com/token",
            scopes: &[
                "https://www.googleapis.com/auth/cloud-platform",
                "https://www.googleapis.com/auth/userinfo.email",
                "https://www.googleapis.com/auth/userinfo.profile",
                "https://www.googleapis.com/auth/cclog",
                "https://www.googleapis.com/auth/experimentsandconfigs",
            ],
            extra_params: &[("access_type", "offline"), ("prompt", "consent")],
            models: ANTIGRAVITY_MODELS,
        }),
        "codex" => Some(OAuthProvider {
            id: "codex",
            name: "OpenAI Codex",
            flow: Flow::AuthorizationCodePkce,
            client_id: CODEX_CLIENT_ID,
            client_secret: None,
            authorize_url: "https://auth.openai.com/oauth/authorize",
            token_url: "https://auth.openai.com/oauth/token",
            scopes: &["openid profile email offline_access"],
            extra_params: &[
                ("id_token_add_organizations", "true"),
                ("codex_cli_simplified_flow", "true"),
                ("originator", "codex_cli_rs"),
            ],
            models: CODEX_MODELS,
        }),
        _ => None,
    }
}
pub(super) async fn client_secret_for(pool: &SharedState, p: &OAuthProvider) -> Option<String> {
    let key = format!("oauth_client_secret.{}", p.id);
    if let Ok(Some(row)) =
        sqlx::query_scalar::<_, String>("SELECT value FROM gateway_settings WHERE key = ?")
            .bind(&key)
            .fetch_optional(&**pool)
            .await
        && let Ok(s) = crypto::secrets::open_in(&key, &row)
    {
        let t = s.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if p.id == "antigravity" {
        return std::env::var("RAPROUTER_OAUTH_CLIENT_SECRET_ANTIGRAVITY")
            .ok()
            .filter(|v| !v.is_empty());
    }
    p.client_secret.map(str::to_string)
}
