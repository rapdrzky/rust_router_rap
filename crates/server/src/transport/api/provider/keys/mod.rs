mod check;
mod create;
mod defaults;
mod read;
mod secret;
mod update;

use serde::Serialize;

pub use check::{check_api_key, keycheck_dashboard};
pub use create::{
    ApiKeyInput, BulkKeyAction, bulk_api_keys, create_api_key_handler, delete_api_key,
};
pub use defaults::{get_key_defaults, put_key_defaults, read_key_defaults};
pub use read::{KeyPaginationParams, key_usage_summary, list_api_keys};
pub use secret::{regenerate_api_key, reveal_api_key};
pub use update::{Clearable, update_api_key};
pub use update::{clearable_i64, clearable_string};

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ApiKeyRow {
    pub id: String,
    pub name: String,
    pub is_active: bool,
    pub created_at: String,
    pub daily_quota: Option<i64>,
    pub expires_at: Option<String>,
    pub token_limit: Option<i64>,
    pub rpm: Option<i64>,
    pub concurrency: Option<i64>,
    pub key_prefix: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct ApiKeyFull {
    #[serde(flatten)]
    pub key: ApiKeyRow,
    pub providers: Vec<String>,
    pub models: Vec<String>,
    pub secret_class: String,
    pub usage: KeyUsageSummary,
}
#[derive(Debug, Serialize, Default, Clone)]
pub struct KeyUsageSummary {
    pub requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cached_tokens: i64,
    pub last_used: Option<String>,
    pub failed: i64,
    pub avg_latency_ms: i64,
    pub last_client_ip: Option<String>,
    pub last_client_region: Option<String>,
}
