use super::RoutingEngine;
use anyhow::{Result, anyhow};
use engine::config::ProviderConfig;
#[cfg(any(test, feature = "test-support"))]
use rand::Rng;
impl RoutingEngine {
    #[cfg(any(test, feature = "test-support"))]
    pub async fn resolve(&self, model: &str) -> Result<ProviderConfig> {
        let providers = self.stores.catalog.providers.read().await;
        if let Some((prefix, _model_name)) = model.split_once('/') {
            let mut matches: Vec<&ProviderConfig> = providers
                .values()
                .filter(|p| p.name == prefix || p.provider_type == prefix)
                .collect();
            let bare = model.rsplit('/').next().unwrap_or(model);
            if !matches.is_empty() {
                let mut all_disabled = true;
                for p in &matches {
                    if !self.model_is_disabled(p.id.clone(), bare).await {
                        all_disabled = false;
                        break;
                    }
                }
                if all_disabled {
                    return Err(anyhow!(
                        "Model '{bare}' is disabled for the requested provider (enable it in the dashboard)"
                    ));
                }
            }
            let picked = weighted_pick(&mut matches);
            if let Some(p) = picked {
                return Ok(p.clone());
            }
            return Err(anyhow!("No active provider matches the requested prefix"));
        }
        let bare = model.rsplit('/').next().unwrap_or(model);
        let mut candidates: Vec<&ProviderConfig> = {
            let model_map = self.stores.catalog.model_map.read().await;
            providers
                .values()
                .filter(|p| model_map.contains_key(&(p.id.clone(), bare.to_string())))
                .collect()
        };
        if !candidates.is_empty() {
            let picked = weighted_pick(&mut candidates);
            if let Some(p) = picked {
                return Ok(p.clone());
            }
        }
        if self
            .stores
            .catalog
            .disabled_models
            .read()
            .await
            .iter()
            .any(|(_, key)| key == bare)
        {
            return Err(anyhow!(
                "Model '{bare}' is disabled (enable it in the dashboard)"
            ));
        }
        Err(anyhow!(
            "Model '{bare}' is not advertised by any active provider"
        ))
    }
    async fn candidates_for(&self, model: &str) -> Result<Vec<ProviderConfig>> {
        let providers = self.stores.catalog.providers.read().await;
        if let Some((prefix, _model_name)) = model.split_once('/') {
            let mut matches: Vec<ProviderConfig> = providers
                .values()
                .filter(|p| p.name == prefix || p.provider_type == prefix)
                .cloned()
                .collect();
            let bare = model.rsplit('/').next().unwrap_or(model);
            if !matches.is_empty() {
                let mut all_disabled = true;
                for p in &matches {
                    if !self.model_is_disabled(p.id.clone(), bare).await {
                        all_disabled = false;
                        break;
                    }
                }
                if all_disabled {
                    return Err(anyhow!(
                        "Model '{bare}' is disabled for the requested provider (enable it in the dashboard)"
                    ));
                }
            }
            matches.sort_by(|a, b| {
                b.priority_weight
                    .cmp(&a.priority_weight)
                    .then(a.id.cmp(&b.id))
            });
            if matches.is_empty() {
                return Err(anyhow!("No active provider matches the requested prefix"));
            }
            return Ok(matches);
        }
        let bare = model.rsplit('/').next().unwrap_or(model);
        let mut candidates: Vec<ProviderConfig> = {
            let model_map = self.stores.catalog.model_map.read().await;
            providers
                .values()
                .filter(|p| model_map.contains_key(&(p.id.clone(), bare.to_string())))
                .cloned()
                .collect()
        };
        candidates.sort_by(|a, b| {
            b.priority_weight
                .cmp(&a.priority_weight)
                .then(a.id.cmp(&b.id))
        });
        if !candidates.is_empty() {
            return Ok(candidates);
        }
        if self
            .stores
            .catalog
            .disabled_models
            .read()
            .await
            .iter()
            .any(|(_, key)| key == bare)
        {
            return Err(anyhow!(
                "Model '{bare}' is disabled (enable it in the dashboard)"
            ));
        }
        Err(anyhow!(
            "Model '{bare}' is not advertised by any active provider"
        ))
    }
    pub async fn resolve_chain(&self, model: &str) -> Result<super::ResolvedChain> {
        self.resolve_chain_for(model, "anonymous").await
    }

    pub async fn resolve_chain_for(
        &self,
        model: &str,
        affinity: &str,
    ) -> Result<super::ResolvedChain> {
        let mut ordered = self.candidates_for(model).await?;
        if ordered.is_empty() {
            return Err(anyhow!("no provider serves '{model}'"));
        }
        let top_weight = ordered[0].priority_weight;
        let primary_id = ordered
            .iter()
            .filter(|provider| provider.priority_weight == top_weight)
            .max_by_key(|provider| affinity_score(affinity, model, provider))
            .map(|provider| provider.id.clone())
            .ok_or_else(|| anyhow!("no provider serves '{model}'"))?;
        let pos = ordered
            .iter()
            .position(|provider| provider.id == primary_id)
            .expect("affinity pick returned a member of the candidate set");
        let primary = ordered.remove(pos);
        ordered.insert(0, primary);
        Ok(super::ResolvedChain { providers: ordered })
    }
}
fn affinity_score(affinity: &str, model: &str, provider: &ProviderConfig) -> u128 {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(affinity.as_bytes());
    hasher.update(b"|");
    hasher.update(model.as_bytes());
    hasher.update(b"|");
    hasher.update(provider.id.as_bytes());
    let digest = hasher.finalize();
    let base = u64::from_be_bytes(digest[..8].try_into().expect("sha256 is 32 bytes")) as u128;
    base.saturating_mul(provider.priority_weight.max(1) as u128)
}
#[cfg(any(test, feature = "test-support"))]
pub(super) fn weighted_pick<'a>(
    candidates: &mut Vec<&'a ProviderConfig>,
) -> Option<&'a ProviderConfig> {
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by(|a, b| {
        b.priority_weight
            .cmp(&a.priority_weight)
            .then(a.id.cmp(&b.id))
    });
    let top_weight = candidates[0].priority_weight;
    let top_count = candidates
        .iter()
        .take_while(|p| p.priority_weight == top_weight)
        .count();
    let idx = if top_count > 1 {
        rand::rng().random_range(0..top_count)
    } else {
        0
    };
    Some(candidates[idx])
}
