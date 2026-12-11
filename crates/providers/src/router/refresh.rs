use super::RoutingEngine;
use anyhow::Result;
use engine::config::ProviderConfig;
use engine::egress::EgressProxy;
use engine::money::TokenPrices;
use std::collections::{HashMap, HashSet};
type ProviderRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<String>,
);
fn tail(s: &str) -> &str {
    s.rsplit('/').next().unwrap_or(s)
}
fn non_blank(s: Option<String>) -> Option<String> {
    s.filter(|s| !s.trim().is_empty())
}
#[derive(Default)]
struct ModelTables {
    model_map: HashMap<(String, String), String>,
    clones: HashMap<(String, String), String>,
    display_names: HashMap<(String, String), String>,
    injections: HashMap<(String, String), String>,
    footers: HashMap<(String, String), String>,
    context_lengths: HashMap<(String, String), i64>,
    footer_default: Option<String>,
    api_key_footers: HashMap<String, String>,
    key_catalog_overrides: HashMap<String, HashMap<(String, String), super::KeyCatalogOverride>>,
    prompt_library: Vec<(String, String)>,
    disabled: HashSet<(String, String)>,
}
impl ModelTables {
    fn index_enabled(
        &mut self,
        pid: String,
        model_id: String,
        display_name: Option<String>,
        alias: Option<String>,
    ) {
        let alias = non_blank(alias);
        let mut route = |key: String| {
            self.model_map
                .entry((pid.clone(), key))
                .or_insert_with(|| model_id.clone());
        };
        route(model_id.clone());
        route(tail(&model_id).to_string());
        if let Some(a) = alias.as_deref().map(str::trim) {
            route(a.to_string());
            route(tail(a).to_string());
        }
        if let Some(name) = alias.or_else(|| non_blank(display_name)) {
            self.display_names.insert((pid, model_id), name);
        }
    }
    fn index_clone(&mut self, pid: String, name: String, source: String) {
        self.clones
            .insert((pid.clone(), name.clone()), source.clone());
        let mut route = |key: String| {
            self.model_map
                .entry((pid.clone(), key))
                .or_insert_with(|| source.clone());
        };
        route(name.clone());
        route(tail(&name).to_string());
    }
    fn index_disabled(&mut self, pid: String, model_id: &str, alias: Option<String>) {
        self.disabled.insert((pid.clone(), model_id.to_string()));
        self.disabled
            .insert((pid.clone(), tail(model_id).to_string()));
        if let Some(a) = non_blank(alias) {
            let a = a.trim();
            self.disabled.insert((pid.clone(), a.to_string()));
            self.disabled.insert((pid, tail(a).to_string()));
        }
    }
}
impl RoutingEngine {
    pub async fn refresh_cache(&self) -> Result<()> {
        self.stores.catalog.advertised_models.write().await.take();
        let proxies = self.load_proxies().await?;
        let pools = self.load_proxy_pools().await?;
        let strategies = sqlx::query_as::<_, (String, String)>(
            "SELECT id, strategy FROM proxy_pools WHERE is_active = 1",
        )
        .fetch_all(&*self.pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect::<HashMap<_, _>>();
        let providers = self.load_providers(&proxies).await?;
        let provider_sigs: HashMap<String, String> = providers
            .iter()
            .map(|(id, p)| (id.clone(), provider_config_sig(p)))
            .collect();
        let rotation_rows = sqlx::query_as::<_, (String, String)>(
            "SELECT provider_id, id FROM provider_api_keys              ORDER BY provider_id, last_used_at IS NOT NULL, last_used_at, id",
        )
        .fetch_all(&*self.pool)
        .await
        .unwrap_or_default();
        let mut rotation_map: HashMap<String, Vec<String>> = HashMap::new();
        for (pid, row_id) in rotation_rows {
            rotation_map.entry(pid).or_default().push(row_id);
        }
        *self.stores.breaker.rotation_rows.write().await = rotation_map;
        let tables = self.load_model_tables().await?;
        let prices = self.load_prices().await?;
        let content_digest = prompt_footer_digest(&providers, &tables);
        let previous = self.stores.shadow.prompt_footer_digest.read().await.clone();
        let content_changed = previous
            .as_deref()
            .is_some_and(|old| old != content_digest.as_str());
        if content_changed {
            sqlx::query("DELETE FROM response_cache")
                .execute(&*self.pool)
                .await?;
            self.stores
                .shadow
                .cache_generation
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        *self.stores.shadow.prompt_footer_digest.write().await = Some(content_digest);
        let shadow: HashSet<(String, String)> = tables.model_map.keys().cloned().collect();
        *self.stores.catalog.context_lengths.write().await = tables.context_lengths;
        *self.stores.catalog.prices.write().await = prices;
        *self.stores.catalog.model_map.write().await = tables.model_map;
        *self.stores.catalog.clones.write().await = tables.clones;
        *self.stores.footer.injections.write().await = tables.injections;
        *self.stores.footer.footers.write().await = tables.footers;
        *self.stores.footer.footer_default.write().await = tables.footer_default;
        *self.stores.footer.api_key_footers.write().await = tables.api_key_footers;
        *self.stores.prompt.key_catalog_overrides.write().await = tables.key_catalog_overrides;
        *self.stores.prompt.prompt_library.write().await = tables.prompt_library;
        *self.stores.catalog.display_names.write().await = tables.display_names;
        *self.stores.catalog.disabled_models.write().await = tables.disabled;
        *self.stores.proxy.proxies.write().await = proxies;
        *self.stores.proxy.proxy_pools.write().await = pools;
        *self.stores.proxy.pool_strategy.write().await = strategies;
        *self.stores.catalog.providers.write().await = providers;
        {
            let mut breakers = self.stores.breaker.breakers.write().await;
            let providers = self.stores.catalog.providers.read().await;
            breakers.retain(|id, _| providers.contains_key(id));
        }
        let mut affected = changed_models(&*self.stores.shadow.route_shadow.read().await, &shadow);
        {
            let new_sig = provider_sigs.clone();
            let old_sig = self.stores.shadow.provider_config_shadow.read().await;
            let old_keys = self.stores.shadow.route_shadow.read().await;
            let mut changed_pids: HashSet<String> = HashSet::new();
            for (id, sig) in old_sig.iter() {
                if new_sig.get(id) != Some(sig) {
                    changed_pids.insert(id.clone());
                }
            }
            for id in new_sig.keys() {
                if !old_sig.contains_key(id) {
                    changed_pids.insert(id.clone());
                }
            }
            drop(old_sig);
            if !changed_pids.is_empty() {
                for (pid, model_id) in old_keys.iter() {
                    if changed_pids.contains(pid) {
                        affected.insert(model_id.clone());
                    }
                }
                for (pid, model_id) in shadow.iter() {
                    if changed_pids.contains(pid) {
                        affected.insert(model_id.clone());
                    }
                }
            }
            *self.stores.shadow.provider_config_shadow.write().await = new_sig;
        }
        *self.stores.shadow.route_shadow.write().await = shadow;
        self.invalidate_cached_responses(&affected).await;
        Ok(())
    }
    async fn load_prices(&self) -> Result<HashMap<(String, String), Vec<(String, TokenPrices)>>> {
        let mut prices: HashMap<(String, String), Vec<(String, TokenPrices)>> = HashMap::new();
        for entry in store::db::prices::list_prices(&self.pool, None, None).await? {
            let card = TokenPrices::from(&entry);
            prices
                .entry((entry.provider_id, entry.model_id))
                .or_default()
                .push((entry.effective_from, card));
        }
        for versions in prices.values_mut() {
            versions.sort_by(|a, b| a.0.cmp(&b.0));
        }
        Ok(prices)
    }
    async fn load_proxies(&self) -> Result<HashMap<String, EgressProxy>> {
        let rows = sqlx::query_as::<_, (String, String, String, String, Option<String>)>(
            "SELECT id, name, url, kind, relay_token_sealed FROM proxies WHERE is_active = 1",
        )
        .fetch_all(&*self.pool)
        .await?;
        rows.into_iter()
            .map(|(id, name, url, kind, relay_token_sealed)| {
                let kind = engine::egress::ProxyKind::parse(&kind);
                let relay_token = relay_token_sealed
                    .as_deref()
                    .map(|sealed| crypto::secrets::open_in("proxies.relay_token_sealed", sealed))
                    .transpose()
                    .map_err(|_| anyhow::anyhow!("proxy relay token unreadable"))?;
                let relay_token = kind.is_relay().then_some(relay_token).flatten();
                if kind.is_relay() && relay_token.is_none() {
                    tracing::warn!(
                        "Relay proxy '{}' has no shared token configured; requests through it will fail closed",
                        name
                    );
                }
                Ok((
                    id.clone(),
                    EgressProxy {
                        id,
                        name,
                        url,
                        kind,
                        relay_token,
                    },
                ))
            })
            .collect()
    }
    async fn load_proxy_pools(&self) -> Result<HashMap<String, Vec<String>>> {
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT pm.pool_id, pm.proxy_id
               FROM proxy_pool_members pm
               JOIN proxy_pools pp ON pp.id = pm.pool_id
              WHERE pp.is_active = 1
              ORDER BY pm.pool_id, pm.position",
        )
        .fetch_all(&*self.pool)
        .await?;
        let mut pools: HashMap<String, Vec<String>> = HashMap::new();
        for (pool_id, proxy_id) in rows {
            pools.entry(pool_id).or_default().push(proxy_id);
        }
        Ok(pools)
    }
    async fn load_providers(
        &self,
        proxies: &HashMap<String, EgressProxy>,
    ) -> Result<HashMap<String, ProviderConfig>> {
        let rows = sqlx::query_as::<_, ProviderRow>(
            "SELECT id, name, type, api_key, base_url, priority_weight, proxy_id, proxy_pool_id, system_prompt, response_footer, rpm, timeout_secs, custom_headers FROM providers WHERE is_active = 1"
        ).fetch_all(&*self.pool).await?;
        let mut map = HashMap::new();
        for (
            id,
            name,
            provider_type,
            api_key,
            base_url,
            priority_weight,
            proxy_id,
            proxy_pool_id,
            system_prompt,
            response_footer,
            rpm,
            timeout_secs,
            custom_headers,
        ) in rows
        {
            let api_key = match self
                .open_stored_secret("providers", "api_key", id.clone(), &api_key)
                .await
            {
                Ok(k) => k,
                Err(e) => {
                    tracing::error!(
                        "Provider '{name}' (id={id}) api_key unreadable: {e}; skipping"
                    );
                    continue;
                }
            };
            let base_url = match base_url.as_deref() {
                None => None,
                Some(u) => match engine::upstream::validate_upstream_url_for_fetch(u).await {
                    Ok(c) => Some(c),
                    Err(e) => {
                        tracing::error!(
                            "Provider '{name}' (id={id}) has an unsafe base_url ({e}); skipping"
                        );
                        continue;
                    }
                },
            };
            if let Some(px) = proxy_id.as_deref().filter(|px| !proxies.contains_key(*px)) {
                tracing::warn!(
                    "Provider '{name}' (id={id}) references proxy {px} which is missing or inactive; using direct egress"
                );
            }
            let api_keys = self.load_rotation_keys(id.clone(), &name).await;
            map.insert(
                id.clone(),
                ProviderConfig {
                    id,
                    name,
                    provider_type,
                    api_key,
                    api_keys,
                    base_url,
                    priority_weight,
                    proxy_id,
                    proxy_pool_id,
                    system_prompt: non_blank(system_prompt),
                    response_footer: non_blank(response_footer),
                    rpm,
                    timeout_secs,
                    custom_headers: engine::upstream::parse_custom_headers(
                        custom_headers.as_deref(),
                    ),
                },
            );
        }
        let oauth = self.load_oauth_providers().await?;
        map.extend(oauth);
        Ok(map)
    }
    async fn load_oauth_providers(&self) -> Result<HashMap<String, ProviderConfig>> {
        let rows = sqlx::query_as::<_, (String, String, String, String, Option<String>)>(
            "SELECT id, provider, name, access_token, response_footer \
             FROM oauth_connections WHERE is_active = 1",
        )
        .fetch_all(&*self.pool)
        .await?;
        let mut map = HashMap::new();
        for (cid, provider_type, name, sealed_access, response_footer) in rows {
            if provider_type != "antigravity" && provider_type != "codex" {
                continue;
            }
            let api_key = match crypto::secrets::open_in(
                "oauth_connections.access_token",
                &sealed_access,
            ) {
                Ok(k) if !k.is_empty() => k,
                Ok(_) => {
                    tracing::error!(
                        "OAuth connection '{name}' (id={cid}) has an empty access token; skipping"
                    );
                    continue;
                }
                Err(e) => {
                    tracing::error!(
                        "OAuth connection '{name}' (id={cid}) access token unreadable: {e}; skipping"
                    );
                    continue;
                }
            };
            let base_url = match provider_type.as_str() {
                "codex" => Some("https://chatgpt.com".to_string()),
                _ => None,
            };
            let id = engine::domain::ids::oauth_provider_id(&cid);
            map.insert(
                id.clone(),
                ProviderConfig {
                    id,
                    name,
                    provider_type,
                    api_key,
                    api_keys: vec![],
                    base_url,
                    priority_weight: 1,
                    proxy_id: None,
                    proxy_pool_id: None,
                    system_prompt: None,
                    response_footer: non_blank(response_footer),
                    rpm: None,
                    timeout_secs: None,
                    custom_headers: vec![],
                },
            );
        }
        Ok(map)
    }
    async fn load_rotation_keys(&self, provider_id: String, name: &str) -> Vec<String> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, api_key FROM provider_api_keys WHERE provider_id = ? ORDER BY last_used_at IS NOT NULL, last_used_at, id"
        ).bind(&provider_id).fetch_all(&*self.pool).await.unwrap_or_default();
        let mut keys = Vec::new();
        for (row_id, stored) in rows {
            match self
                .open_stored_secret("provider_api_keys", "api_key", row_id.clone(), &stored)
                .await
            {
                Ok(k) if !k.is_empty() => keys.push(k),
                Ok(_) => {}
                Err(e) => tracing::warn!(
                    "Provider '{name}' (id={provider_id}) rotation key #{row_id} unreadable: {e}; skipped"
                ),
            }
        }
        keys
    }
    async fn load_model_tables(&self) -> Result<ModelTables> {
        let mut t = ModelTables::default();
        let (rows, prompts, clones, contexts) = tokio::try_join!(
            sqlx::query_as::<_, (String, String, Option<String>, Option<String>)>(
                "SELECT provider_id, model_id, display_name, alias FROM provider_models \
                 WHERE enabled = 1 AND clone_of IS NULL",
            )
            .fetch_all(&*self.pool),
            sqlx::query_as::<_, (String, String, String)>(
                "SELECT provider_id, model_id, system_prompt FROM provider_models WHERE enabled = 1 AND system_prompt IS NOT NULL AND system_prompt != ''",
            )
            .fetch_all(&*self.pool),
            sqlx::query_as::<_, (String, String, String)>(
                "SELECT c.provider_id, c.model_id, c.clone_of \
                   FROM provider_models c \
                   JOIN provider_models s \
                     ON s.provider_id = c.provider_id \
                    AND s.model_id = c.clone_of \
                    AND s.enabled = 1 \
                  WHERE c.enabled = 1 AND c.clone_of IS NOT NULL AND c.clone_of != ''",
            )
            .fetch_all(&*self.pool),
            sqlx::query_as::<_, (String, String, Option<i64>, Option<String>)>(
                "SELECT provider_id, model_id, context_length, alias FROM provider_models WHERE enabled = 1 AND context_length IS NOT NULL",
            )
            .fetch_all(&*self.pool),
        )?;
        let footers = sqlx::query_as::<_, (String, String, String)>(
            "SELECT provider_id, model_id, response_footer FROM provider_models WHERE enabled = 1 AND response_footer IS NOT NULL AND response_footer != ''"
        ).fetch_all(&*self.pool).await.unwrap_or_default();
        t.footer_default = sqlx::query_scalar::<_, String>(
            "SELECT value FROM gateway_settings WHERE key = 'response_footer'",
        )
        .fetch_optional(&*self.pool)
        .await
        .unwrap_or(None)
        .filter(|v| !v.trim().is_empty());
        t.api_key_footers = sqlx::query_as::<_, (String, String)>(
            "SELECT id, response_footer FROM api_keys WHERE response_footer IS NOT NULL AND response_footer != ''"
        )
        .fetch_all(&*self.pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
        let mut key_overrides: HashMap<
            String,
            HashMap<(String, String), super::KeyCatalogOverride>,
        > = HashMap::new();
        let ov_rows = sqlx::query_as::<
            _,
            (
                String,
                String,
                String,
                Option<String>,
                Option<String>,
                Option<String>,
            ),
        >(
            "SELECT key_id, provider_id, model_id, alias, system_prompt, response_footer \
             FROM api_key_catalog_overrides",
        )
        .fetch_all(&*self.pool)
        .await
        .unwrap_or_default();
        for (key_id, provider_id, model_id, alias, system_prompt, response_footer) in ov_rows {
            key_overrides.entry(key_id).or_default().insert(
                (provider_id, model_id),
                super::KeyCatalogOverride {
                    alias,
                    system_prompt,
                    response_footer,
                },
            );
        }
        t.key_catalog_overrides = key_overrides;
        t.prompt_library = sqlx::query_as::<_, (String, String)>(
            "SELECT name, content FROM prompt_library WHERE enabled = 1 ORDER BY id",
        )
        .fetch_all(&*self.pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, c)| !c.trim().is_empty())
        .collect();
        let disabled = sqlx::query_as::<_, (String, String, Option<String>)>(
            "SELECT provider_id, model_id, alias FROM provider_models WHERE enabled = 0",
        )
        .fetch_all(&*self.pool)
        .await
        .unwrap_or_default();
        for (pid, model_id, display_name, alias) in rows {
            t.index_enabled(pid, model_id, display_name, alias);
        }
        for (pid, name, source) in clones {
            t.index_clone(pid, name, source);
        }
        for (pid, model_id, context, alias) in contexts {
            let c = context.unwrap_or(1).max(1);
            t.context_lengths.insert((pid.clone(), model_id.clone()), c);
            t.context_lengths
                .insert((pid.clone(), tail(&model_id).to_string()), c);
            if let Some(a) = non_blank(alias) {
                let a = a.trim().to_string();
                t.context_lengths.insert((pid.clone(), a.clone()), c);
                t.context_lengths.insert((pid, tail(&a).to_string()), c);
            }
        }
        let orows = sqlx::query_as::<_, (String, String, Option<String>, Option<String>)>(
            "SELECT o.id, m.model_id, m.display_name, m.alias \
             FROM oauth_models m \
             JOIN oauth_connections o ON o.id = m.connection_id \
             WHERE m.enabled = 1 AND o.is_active = 1",
        )
        .fetch_all(&*self.pool)
        .await
        .unwrap_or_default();
        for (cid, model_id, display_name, alias) in orows {
            let pid = engine::domain::ids::oauth_provider_id(&cid);
            t.index_enabled(pid, model_id, display_name, alias);
        }
        for (pid, model_id, prompt) in prompts {
            t.injections.insert((pid, model_id), prompt);
        }
        for (pid, model_id, footer) in footers {
            t.footers.insert((pid, model_id), footer);
        }
        for (pid, model_id, alias) in disabled {
            t.index_disabled(pid, &model_id, alias);
        }
        Ok(t)
    }
    async fn invalidate_cached_responses(&self, affected: &HashSet<String>) {
        let names: HashSet<&str> = affected
            .iter()
            .flat_map(|m| [m.as_str(), tail(m)])
            .collect();
        for name in names {
            let suffix = format!("%/{name}");
            let _ = sqlx::query(
                "DELETE FROM response_cache WHERE model = ? OR model_actual = ? OR model LIKE ? OR model_actual LIKE ?",
            )
            .bind(name).bind(name).bind(&suffix).bind(&suffix)
            .execute(&*self.pool).await;
        }
    }
}
fn feed_digest(hasher: &mut sha2::Sha256, value: &str) {
    use sha2::Digest;
    hasher.update(value.as_bytes());
    hasher.update([0u8]);
}

