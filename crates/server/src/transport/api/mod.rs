mod config;
pub mod gateway;
pub mod notifications;
pub mod oauth;
pub mod playground;
pub mod provider;
pub mod public_site;
pub mod sync;
pub mod system;

pub use engine::errors;
pub use gateway::audit::{AuditParams, list_audit};
pub use gateway::relay::{deploy_relay, relay_code_handler};
pub use gateway::session::{
    dashboard_login, dashboard_logout, dashboard_session, dashboard_user_session, session_me,
};
pub use gateway::storage::{prune_usage, purge_cache, storage_stats};
pub use gateway::usage::{list_usages, stream_public_usages, stream_usages};
pub use gateway::validation;
pub use provider::keys;
pub use provider::keys::keycheck_dashboard;
pub use sync::sync_change_mw;
pub use system::stats::{get_breakdown, get_provider_health, get_stats};

/// True when the request declares a JSON body. The self-proving auth
/// endpoints parse JSON without an extractor, so a cross-site `text/plain`
/// form could otherwise submit a JSON body that the browser treats as simple.
pub fn is_json_request(req: &axum::extract::Request) -> bool {
    req.headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
        .unwrap_or(false)
}

pub use gateway::estimate::estimate;
pub use provider::Clearable;
pub use provider::keys::{
    ApiKeyInput, BansosPublicInput, BulkKeyAction, KeyPaginationParams, bulk_api_keys,
    check_api_key, create_api_key_handler, delete_api_key, get_key_defaults, key_usage,
    key_usage_summary, list_api_keys, put_key_defaults, regenerate_api_key, reveal_api_key,
    set_bansos_public, update_api_key,
};
pub use provider::models::{
    BulkModelAction, bulk_provider_models, fetch_provider_models, list_provider_models,
    preflight_list_models, preflight_test_model, test_provider_model,
};
pub use provider::providers::{
    ProviderInput, ProviderUpdate, RotationKeyInput, add_provider_key, clear_provider_primary_key,
    create_provider_handler, delete_provider, delete_provider_key, export_providers,
    import_providers, list_providers, provider_breaker_status, resolved_type, update_provider,
    update_provider_key, update_provider_primary_key,
};
pub use provider::proxies::{
    ProxyUpdate, assign_providers, bulk_add_proxies, bulk_append_proxy, bulk_delete_proxies,
    create_proxy, create_proxy_row, delete_proxy, list_proxies, test_proxy, update_proxy,
    validate_proxy_kind, validate_proxy_url, validate_relay_url,
};
pub use provider::research::playground_research;
pub use system::user::{
    get_user_catalog, get_user_usage, stream_user_usages, update_user_provider_model,
};

pub use config::backups::*;
pub use config::catalog::*;
pub use config::footer::*;
pub use config::prices::{
    PriceDeleteQuery, PriceImportRequest, PriceImportRow, PriceInput, PriceQuery, delete_price,
    import_apply, import_preview, list_prices, put_price,
};
pub use config::prompt_library::*;
pub use config::settings::{
    CONFIG_BODY_LIMIT_BYTES, ExportInput, ImportInput, LimitUpdate, config_export, config_import,
    list_limits, update_limit,
};
pub use gateway::usage::get_active;
pub use oauth::*;
pub use playground::*;
pub use sync::*;
pub use system::stats::*;

use providers::proxy::AppState;

pub fn internal_error(context: &str, e: impl std::fmt::Display) -> axum::response::Response {
    use axum::response::IntoResponse;
    tracing::error!("{context}: {e}");
    errors::ApiError::internal("internal error").into_response()
}

pub async fn refresh_routing(state: &AppState, op: &str) {
    if let Err(e) = state.engine.refresh_cache().await {
        tracing::warn!("routing cache refresh failed after {op}: {e}");
    }
}
