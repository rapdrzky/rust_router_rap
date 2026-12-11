use crate::infra::config_bundle;
use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};
use engine::SharedState;
use serde_json::{Value, json};
use std::collections::HashMap;

use super::{ExportInput, PAYLOAD_VERSION};
fn open_credential(ctx: &str, sealed: &str, warnings: &mut Vec<String>, who: &str) -> String {
    if sealed.is_empty() {
        return String::new();
    }
    match crypto::secrets::open_in(ctx, sealed) {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!(
                "{who}: stored credential is unreadable ({e}); exported without it"
            ));
            String::new()
        }
    }
}
async fn build_payload(pool: &SharedState) -> anyhow::Result<(Value, Vec<String>)> {
    let mut warnings: Vec<String> = Vec::new();
    let proxy_rows = sqlx::query_as::<_, (String, String, String, String, bool)>(
        "SELECT id, name, url, kind, is_active FROM proxies ORDER BY id",
    )
    .fetch_all(&**pool)
    .await?;
    let mut proxy_names: HashMap<String, String> = HashMap::new();
    let proxies: Vec<Value> = proxy_rows
        .into_iter()
        .map(|(id, name, url, kind, is_active)| {
            proxy_names.insert(id, name.clone());
            json!({ "name": name, "url": url, "kind": kind, "is_active": is_active })
        })
        .collect();
    let provider_rows = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            String,
            Option<String>,
            i64,
            bool,
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<String>,
            Option<String>,
        ),
    >(
        "SELECT id, name, type, api_key, base_url, priority_weight, is_active, system_prompt, \
                response_footer, rpm, timeout_secs, custom_headers, proxy_id FROM providers ORDER BY id",
    )
    .fetch_all(&**pool)
    .await?;
    let mut provider_names: HashMap<String, String> = HashMap::new();
    let mut providers: Vec<Value> = Vec::with_capacity(provider_rows.len());
    for (
        id,
        name,
        ptype,
        api_key,
        base_url,
        priority_weight,
        is_active,
        system_prompt,
        response_footer,
        rpm,
        timeout_secs,
        custom_headers,
        proxy_id,
    ) in provider_rows
    {
        provider_names.insert(id.clone(), name.clone());
        let api_key = open_credential(
            "providers.api_key",
            &api_key,
            &mut warnings,
            &format!("provider '{name}'"),
        );
        let headers: Vec<Value> = engine::upstream::parse_custom_headers(custom_headers.as_deref())
            .into_iter()
            .map(|(hname, value)| json!({ "name": hname, "value": value }))
            .collect();
        let key_rows = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT api_key, label FROM provider_api_keys WHERE provider_id = ? ORDER BY id",
        )
        .bind(&id)
        .fetch_all(&**pool)
        .await
        .unwrap_or_default();
        let api_keys: Vec<Value> = key_rows
            .into_iter()
            .map(|(sealed, label)| {
                let plain = open_credential(
                    "provider_api_keys.api_key",
                    &sealed,
                    &mut warnings,
                    &format!("provider '{name}' rotation key"),
                );
                json!({ "api_key": plain, "label": label })
            })
            .filter(|k| !k["api_key"].as_str().unwrap_or("").is_empty())
            .collect();
        let model_rows = sqlx::query_as::<
            _,
            (
                String,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
                bool,
            ),
        >(
            "SELECT model_id, display_name, alias, system_prompt, response_footer, clone_of, enabled \
             FROM provider_models WHERE provider_id = ? ORDER BY model_id",
        )
        .bind(&id)
        .fetch_all(&**pool)
        .await
        .unwrap_or_default();
        let models: Vec<Value> = model_rows
            .into_iter()
            .map(
                |(model_id, display_name, alias, prompt, footer, clone_of, enabled)| {
                    json!({
                        "model_id": model_id,
                        "display_name": display_name,
                        "alias": alias,
                        "system_prompt": prompt,
                        "response_footer": footer,
                        "clone_of": clone_of,
                        "enabled": enabled,
                    })
                },
            )
            .collect();
        providers.push(json!({
            "name": name,
            "provider_type": ptype,
            "api_key": api_key,
            "base_url": base_url,
            "priority_weight": priority_weight,
            "is_active": is_active,
            "system_prompt": system_prompt,
            "response_footer": response_footer,
            "rpm": rpm,
            "timeout_secs": timeout_secs,
            "custom_headers": headers,
            "proxy": proxy_id.and_then(|p| proxy_names.get(&p).cloned()),
            "models": models,
            "api_keys": api_keys,
        }));
    }
    let key_rows = sqlx::query_as::<
        _,
        (
            String,
            String,
            bool,
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
        ),
    >(
        "SELECT id, name, is_active, daily_quota, expires_at, token_limit, rpm, concurrency \
                FROM api_keys ORDER BY id",
    )
    .fetch_all(&**pool)
    .await?;
    let mut api_keys: Vec<Value> = Vec::with_capacity(key_rows.len());
    for (id, name, is_active, daily_quota, expires_at, token_limit, rpm, concurrency) in key_rows {
        let scope_ids: Vec<String> = sqlx::query_as::<_, (String,)>(
            "SELECT provider_id FROM api_key_providers WHERE key_id = ?",
        )
        .bind(&id)
        .fetch_all(&**pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(pid,)| pid)
        .collect();
        let scope: Vec<String> = scope_ids
            .iter()
            .filter_map(|pid| provider_names.get(pid).cloned())
            .collect();
        let dangling = scope_ids.len() - scope.len();
        if dangling > 0 {
            warnings.push(format!(
                "secret key '{name}': its provider scope references {dangling} provider(s) that no longer exist; \
                 this key will not be importable as-is"
            ));
        }
        let models: Vec<String> =
            sqlx::query_as::<_, (String,)>("SELECT model_id FROM api_key_models WHERE key_id = ?")
                .bind(&id)
                .fetch_all(&**pool)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|(m,)| m)
                .collect();
        let override_rows = sqlx::query_as::<
            _,
            (
                String,
                String,
                Option<String>,
                Option<String>,
                Option<String>,
            ),
        >(
            "SELECT provider_id, model_id, alias, system_prompt, response_footer              FROM api_key_catalog_overrides WHERE key_id = ? ORDER BY provider_id, model_id",
        )
        .bind(&id)
        .fetch_all(&**pool)
        .await
        .unwrap_or_default();
        let catalog_overrides: Vec<Value> = override_rows
            .into_iter()
            .filter_map(|(pid, mid, alias, prompt, footer)| {
                let provider = provider_names.get(&pid)?.clone();
                Some(json!({
                    "provider": provider,
                    "model_id": mid,
                    "alias": alias,
                    "system_prompt": prompt,
                    "response_footer": footer,
                }))
            })
            .collect();
        api_keys.push(json!({
            "name": name,
            "is_active": is_active,
            "daily_quota": daily_quota,
            "expires_at": expires_at,
            "token_limit": token_limit,
            "rpm": rpm,
            "concurrency": concurrency,
            "providers": scope,
            "scope_incomplete": dangling > 0,
            "models": models,
            "catalog_overrides": catalog_overrides,
        }));
    }
    let global_footer: Option<String> = sqlx::query_scalar::<_, String>(
        "SELECT value FROM gateway_settings WHERE key = 'response_footer'",
    )
    .fetch_optional(&**pool)
    .await?;
    let settings_rows = sqlx::query_as::<_, (String, String)>(
        "SELECT key, value FROM gateway_settings          WHERE key != 'response_footer' AND key != 'sync_token' AND key != 'bansos_public_key_id'            AND key NOT LIKE 'oauth_client_secret.%' ORDER BY key",
    )
    .fetch_all(&**pool)
    .await
    .unwrap_or_default();
    let gateway_settings: Vec<Value> = settings_rows
        .into_iter()
        .map(|(key, value)| json!({ "key": key, "value": value }))
        .collect();
    let prompt_rows = sqlx::query_as::<_, (String, String, bool)>(
        "SELECT name, content, enabled FROM prompt_library ORDER BY id",
    )
    .fetch_all(&**pool)
    .await
    .unwrap_or_default();
    let prompt_library: Vec<Value> = prompt_rows
        .into_iter()
        .map(|(name, content, enabled)| {
            json!({ "name": name, "content": content, "enabled": enabled })
        })
        .collect();
    let oauth_rows = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            bool,
            Option<String>,
        ),
    >(
        "SELECT id, provider, name, email, project_id, access_token, refresh_token, id_token,                 expires_at, is_active, response_footer FROM oauth_connections ORDER BY id",
    )
    .fetch_all(&**pool)
    .await
    .unwrap_or_default();
    let mut oauth_connections: Vec<Value> = Vec::new();
    for (
        cid,
        provider,
        name,
        email,
        project_id,
        access_token,
        refresh_token,
        id_token,
        expires_at,
        is_active,
        response_footer,
    ) in oauth_rows
    {
        let access = open_credential(
            "oauth_connections.access_token",
            &access_token,
            &mut warnings,
            &format!("OAuth connection '{name}'"),
        );
        if access.is_empty() {
            continue;
        }
        let refresh = refresh_token
            .map(|v| open_credential("oauth_connections.refresh_token", &v, &mut warnings, &name))
            .filter(|v| !v.is_empty());
        let id_tok = id_token
            .map(|v| open_credential("oauth_connections.id_token", &v, &mut warnings, &name))
            .filter(|v| !v.is_empty());
        let model_rows = sqlx::query_as::<
            _,
            (String, Option<String>, Option<String>, Option<String>, bool, Option<String>, Option<String>),
        >(
            "SELECT model_id, display_name, alias, system_prompt, enabled, response_footer, modality              FROM oauth_models WHERE connection_id = ? ORDER BY model_id",
        )
        .bind(&cid)
        .fetch_all(&**pool)
        .await
        .unwrap_or_default();
        let models: Vec<Value> = model_rows
            .into_iter()
            .map(
                |(model_id, display_name, alias, prompt, enabled, footer, modality)| {
                    json!({
                        "model_id": model_id,
                        "display_name": display_name,
                        "alias": alias,
                        "system_prompt": prompt,
                        "enabled": enabled,
                        "response_footer": footer,
                        "modality": modality,
                    })
                },
            )
            .collect();
        oauth_connections.push(json!({
            "provider": provider,
            "name": name,
            "email": email,
            "project_id": project_id,
            "access_token": access,
            "refresh_token": refresh,
            "id_token": id_tok,
            "expires_at": expires_at,
            "is_active": is_active,
            "response_footer": response_footer,
            "models": models,
        }));
    }
    let payload = json!({
        "version": PAYLOAD_VERSION,
        "exported_at": engine::domain::time::now_wib(),
        "app_version": env!("CARGO_PKG_VERSION"),
        "note": "Secret keys are not recoverable (only their hash is stored); imported keys keep their policy and are re-issued a new secret. OAuth tokens are included in this encrypted bundle and re-sealed on import.",
        "providers": providers,
        "proxies": proxies,
        "api_keys": api_keys,
        "response_footer": global_footer,
        "gateway_settings": gateway_settings,
        "prompt_library": prompt_library,
        "oauth_connections": oauth_connections,
    });
    Ok((payload, warnings))
}
pub async fn config_export(
    State(state): State<providers::proxy::AppState>,
    Json(input): Json<ExportInput>,
) -> impl IntoResponse {
    let (payload, warnings) = match build_payload(&state.pool).await {
        Ok(v) => v,
        Err(e) => return crate::transport::api::internal_error("config export", e),
    };
    let summary = json!({
        "providers": payload["providers"].as_array().map(|a| a.len()).unwrap_or(0),
        "proxies": payload["proxies"].as_array().map(|a| a.len()).unwrap_or(0),
        "api_keys": payload["api_keys"].as_array().map(|a| a.len()).unwrap_or(0),
    });
    match config_bundle::seal_bundle(&input.password, &payload, warnings.clone()) {
        Ok(bundle) => {
            store::logs::audit(
                store::logs::SecurityEvent::new(
                    store::logs::SEV_NOTICE,
                    store::logs::CAT_CONFIG,
                    "config_exported",
                    store::logs::OUT_ALLOW,
                    "Exported the gateway configuration bundle",
                )
                .detail("summary", summary.clone()),
            );
            (
                StatusCode::OK,
                Json(json!({ "bundle": bundle, "warnings": warnings, "summary": summary })),
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            engine::errors::body("config_export_failed", e.to_string()),
        )
            .into_response(),
    }
}
