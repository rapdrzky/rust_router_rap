use crate::infra::config_bundle;
use crate::transport::api::refresh_routing;
use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};
use engine::SharedState;
use serde_json::{Value, json};
use std::collections::HashMap;

use super::{ImportInput, PAYLOAD_VERSION};
#[derive(Default)]
struct Counts {
    created: i64,
    updated: i64,
}
impl Counts {
    fn json(&self) -> Value {
        json!({ "created": self.created, "updated": self.updated })
    }
}
async fn upsert_proxies(
    tx: &mut sqlx::SqliteConnection,
    entries: &[Value],
    failures: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> anyhow::Result<(Counts, HashMap<String, String>)> {
    let mut counts = Counts::default();
    let mut ids: HashMap<String, String> = HashMap::new();
    for e in entries {
        let name = e["name"].as_str().unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        let kind = match super::super::proxies::validate_proxy_kind(e["kind"].as_str()) {
            Ok(k) => k,
            Err(err) => {
                failures.push(format!("proxy '{name}': {err}"));
                continue;
            }
        };
        if kind != "forward" && e["relay_token"].as_str().unwrap_or("").trim().is_empty() {
            warnings.push(format!(
                "proxy '{name}': relay shared token is not included in config exports; set it again after import"
            ));
        }
        let url = e["url"].as_str().unwrap_or("");
        let url = if kind == "forward" {
            super::super::proxies::validate_proxy_url(url)
        } else {
            super::super::proxies::validate_relay_url(url)
        };
        let url = match url {
            Ok(u) => u,
            Err(err) => {
                failures.push(format!("proxy '{name}': {err}"));
                continue;
            }
        };
        let relay_token_sealed: Option<String> = if kind == "forward" {
            None
        } else {
            let raw = e["relay_token"].as_str().unwrap_or("").trim().to_string();
            if raw.is_empty() {
                warnings.push(format!(
                    "proxy '{name}': relay shared token is not included in config exports; set it again after import"
                ));
                None
            } else {
                match crypto::secrets::seal_in("proxies.relay_token_sealed", &raw) {
                    Ok(sealed) => Some(sealed),
                    Err(_) => {
                        failures.push(format!(
                            "proxy '{name}': relay shared token could not be encrypted"
                        ));
                        continue;
                    }
                }
            }
        };
        let is_active = e["is_active"].as_bool().unwrap_or(true);
        let existing: Option<String> = sqlx::query_scalar("SELECT id FROM proxies WHERE name = ?")
            .bind(name)
            .fetch_optional(&mut *tx)
            .await?;
        let id = match existing {
            Some(id) => {
                if relay_token_sealed.is_some() {
                    sqlx::query(
                        "UPDATE proxies SET url = ?, kind = ?, is_active = ?, relay_token_sealed = ? WHERE id = ?",
                    )
                    .bind(&url)
                    .bind(kind)
                    .bind(is_active)
                    .bind(&relay_token_sealed)
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
                } else {
                    sqlx::query("UPDATE proxies SET url = ?, kind = ?, is_active = ? WHERE id = ?")
                        .bind(&url)
                        .bind(kind)
                        .bind(is_active)
                        .bind(&id)
                        .execute(&mut *tx)
                        .await?;
                }
                counts.updated += 1;
                id
            }
            None => {
                let id = sqlx::query_scalar::<_, String>(
                    "INSERT INTO proxies (id, name, url, kind, is_active, created_at, relay_token_sealed) VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
                )
                .bind(engine::domain::ids::new_id())
                .bind(name)
                .bind(&url)
                .bind(kind)
                .bind(is_active)
                .bind(engine::domain::time::now_wib())
                .bind(&relay_token_sealed)
                .fetch_one(&mut *tx)
                .await?;
                counts.created += 1;
                id
            }
        };
        ids.insert(name.to_string(), id);
    }
    Ok((counts, ids))
}
async fn upsert_provider(
    tx: &mut sqlx::SqliteConnection,
    e: &Value,
    proxy_ids: &HashMap<String, String>,
    warnings: &mut Vec<String>,
) -> anyhow::Result<(String, bool)> {
    let name = e["name"].as_str().unwrap_or("").trim().to_string();
    if name.is_empty() {
        anyhow::bail!("provider entry is missing a name");
    }
    let api_key = e["api_key"].as_str().unwrap_or("");
    let base_url = match e["base_url"].as_str() {
        Some(u) if !u.trim().is_empty() => Some(
            engine::upstream::validate_and_canonicalize_base_url(u)
                .map_err(|err| anyhow::anyhow!("provider '{name}': {err}"))?,
        ),
        _ => None,
    };
    let ptype = super::super::providers::resolved_type(
        e["provider_type"].as_str().unwrap_or("auto"),
        api_key,
        e["base_url"].as_str(),
    );
    let sealed_key = crypto::secrets::seal_in("providers.api_key", api_key)
        .map_err(|err| anyhow::anyhow!("provider '{name}': seal failed ({err})"))?;
    let headers = match e["custom_headers"].as_array() {
        Some(arr) => {
            let pairs: Vec<engine::upstream::HeaderPair> = arr
                .iter()
                .filter_map(|h| {
                    Some(engine::upstream::HeaderPair {
                        name: h["name"].as_str()?.to_string(),
                        value: h["value"].as_str().unwrap_or("").to_string(),
                    })
                })
                .collect();
            let clean = engine::upstream::validate_custom_headers(&pairs)
                .map_err(|err| anyhow::anyhow!("provider '{name}': {err}"))?;
            engine::upstream::serialize_custom_headers(&clean)
        }
        None => None,
    };
    let prompt = e["system_prompt"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let footer = e["response_footer"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let proxy_id = match e["proxy"].as_str() {
        Some(p) if !p.trim().is_empty() => match proxy_ids.get(p) {
            Some(id) => Some(id.clone()),
            None => {
                anyhow::bail!("provider '{name}': references unknown proxy '{p}'");
            }
        },
        _ => None,
    };
    let existing: Option<String> = sqlx::query_scalar("SELECT id FROM providers WHERE name = ?")
        .bind(&name)
        .fetch_optional(&mut *tx)
        .await?;
    let (id, created) = match existing {
        Some(id) => {
            sqlx::query(
                "UPDATE providers SET type = ?, api_key = ?, base_url = ?, priority_weight = ?, \
                 is_active = ?, system_prompt = ?, response_footer = ?, rpm = ?, timeout_secs = ?, custom_headers = ?, proxy_id = ? \
                 WHERE id = ?",
            )
            .bind(&ptype)
            .bind(&sealed_key)
            .bind(&base_url)
            .bind(e["priority_weight"].as_i64().unwrap_or(1))
            .bind(e["is_active"].as_bool().unwrap_or(true))
            .bind(prompt)
            .bind(footer)
            .bind(e["rpm"].as_i64())
            .bind(e["timeout_secs"].as_i64())
            .bind(&headers)
            .bind(&proxy_id)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
            (id, false)
        }
        None => {
            let id = sqlx::query_scalar::<_, String>(
                "INSERT INTO providers (id, name, type, api_key, base_url, priority_weight, is_active, \
                 created_at, system_prompt, response_footer, rpm, timeout_secs, custom_headers, proxy_id) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
            )
            .bind(engine::domain::ids::new_id())
            .bind(&name)
            .bind(&ptype)
            .bind(&sealed_key)
            .bind(&base_url)
            .bind(e["priority_weight"].as_i64().unwrap_or(1))
            .bind(e["is_active"].as_bool().unwrap_or(true))
            .bind(engine::domain::time::now_wib())
            .bind(prompt)
            .bind(footer)
            .bind(e["rpm"].as_i64())
            .bind(e["timeout_secs"].as_i64())
            .bind(&headers)
            .bind(proxy_id)
            .fetch_one(&mut *tx)
            .await?;
            (id, true)
        }
    };
    if let Some(models) = e["models"].as_array() {
        sqlx::query("DELETE FROM provider_models WHERE provider_id = ?")
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        for m in models {
            let Some(model_id) = m["model_id"].as_str().filter(|s| !s.trim().is_empty()) else {
                continue;
            };
            sqlx::query(
                "INSERT INTO provider_models (id, provider_id, model_id, display_name, alias, system_prompt, response_footer, clone_of, enabled) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(provider_id, model_id) DO UPDATE SET \
                 display_name = excluded.display_name, alias = excluded.alias, \
                 system_prompt = excluded.system_prompt, response_footer = excluded.response_footer, \
                 clone_of = excluded.clone_of, enabled = excluded.enabled",
            )
            .bind(engine::domain::ids::new_id())
            .bind(&id)
            .bind(model_id)
            .bind(m["display_name"].as_str())
            .bind(m["alias"].as_str().filter(|s| !s.trim().is_empty()))
            .bind(m["system_prompt"].as_str().filter(|s| !s.trim().is_empty()))
            .bind(m["response_footer"].as_str().filter(|s| !s.trim().is_empty()))
            .bind(m["clone_of"].as_str().filter(|s| !s.trim().is_empty()))
            .bind(m["enabled"].as_bool().unwrap_or(true))
            .execute(&mut *tx)
            .await?;
        }
    }
    if let Some(keys) = e["api_keys"].as_array() {
        sqlx::query("DELETE FROM provider_api_keys WHERE provider_id = ?")
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        for k in keys {
            let Some(plain) = k["api_key"].as_str().filter(|s| !s.trim().is_empty()) else {
                warnings.push(format!(
                    "provider '{name}': a rotation key was empty and was skipped"
                ));
                continue;
            };
            let sealed =
                crypto::secrets::seal_in("provider_api_keys.api_key", plain).map_err(|err| {
                    anyhow::anyhow!("provider '{name}': rotation key seal failed ({err})")
                })?;
            let label = k["label"].as_str().map(str::trim).filter(|s| !s.is_empty());
            sqlx::query("INSERT OR IGNORE INTO provider_api_keys (id, provider_id, api_key, label) VALUES (?, ?, ?, ?)")
                .bind(engine::domain::ids::new_id())
                .bind(&id)
                .bind(&sealed)
                .bind(label)
                .execute(&mut *tx)
                .await?;
        }
    }
    Ok((id, created))
}
async fn import_api_keys(
    pool: &SharedState,
    entries: &[Value],
    provider_ids: &HashMap<String, String>,
    failures: &mut Vec<String>,
) -> anyhow::Result<(i64, i64, Vec<Value>)> {
    let mut created = 0i64;
    let mut updated = 0i64;
    let mut issued: Vec<Value> = Vec::new();
    for e in entries {
        let name = e["name"].as_str().unwrap_or("").trim().to_string();
        if name.is_empty() {
            continue;
        }
        if e["scope_incomplete"].as_bool().unwrap_or(false) {
            failures.push(format!(
                "secret key '{name}': the export could not resolve every provider in its scope; \
                 not imported rather than importing it with a wider (or empty) scope"
            ));
            continue;
        }
        if !e["providers"].is_array() || !e["models"].is_array() {
            failures.push(format!(
                "secret key '{name}': the entry has no provider/model scope; not imported \
                 rather than importing it with unrestricted access"
            ));
            continue;
        }
        let scope_names: Vec<&str> = e["providers"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let mut scope_ids: Vec<String> = Vec::with_capacity(scope_names.len());
        let mut unresolved: Vec<&str> = Vec::new();
        for pname in &scope_names {
            match provider_ids.get(*pname) {
                Some(id) => scope_ids.push(id.clone()),
                None => unresolved.push(pname),
            }
        }
        if !unresolved.is_empty() {
            failures.push(format!(
                "secret key '{name}': references unknown provider(s) {}, not imported",
                unresolved.join(", ")
            ));
            continue;
        }
        let models: Vec<String> = e["models"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let existing: Option<i64> = sqlx::query_scalar("SELECT id FROM api_keys WHERE name = ?")
            .bind(&name)
            .fetch_optional(&**pool)
            .await?;
        match existing {
            Some(id) => {
                let expires_at = match e["expires_at"].as_str() {
                    Some(v) => match engine::auth::validate_expires_at(v) {
                        Ok(v) => Some(v),
                        Err(err) => {
                            failures.push(format!("secret key '{name}': {err}"));
                            continue;
                        }
                    },
                    None => None,
                };
                let mut tx = store::db::begin_write(pool).await?;
                sqlx::query(
                    "UPDATE api_keys SET is_active = ?, daily_quota = ?, expires_at = ?, token_limit = ?, \
                     rpm = ?, concurrency = ? WHERE id = ?",
                )
                .bind(e["is_active"].as_bool().unwrap_or(true))
                .bind(e["daily_quota"].as_i64())
                .bind(&expires_at)
                .bind(e["token_limit"].as_i64())
                .bind(e["rpm"].as_i64())
                .bind(e["concurrency"].as_i64())
                .bind(id)
                .execute(&mut *tx)
                .await?;
                sqlx::query("DELETE FROM api_key_providers WHERE key_id = ?")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("DELETE FROM api_key_models WHERE key_id = ?")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                for pid in &scope_ids {
                    sqlx::query("INSERT OR IGNORE INTO api_key_providers (key_id, provider_id) VALUES (?, ?)")
                        .bind(id)
                        .bind(pid)
                        .execute(&mut *tx)
                        .await?;
                }
                for m in &models {
                    sqlx::query(
                        "INSERT OR IGNORE INTO api_key_models (key_id, model_id) VALUES (?, ?)",
                    )
                    .bind(id)
                    .bind(m)
                    .execute(&mut *tx)
                    .await?;
                }
                tx.commit().await?;
                updated += 1;
            }
            None => {
                let new_key = match e["expires_at"].as_str() {
                    Some(v) => match engine::auth::validate_expires_at(v) {
                        Ok(v) => Some(v),
                        Err(err) => {
                            failures.push(format!("secret key '{name}': {err}"));
                            continue;
                        }
                    },
                    None => None,
                };
                match engine::auth::create_api_key(
                    pool,
                    engine::auth::NewApiKey {
                        name: &name,
                        class: "live",
                        daily_quota: e["daily_quota"].as_i64(),
                        expires_at: new_key,
                        token_limit: e["token_limit"].as_i64(),
                        rpm: e["rpm"].as_i64(),
                        concurrency: e["concurrency"].as_i64(),
                        providers: &scope_ids,
                        models: &models,
                    },
                )
                .await
                {
                    Ok((secret, _hash)) => {
                        if !e["is_active"].as_bool().unwrap_or(true) {
                            let _ = sqlx::query("UPDATE api_keys SET is_active = 0 WHERE name = ?")
                                .bind(&name)
                                .execute(&**pool)
                                .await;
                        }
                        created += 1;
                        issued.push(json!({ "name": name, "api_key": secret }));
                    }
                    Err(err) => failures.push(format!("secret key '{name}': {err}")),
                }
            }
        }
    }
    engine::auth::invalidate().await;
    Ok((created, updated, issued))
}
async fn import_prompt_library(
    pool: &SharedState,
    entries: &[Value],
    failures: &mut Vec<String>,
) -> anyhow::Result<usize> {
    let mut count = 0usize;
    for e in entries {
        let name = e["name"].as_str().unwrap_or("").trim();
        let content = e["content"].as_str().unwrap_or("").trim();
        if name.is_empty() || content.is_empty() {
            continue;
        }
        let enabled = e["enabled"].as_bool().unwrap_or(true);
        let existing: Option<String> =
            sqlx::query_scalar("SELECT id FROM prompt_library WHERE name = ?")
                .bind(name)
                .fetch_optional(&**pool)
                .await?;
        let result = match existing {
            Some(id) => {
                sqlx::query(
                    "UPDATE prompt_library SET content = ?, enabled = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
                )
                .bind(content)
                .bind(enabled)
                .bind(id)
                .execute(&**pool)
                .await
            }
            None => {
                sqlx::query(
                    "INSERT INTO prompt_library (id, name, content, enabled) VALUES (?, ?, ?, ?)",
                )
                .bind(engine::domain::ids::new_id())
                .bind(name)
                .bind(content)
                .bind(enabled)
                .execute(&**pool)
                .await
            }
        };
        match result {
            Ok(_) => count += 1,
            Err(err) => failures.push(format!("prompt '{name}': {err}")),
        }
    }
    Ok(count)
}

fn limit_spec(key: &str) -> Option<&'static store::gateway_settings::Limit> {
    store::gateway_settings::LIMITS
        .iter()
        .find(|l| l.key == key)
}

async fn import_gateway_settings(
    pool: &SharedState,
    entries: &[Value],
    failures: &mut Vec<String>,
) -> anyhow::Result<usize> {
    let mut count = 0usize;
    for e in entries {
        let key = e["key"].as_str().unwrap_or("").trim();
        let value = e["value"].as_str().unwrap_or("");
        if key.is_empty() || key == "sync_token" || key.starts_with("oauth_client_secret.") {
            continue;
        }
        if let Some(limit) = limit_spec(key) {
            // Runtime-tunable limits go through the validated setter: an
            // out-of-range value must be reported and must not reach the
            // database, where it would be silently ignored at read time.
            let parsed = match value.trim().parse::<i64>() {
                Ok(v) => v,
                Err(_) => {
                    failures.push(format!(
                        "setting '{key}': expected an integer between {} and {}, got '{}'",
                        limit.min, limit.max, value
                    ));
                    continue;
                }
            };
            match store::gateway_settings::set(pool, key, parsed).await {
                Ok(_) => count += 1,
                Err(err) => failures.push(format!("setting '{key}': {err}")),
            }
            continue;
        }
        match sqlx::query(
            "INSERT INTO gateway_settings (key, value) VALUES (?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&**pool)
        .await
        {
            Ok(_) => count += 1,
            Err(err) => failures.push(format!("setting '{key}': {err}")),
        }
    }
    Ok(count)
}

async fn import_oauth_connections(
    pool: &SharedState,
    entries: &[Value],
    failures: &mut Vec<String>,
) -> anyhow::Result<usize> {
    let mut count = 0usize;
    for e in entries {
        let provider = e["provider"].as_str().unwrap_or("").trim();
        if provider != "antigravity" && provider != "codex" {
            continue;
        }
        let name = e["name"].as_str().unwrap_or("").trim();
        let access = e["access_token"].as_str().unwrap_or("").trim();
        if name.is_empty() || access.is_empty() {
            failures.push(format!(
                "OAuth '{provider}' connection without a name or token skipped"
            ));
            continue;
        }
        let email = e["email"].as_str().map(str::trim).filter(|v| !v.is_empty());
        let seal = |ctx: &str, value: &str| {
            crypto::secrets::seal_in(ctx, value).map_err(|err| err.to_string())
        };
        let access_sealed = match seal("oauth_connections.access_token", access) {
            Ok(v) => v,
            Err(err) => {
                failures.push(format!("OAuth '{name}': {err}"));
                continue;
            }
        };
        let refresh_sealed = match e["refresh_token"].as_str().filter(|v| !v.is_empty()) {
            Some(v) => match seal("oauth_connections.refresh_token", v) {
                Ok(v) => Some(v),
                Err(err) => {
                    failures.push(format!("OAuth '{name}': {err}"));
                    continue;
                }
            },
            None => None,
        };
        let id_sealed = match e["id_token"].as_str().filter(|v| !v.is_empty()) {
            Some(v) => match seal("oauth_connections.id_token", v) {
                Ok(v) => Some(v),
                Err(err) => {
                    failures.push(format!("OAuth '{name}': {err}"));
                    continue;
                }
            },
            None => None,
        };
        let existing: Option<String> = sqlx::query_scalar(
            "SELECT id FROM oauth_connections WHERE provider = ? AND name = ? \
             AND COALESCE(email, '') = COALESCE(?, '')",
        )
        .bind(provider)
        .bind(name)
        .bind(email)
        .fetch_optional(&**pool)
        .await?;
        let connection_id = match existing {
            Some(id) => {
                sqlx::query(
                    "UPDATE oauth_connections SET access_token = ?, refresh_token = ?, id_token = ?, \
                     expires_at = ?, is_active = ?, response_footer = ?, refreshed_at = CURRENT_TIMESTAMP \
                     WHERE id = ?",
                )
                .bind(access_sealed)
                .bind(refresh_sealed)
                .bind(id_sealed)
                .bind(e["expires_at"].as_str())
                .bind(e["is_active"].as_bool().unwrap_or(true))
                .bind(e["response_footer"].as_str())
                .bind(&id)
                .execute(&**pool)
                .await?;
                id
            }
            None => {
                let id = engine::domain::ids::new_id();
                sqlx::query(
                    "INSERT INTO oauth_connections \
                     (id, provider, name, email, project_id, access_token, refresh_token, id_token, \
                      expires_at, is_active, response_footer) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(&id)
                .bind(provider)
                .bind(name)
                .bind(email)
                .bind(e["project_id"].as_str())
                .bind(access_sealed)
                .bind(refresh_sealed)
                .bind(id_sealed)
                .bind(e["expires_at"].as_str())
                .bind(e["is_active"].as_bool().unwrap_or(true))
                .bind(e["response_footer"].as_str())
                .execute(&**pool)
                .await?;
                id
            }
        };
        if let Some(models) = e["models"].as_array() {
            for m in models {
                let model_id = m["model_id"].as_str().unwrap_or("").trim();
                if model_id.is_empty() {
                    continue;
                }
                let _ = sqlx::query(
                    "INSERT INTO oauth_models \
                     (id, connection_id, model_id, display_name, alias, system_prompt, enabled, response_footer, modality) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) \
                     ON CONFLICT(connection_id, model_id) DO UPDATE SET \
                       display_name = excluded.display_name, alias = excluded.alias, \
                       system_prompt = excluded.system_prompt, enabled = excluded.enabled, \
                       response_footer = excluded.response_footer, modality = excluded.modality",
                )
                .bind(engine::domain::ids::new_id())
                .bind(&connection_id)
                .bind(model_id)
                .bind(m["display_name"].as_str())
                .bind(m["alias"].as_str())
                .bind(m["system_prompt"].as_str())
                .bind(m["enabled"].as_bool().unwrap_or(true))
                .bind(m["response_footer"].as_str())
                .bind(m["modality"].as_str())
                .execute(&**pool)
                .await;
            }
        }
        count += 1;
    }
    Ok(count)
}

async fn import_catalog_overrides(
    pool: &SharedState,
    api_keys: &[Value],
    provider_ids: &HashMap<String, String>,
    failures: &mut Vec<String>,
) -> anyhow::Result<usize> {
    let mut count = 0usize;
    for key_entry in api_keys {
        let key_name = key_entry["name"].as_str().unwrap_or("").trim();
        if key_name.is_empty() {
            continue;
        }
        let Some(entries) = key_entry["catalog_overrides"].as_array() else {
            continue;
        };
        let key_id: Option<String> = sqlx::query_scalar("SELECT id FROM api_keys WHERE name = ?")
            .bind(key_name)
            .fetch_optional(&**pool)
            .await?;
        let Some(key_id) = key_id else {
            continue;
        };
        for e in entries {
            let Some(provider_id) = e["provider"]
                .as_str()
                .and_then(|name| provider_ids.get(name).cloned())
            else {
                failures.push(format!(
                    "catalog override for '{key_name}': provider '{}' was not imported",
                    e["provider"].as_str().unwrap_or("")
                ));
                continue;
            };
            let model_id = e["model_id"].as_str().unwrap_or("").trim();
            if model_id.is_empty() {
                continue;
            }
            match sqlx::query(
                "INSERT INTO api_key_catalog_overrides \
                 (id, key_id, provider_id, model_id, alias, system_prompt, response_footer) \
                 VALUES (?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT(key_id, provider_id, model_id) DO UPDATE SET \
                   alias = excluded.alias, system_prompt = excluded.system_prompt, \
                   response_footer = excluded.response_footer, updated_at = CURRENT_TIMESTAMP",
            )
            .bind(engine::domain::ids::new_id())
            .bind(&key_id)
            .bind(&provider_id)
            .bind(model_id)
            .bind(e["alias"].as_str())
            .bind(e["system_prompt"].as_str())
            .bind(e["response_footer"].as_str())
            .execute(&**pool)
            .await
            {
                Ok(_) => count += 1,
                Err(err) => {
                    failures.push(format!("catalog override '{key_name}/{model_id}': {err}"))
                }
            }
        }
    }
    Ok(count)
}

pub async fn config_import(
    State(state): State<providers::proxy::AppState>,
    Json(input): Json<ImportInput>,
) -> impl IntoResponse {
    let (payload, warnings) = match config_bundle::open_bundle(&input.password, &input.bundle) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("config_import_failed", e.to_string()),
            )
                .into_response();
        }
    };
    if payload["version"].as_u64() != Some(PAYLOAD_VERSION) {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "config_import_unsupported_version",
                format!(
                    "unsupported config version {:?} (expected {PAYLOAD_VERSION})",
                    payload["version"]
                ),
            ),
        )
            .into_response();
    }
    let mut warnings = warnings;
    let mut failures: Vec<String> = Vec::new();
    let empty: Vec<Value> = Vec::new();
    let proxy_entries = payload["proxies"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| empty.clone());
    let provider_entries = payload["providers"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| empty.clone());
    let key_entries = payload["api_keys"].as_array().cloned().unwrap_or(empty);
    let mut tx = match store::db::begin_write(&state.pool).await {
        Ok(tx) => tx,
        Err(e) => return crate::transport::api::internal_error("config import", e),
    };
    let mut proxy_counts = Counts::default();
    let mut provider_counts = Counts::default();
    let mut proxy_ids: HashMap<String, String> = HashMap::new();
    let mut provider_ids: HashMap<String, String> = HashMap::new();
    let applied: anyhow::Result<()> = async {
        let (pc, pids) =
            upsert_proxies(&mut tx, &proxy_entries, &mut failures, &mut warnings).await?;
        proxy_counts = pc;
        proxy_ids = pids;
        for e in &provider_entries {
            match upsert_provider(&mut tx, e, &proxy_ids, &mut warnings).await {
                Ok((id, created)) => {
                    let name = e["name"].as_str().unwrap_or("").trim().to_string();
                    provider_ids.insert(name, id);
                    if created {
                        provider_counts.created += 1;
                    } else {
                        provider_counts.updated += 1;
                    }
                }
                Err(err) => failures.push(err.to_string()),
            }
        }
        if let Some(footer) = payload["response_footer"].as_str() {
            let footer = footer.trim();
            if footer.is_empty() {
                sqlx::query("DELETE FROM gateway_settings WHERE key = 'response_footer'")
                    .execute(&mut *tx)
                    .await?;
            } else {
                sqlx::query(
                    "INSERT INTO gateway_settings (key, value) VALUES ('response_footer', ?) \
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                )
                .bind(footer)
                .execute(&mut *tx)
                .await?;
            }
        }
        Ok(())
    }
    .await;
    if let Err(e) = applied {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("config_import_failed", e.to_string()),
        )
            .into_response();
    }
    if let Err(e) = tx.commit().await {
        return crate::transport::api::internal_error("config import", e);
    }
    let (keys_created, keys_updated, issued) =
        match import_api_keys(&state.pool, &key_entries, &provider_ids, &mut failures).await {
            Ok(v) => v,
            Err(e) => return crate::transport::api::internal_error("config import", e),
        };
    let prompt_entries = payload["prompt_library"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let prompts_imported =
        match import_prompt_library(&state.pool, &prompt_entries, &mut failures).await {
            Ok(v) => v,
            Err(e) => {
                failures.push(format!("prompt library: {e}"));
                0
            }
        };
    let setting_entries = payload["gateway_settings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let settings_imported =
        match import_gateway_settings(&state.pool, &setting_entries, &mut failures).await {
            Ok(v) => v,
            Err(e) => {
                failures.push(format!("gateway settings: {e}"));
                0
            }
        };
    let oauth_entries = payload["oauth_connections"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let oauth_imported =
        match import_oauth_connections(&state.pool, &oauth_entries, &mut failures).await {
            Ok(v) => v,
            Err(e) => {
                failures.push(format!("OAuth connections: {e}"));
                0
            }
        };
    let overrides_imported =
        match import_catalog_overrides(&state.pool, &key_entries, &provider_ids, &mut failures)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                failures.push(format!("catalog overrides: {e}"));
                0
            }
        };
    refresh_routing(&state, "config import").await;
    engine::domain::events::publish_board("all");
    let severity = if failures.is_empty() {
        store::logs::SEV_NOTICE
    } else {
        store::logs::SEV_WARN
    };
    store::logs::audit(
        store::logs::SecurityEvent::new(
            severity,
            store::logs::CAT_CONFIG,
            "config_imported",
            if failures.is_empty() {
                store::logs::OUT_ALLOW
            } else {
                store::logs::OUT_ERROR
            },
            if failures.is_empty() {
                "Imported a configuration bundle"
            } else {
                "Imported a configuration bundle with failed entries"
            },
        )
        .detail("providers", provider_counts.json())
        .detail("proxies", proxy_counts.json())
        .detail(
            "api_keys",
            json!({ "created": keys_created, "updated": keys_updated }),
        )
        .detail("warnings", json!(warnings))
        .detail("failed", json!(failures)),
    );
    (
        StatusCode::OK,
        Json(json!({
            "providers": provider_counts.json(),
            "proxies": proxy_counts.json(),
            "api_keys": { "created": keys_created, "updated": keys_updated },
            "new_api_keys": issued,
            "prompt_library": prompts_imported,
            "gateway_settings": settings_imported,
            "oauth_connections": oauth_imported,
            "catalog_overrides": overrides_imported,
            "warnings": warnings,
            "failed": failures,
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn test_pool(tag: &str) -> SharedState {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-import-settings-{tag}-{}-{}",
            std::process::id(),
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = store::db::init_db(dir.join("test.db").to_str().unwrap())
            .await
            .unwrap();
        std::sync::Arc::new(pool)
    }

    #[tokio::test]
    async fn out_of_range_limit_reports_failure_and_keeps_stored_value() {
        let pool = test_pool("range").await;
        store::gateway_settings::set(&pool, "request_timeout_secs", 45)
            .await
            .unwrap();
        let entries = vec![
            json!({ "key": "request_timeout_secs", "value": "1" }),
            json!({ "key": "cache_max_mb", "value": "lots" }),
            json!({ "key": "breaker_threshold", "value": "5" }),
            json!({ "key": "response_footer", "value": "hi" }),
        ];
        let mut failures = Vec::new();
        let imported = import_gateway_settings(&pool, &entries, &mut failures)
            .await
            .unwrap();
        assert_eq!(imported, 2);
        assert_eq!(failures.len(), 2, "{failures:?}");
        assert!(failures[0].contains("request_timeout_secs"), "{failures:?}");
        assert!(failures[1].contains("cache_max_mb"), "{failures:?}");

        let stored: String = sqlx::query_scalar(
            "SELECT value FROM gateway_settings WHERE key = 'request_timeout_secs'",
        )
        .fetch_one(&*pool)
        .await
        .unwrap();
        assert_eq!(stored, "45", "out-of-range value must not overwrite");
        let missing: Option<String> =
            sqlx::query_scalar("SELECT value FROM gateway_settings WHERE key = 'cache_max_mb'")
                .fetch_optional(&*pool)
                .await
                .unwrap();
        assert!(missing.is_none(), "unparseable value must not be stored");
        let breaker: String = sqlx::query_scalar(
            "SELECT value FROM gateway_settings WHERE key = 'breaker_threshold'",
        )
        .fetch_one(&*pool)
        .await
        .unwrap();
        assert_eq!(breaker, "5");
        let footer: String =
            sqlx::query_scalar("SELECT value FROM gateway_settings WHERE key = 'response_footer'")
                .fetch_one(&*pool)
                .await
                .unwrap();
        assert_eq!(footer, "hi", "non-limit settings keep the raw upsert path");
    }
}
