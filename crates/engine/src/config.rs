#[derive(Debug, Clone)]
pub struct ProviderConfig {
    pub id: String,
    pub name: String,
    pub provider_type: String,
    pub api_key: String,
    pub api_keys: Vec<String>,
    pub base_url: Option<String>,
    pub priority_weight: i64,
    pub proxy_id: Option<String>,
    pub proxy_pool_id: Option<String>,
    pub system_prompt: Option<String>,
    pub response_footer: Option<String>,
    pub rpm: Option<i64>,
    pub timeout_secs: Option<i64>,
    pub custom_headers: Vec<(String, String)>,
}
