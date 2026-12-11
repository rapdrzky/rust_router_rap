use super::RoutingEngine;
use anyhow::{Result, anyhow};
use engine::config::ProviderConfig;

/// Highest `priority_weight` first, provider id as the deterministic tiebreak.
fn sort_candidates(candidates: &mut [ProviderConfig]) {
    candidates.sort_by(|a, b| {
        b.priority_weight
            .cmp(&a.priority_weight)
            .then(a.id.cmp(&b.id))
    });
}

/// Maps a monotonic cursor onto one member of `group`. `group` is already
/// ordered by weight (all equal here) and by id, so the caller receives a
/// stable, evenly spread index: weights 7/3 yield 7 slots for the first
/// provider and 3 for the second.
fn weighted_index(group: &[ProviderConfig], cursor: u64) -> usize {
    debug_assert!(!group.is_empty(), "weighted_index needs a candidate");
    let total: u64 = group
        .iter()
        .map(|provider| provider.priority_weight.max(1) as u64)
        .sum();
    let mut slot = cursor % total;
    for (idx, provider) in group.iter().enumerate() {
        let weight = provider.priority_weight.max(1) as u64;
        if slot < weight {
            return idx;
        }
        slot -= weight;
    }
    group.len() - 1
}

impl RoutingEngine {
    #[cfg(any(test, feature = "test-support"))]
    pub async fn resolve(&self, model: &str) -> Result<ProviderConfig> {
        self.candidates_for(model)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("no provider serves '{model}'"))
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
            sort_candidates(&mut matches);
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
        sort_candidates(&mut candidates);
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

    /// Primary selection is a deterministic weighted round-robin keyed by the
    /// bare model name, so load spreads across the candidate set in proportion
    /// to `priority_weight` instead of every request pinning the same
    /// provider. `_affinity` is retained in the signature for call sites that
    /// still pass a key id; it no longer influences selection.
    pub async fn resolve_chain_for(
        &self,
        model: &str,
        _affinity: &str,
    ) -> Result<super::ResolvedChain> {
        let mut ordered = self.candidates_for(model).await?;
        if ordered.is_empty() {
            return Err(anyhow!("no provider serves '{model}'"));
        }
        let primary_idx = if ordered.len() > 1 {
            let bare = model.rsplit('/').next().unwrap_or(model);
            let cursor = {
                let mut cursors = self.stores.rotation.cursors.lock().await;
                let cursor = cursors.entry(bare.to_string()).or_insert(0);
                let current = *cursor;
                *cursor = cursor.wrapping_add(1);
                current
            };
            weighted_index(&ordered, cursor)
        } else {
            0
        };
        let primary = ordered.remove(primary_idx);
        ordered.insert(0, primary);
        Ok(super::ResolvedChain { providers: ordered })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(id: &str, weight: i64) -> ProviderConfig {
        ProviderConfig {
            id: id.to_string(),
            name: id.to_string(),
            provider_type: "openai".to_string(),
            api_key: "k".to_string(),
            api_keys: Vec::new(),
            base_url: None,
            priority_weight: weight,
            proxy_id: None,
            proxy_pool_id: None,
            system_prompt: None,
            response_footer: None,
            rpm: None,
            timeout_secs: None,
            custom_headers: Vec::new(),
        }
    }

    async fn engine_with(providers: &[(&str, i64)], model: &str) -> RoutingEngine {
        let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
        let engine = RoutingEngine::new(pool);
        for (id, weight) in providers {
            engine.set_provider_for_test(provider(id, *weight)).await;
        }
        engine
            .set_model_map_for_test(
                providers
                    .iter()
                    .map(|(id, _)| (id.to_string(), model.to_string()))
                    .collect(),
            )
            .await;
        engine
    }

    async fn primary(engine: &RoutingEngine, model: &str) -> String {
        engine
            .resolve_chain(model)
            .await
            .unwrap()
            .providers
            .first()
            .unwrap()
            .id
            .clone()
    }

    #[tokio::test]
    async fn weighted_round_robin_splits_seven_three() {
        let engine = engine_with(&[("a", 7), ("b", 3)], "gpt-x").await;
        let mut counts = std::collections::HashMap::new();
        for _ in 0..10 {
            *counts
                .entry(primary(&engine, "gpt-x").await)
                .or_insert(0usize) += 1;
        }
        assert_eq!(counts.get("a"), Some(&7), "7/3 weights: got {counts:?}");
        assert_eq!(counts.get("b"), Some(&3), "7/3 weights: got {counts:?}");
    }

    #[tokio::test]
    async fn equal_weights_alternate() {
        let engine = engine_with(&[("a", 1), ("b", 1)], "gpt-x").await;
        let mut picked = Vec::new();
        for _ in 0..4 {
            picked.push(primary(&engine, "gpt-x").await);
        }
        assert_eq!(picked, vec!["a", "b", "a", "b"]);
    }

    #[tokio::test]
    async fn rotation_is_deterministic_for_identical_input() {
        let first = engine_with(&[("a", 2), ("b", 1), ("c", 1)], "gpt-x").await;
        let second = engine_with(&[("a", 2), ("b", 1), ("c", 1)], "gpt-x").await;
        for _ in 0..12 {
            assert_eq!(
                primary(&first, "gpt-x").await,
                primary(&second, "gpt-x").await
            );
        }
    }

    #[tokio::test]
    async fn single_candidate_skips_cursor() {
        let engine = engine_with(&[("a", 9)], "gpt-x").await;
        for _ in 0..5 {
            assert_eq!(primary(&engine, "gpt-x").await, "a");
        }
        assert!(
            engine.stores.rotation.cursors.lock().await.is_empty(),
            "a lone candidate must not advance any cursor"
        );
    }
}