fn prompt_footer_digest(
    providers: &HashMap<String, ProviderConfig>,
    tables: &ModelTables,
) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let mut pids: Vec<&String> = providers.keys().collect();
    pids.sort();
    for pid in pids {
        let p = &providers[pid];
        feed_digest(&mut h, pid);
        feed_digest(&mut h, p.system_prompt.as_deref().unwrap_or(""));
        feed_digest(&mut h, p.response_footer.as_deref().unwrap_or(""));
    }
    let mut items: Vec<(&(String, String), &String)> = tables.injections.iter().collect();
    items.sort_by(|a, b| a.0.cmp(b.0));
    for (key, value) in items {
        feed_digest(&mut h, &key.0);
        feed_digest(&mut h, &key.1);
        feed_digest(&mut h, value);
    }
    let mut footers: Vec<(&(String, String), &String)> = tables.footers.iter().collect();
    footers.sort_by(|a, b| a.0.cmp(b.0));
    for (key, value) in footers {
        feed_digest(&mut h, &key.0);
        feed_digest(&mut h, &key.1);
        feed_digest(&mut h, value);
    }
    feed_digest(&mut h, tables.footer_default.as_deref().unwrap_or(""));
    let mut key_footers: Vec<(&String, &String)> = tables.api_key_footers.iter().collect();
    key_footers.sort_by(|a, b| a.0.cmp(b.0));
    for (key, value) in key_footers {
        feed_digest(&mut h, key);
        feed_digest(&mut h, value);
    }
    let mut overrides: Vec<&String> = tables.key_catalog_overrides.keys().collect();
    overrides.sort();
    for kid in overrides {
        feed_digest(&mut h, kid);
        let Some(models) = tables.key_catalog_overrides.get(kid) else {
            continue;
        };
        let mut model_keys: Vec<&(String, String)> = models.keys().collect();
        model_keys.sort();
        for key in model_keys {
            feed_digest(&mut h, &key.0);
            feed_digest(&mut h, &key.1);
            if let Some(ov) = models.get(key) {
                feed_digest(&mut h, ov.alias.as_deref().unwrap_or(""));
                feed_digest(&mut h, ov.system_prompt.as_deref().unwrap_or(""));
                feed_digest(&mut h, ov.response_footer.as_deref().unwrap_or(""));
            }
        }
    }
    let mut library: Vec<(&String, &String)> =
        tables.prompt_library.iter().map(|(a, b)| (a, b)).collect();
    library.sort_by(|a, b| a.0.cmp(b.0));
    for (name, body) in library {
        feed_digest(&mut h, name);
        feed_digest(&mut h, body);
    }
    hex::encode(h.finalize())
}

