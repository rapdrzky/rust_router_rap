use engine::SharedState;
use engine::config::ProviderConfig;
use serde::Serialize;
mod breaker;
mod catalog;
mod chain;
mod pacing;
mod prompts;
mod refresh;
mod secrets_helper;
mod stores;

#[cfg(test)]
mod tests;

use stores::EngineStores;

#[derive(Debug, Clone)]
pub struct ResolvedChain {
    pub providers: Vec<ProviderConfig>,
}
#[derive(Debug, Clone, Serialize)]
pub struct CatalogEntry {
    pub provider_id: String,
    pub provider_name: String,
    pub model_id: String,
    pub display_name: Option<String>,
    pub system_prompt: Option<String>,
    pub response_footer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clone_of: Option<String>,
}
#[derive(Debug, Clone, Default)]
pub struct KeyCatalogOverride {
    pub alias: Option<String>,
    pub system_prompt: Option<String>,
    pub response_footer: Option<String>,
}
pub struct RoutingEngine {
    pool: SharedState,
    stores: EngineStores,
}
impl RoutingEngine {
    pub fn new(pool: SharedState) -> Self {
        Self {
            pool,
            stores: EngineStores::new(),
        }
    }
    pub async fn advertised_models(&self) -> Option<String> {
        self.stores.catalog.advertised_models.read().await.clone()
    }
    pub async fn set_advertised_models(&self, body: String) {
        *self.stores.catalog.advertised_models.write().await = Some(body);
    }
    pub async fn breaker_status_for_all(&self) -> Vec<(String, &'static str, Option<u64>)> {
        let breakers = self.stores.breaker.breakers.read().await;
        let now = std::time::Instant::now();
        let mut out = Vec::with_capacity(breakers.len());
        for (id, st) in breakers.iter() {
            let status = match st.open_until {
                Some(until) if now < until => {
                    let remain = until.duration_since(now).as_secs();
                    ("open", Some(remain))
                }
                _ => (
                    if st.half_open_probe {
                        "half_open"
                    } else {
                        "closed"
                    },
                    None,
                ),
            };
            out.push((id.clone(), status.0, status.1));
        }
        out.sort_by_key(|(id, _, _)| id.clone());
        out
    }
    pub async fn get_all_providers(&self) -> Vec<ProviderConfig> {
        let mut list: Vec<ProviderConfig> = self
            .stores
            .catalog
            .providers
            .read()
            .await
            .values()
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            b.priority_weight
                .cmp(&a.priority_weight)
                .then(a.id.cmp(&b.id))
        });
        list
    }

    /// Price card in force for a provider model at a request timestamp. The
    /// snapshot is refreshed with the routing catalog, so resolving a bill
    /// never observes a price edit that lands after the request.
    pub async fn price_for(
        &self,
        provider_id: &str,
        model_id: &str,
        at: &str,
    ) -> Option<engine::money::TokenPrices> {
        if provider_id.is_empty() || model_id.is_empty() {
            return None;
        }
        let prices = self.stores.catalog.prices.read().await;
        let versions = prices.get(&(provider_id.to_string(), model_id.to_string()))?;
        versions
            .iter()
            .rev()
            .find(|(effective_from, _)| effective_from.as_str() <= at)
            .map(|(_, prices)| *prices)
    }
    pub async fn egress_proxy_for(
        &self,
        provider: &ProviderConfig,
    ) -> Option<engine::egress::EgressProxy> {
        let proxies = self.stores.proxy.proxies.read().await;
        if let Some(pid) = provider.proxy_id.clone()
            && let Some(proxy) = proxies.get(&pid)
        {
            return Some(proxy.clone());
        }
        let pool_id = provider.proxy_pool_id.clone()?;
        let pools = self.stores.proxy.proxy_pools.read().await;
        let members = pools.get(&pool_id)?;
        if members.is_empty() {
            return None;
        }
        let strategy = self
            .stores
            .proxy
            .pool_strategy
            .read()
            .await
            .get(&pool_id)
            .cloned()
            .unwrap_or_else(|| "round_robin".to_string());
        let active: Vec<&String> = members
            .iter()
            .filter(|id| proxies.contains_key(id.as_str()))
            .collect();
        if active.is_empty() {
            return None;
        }
        let index = if strategy == "round_robin" {
            let mut rotation = self.stores.proxy.pool_rotation.write().await;
            let slot = rotation.entry(pool_id.clone()).or_insert(0);
            let index = (*slot as usize) % active.len();
            *slot = slot.wrapping_add(1);
            index
        } else {
            0
        };
        proxies.get(active[index].as_str()).cloned()
    }

    /// Current prompt/footer cache generation, mixed into response-cache keys.
    pub fn cache_generation(&self) -> u64 {
        self.stores
            .shadow
            .cache_generation
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}
