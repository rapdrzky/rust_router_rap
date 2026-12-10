mod export;
mod import;
mod limits;

use serde::Deserialize;

pub const CONFIG_BODY_LIMIT_BYTES: usize = 32 * 1024 * 1024;
pub const PAYLOAD_VERSION: u64 = 1;
#[derive(Debug, Deserialize)]
pub struct ExportInput {
    pub password: String,
}
#[derive(Debug, Deserialize)]
pub struct ImportInput {
    pub password: String,
    pub bundle: String,
}

pub use export::config_export;
pub use import::config_import;
pub use limits::{LimitUpdate, list_limits, update_limit};