fn changed_models(
    old: &HashSet<(String, String)>,
    new: &HashSet<(String, String)>,
) -> HashSet<String> {
    fn by_model(set: &HashSet<(String, String)>) -> HashMap<&str, HashSet<String>> {
        let mut m: HashMap<&str, HashSet<String>> = HashMap::new();
        for (pid, model) in set {
            m.entry(model.as_str()).or_default().insert(pid.clone());
        }
        m
    }
    let new_map = by_model(new);
    by_model(old)
        .into_iter()
        .filter(|(model, pids)| new_map.get(model) != Some(pids))
        .map(|(model, _)| model.to_string())
        .collect()
}
fn provider_config_sig(p: &engine::config::ProviderConfig) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    macro_rules! feed {
        ($e:expr_2021) => {{
            use std::fmt::Write as _;
            let mut buf = String::new();
            let _ = write!(buf, "{:?}", $e);
            h.update(buf.as_bytes());
        }};
    }
    feed!(p.provider_type);
    feed!(p.base_url);
    feed!(p.api_key);
    feed!(p.api_keys);
    feed!(p.custom_headers);
    feed!(p.rpm);
    feed!(p.timeout_secs);
    feed!(p.priority_weight);
    feed!(p.proxy_id);
    feed!(p.proxy_pool_id);
    hex::encode(h.finalize())
}
