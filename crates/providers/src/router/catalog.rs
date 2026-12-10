use super::KeyCatalogOverride;
use super::RoutingEngine;
impl RoutingEngine {
    pub async fn map_model(&self, provider_id: String, model: &str) -> Option<String> {
        let own_prefix = {
            let providers = self.stores.catalog.providers.read().await;
            providers.get(&provider_id).map(|p| format!("{}/", p.name))
        };
        let mut candidates: Vec<String> = Vec::new();
        if !candidates.contains(&model.to_string()) {
            candidates.push(model.to_string());
        }
        if let Some(prefix) = &own_prefix
            && let Some(rest) = model.strip_prefix(prefix)
            && !candidates.contains(&rest.to_string())
        {
            candidates.push(rest.to_string());
        }
        if let Some((_, rest)) = model.split_once('/')
            && !candidates.contains(&rest.to_string())
        {
            candidates.push(rest.to_string());
        }
        let model_map = self.stores.catalog.model_map.read().await;
        let clones = self.stores.catalog.clones.read().await;
        let mut suffix_hits: Vec<String> = Vec::new();
        for cand in &candidates {
            if clones.contains_key(&(provider_id.clone(), cand.clone())) {
                continue;
            }
            for (pid, key) in model_map.keys() {
                if *pid == provider_id
                    && key != cand
                    && key.ends_with(cand.as_str())
                    && (key.len() == cand.len() + 1
                        || key.as_bytes()[key.len() - cand.len() - 1] == b'/')
                {
                    suffix_hits.push(key.clone());
                }
            }
        }
        drop(model_map);
        drop(clones);
        for hit in &suffix_hits {
            tracing::debug!(
                "map_model suffix hit: provider={} candidate-source='{}' -> key='{}'",
                provider_id,
                model,
                hit
            );
        }
        for hit in suffix_hits {
            if !candidates.contains(&hit) {
                candidates.push(hit);
            }
        }
        if !candidates.contains(&model.to_string()) {
            candidates.push(model.to_string());
        }
        let model_map = self.stores.catalog.model_map.read().await;
        for cand in &candidates {
            if let Some(upstream) = model_map.get(&(provider_id.clone(), cand.clone())) {
                return Some(upstream.clone());
            }
        }
        None
    }
    pub async fn model_context_for(&self, provider_id: String, model: &str) -> Option<i64> {
        self.stores
            .catalog
            .context_lengths
            .read()
            .await
            .get(&(provider_id, model.to_string()))
            .copied()
    }
    pub async fn key_override_for(
        &self,
        key_id: String,
        provider_id: String,
        model_id: &str,
    ) -> Option<KeyCatalogOverride> {
        self.stores
            .prompt
            .key_catalog_overrides
            .read()
            .await
            .get(&key_id)?
            .get(&(provider_id, model_id.to_string()))
            .cloned()
    }
    pub async fn clone_name_for(&self, provider_id: String, requested: &str) -> Option<String> {
        let own_prefix = {
            let providers = self.stores.catalog.providers.read().await;
            providers.get(&provider_id).map(|p| format!("{}/", p.name))
        };
        let mut candidates: Vec<String> = vec![requested.to_string()];
        if let Some(prefix) = &own_prefix
            && let Some(rest) = requested.strip_prefix(prefix)
        {
            candidates.push(rest.to_string());
        }
        if let Some((_, rest)) = requested.split_once('/') {
            candidates.push(rest.to_string());
        }
        let clones = self.stores.catalog.clones.read().await;
        let model_map = self.stores.catalog.model_map.read().await;
        candidates.into_iter().find(|cand| {
            let key = (provider_id.clone(), cand.clone());
            match clones.get(&key) {
                Some(source) => model_map.get(&key) == Some(source),
                None => false,
            }
        })
    }
    pub async fn key_alias_resolve(&self, key_id: String, requested: &str) -> Option<String> {
        let providers = self.stores.catalog.providers.read().await;
        let overrides = self.stores.prompt.key_catalog_overrides.read().await;
        let map = overrides.get(&key_id)?;
        let req_tail = requested.rsplit('/').next().unwrap_or(requested);
        for ((pid, model_id), ov) in map {
            let Some(alias) = ov.alias.as_deref() else {
                continue;
            };
            let alias = alias.trim();
            if alias.is_empty() {
                continue;
            }
            let alias_tail = alias.rsplit('/').next().unwrap_or(alias);
            if (alias == requested || alias == req_tail || alias_tail == req_tail)
                && let Some(p) = providers.get(pid)
            {
                return Some(format!("{}/{}", p.name, model_id));
            }
        }
        None
    }
    pub async fn catalog_snapshot(&self) -> Vec<super::CatalogEntry> {
        let providers = self.stores.catalog.providers.read().await.clone();
        let model_map = self.stores.catalog.model_map.read().await.clone();
        let clones = self.stores.catalog.clones.read().await.clone();
        let injections = self.stores.footer.injections.read().await.clone();
        let footers = self.stores.footer.footers.read().await.clone();
        let display = self.stores.catalog.display_names.read().await.clone();
        let mut seen: std::collections::HashSet<(String, String)> =
            std::collections::HashSet::new();
        let mut out = Vec::new();
        for ((pid, key), value) in model_map.iter() {
            let key_tail = key.rsplit('/').next().unwrap_or(key);
            let val_tail = value.rsplit('/').next().unwrap_or(value);
            if key_tail != val_tail {
                continue;
            }
            if !seen.insert((pid.clone(), value.clone())) {
                continue;
            }
            let provider_name = providers
                .get(pid)
                .map(|p| p.name.clone())
                .unwrap_or_default();
            out.push(super::CatalogEntry {
                provider_id: pid.clone(),
                provider_name,
                model_id: value.clone(),
                display_name: display.get(&(pid.clone(), value.clone())).cloned(),
                system_prompt: injections.get(&(pid.clone(), value.clone())).cloned(),
                response_footer: footers.get(&(pid.clone(), value.clone())).cloned(),
                clone_of: None,
            });
        }
        for ((pid, name), source) in clones.iter() {
            if model_map.get(&(pid.clone(), name.clone())) != Some(source) {
                continue;
            }
            let provider_name = providers
                .get(pid)
                .map(|p| p.name.clone())
                .unwrap_or_default();
            out.push(super::CatalogEntry {
                provider_id: pid.clone(),
                provider_name,
                model_id: name.clone(),
                display_name: Some(name.clone()),
                system_prompt: injections.get(&(pid.clone(), name.clone())).cloned(),
                response_footer: footers.get(&(pid.clone(), name.clone())).cloned(),
                clone_of: Some(source.clone()),
            });
        }
        out.sort_by(|a, b| {
            a.provider_name
                .cmp(&b.provider_name)
                .then(a.model_id.cmp(&b.model_id))
        });
        out
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn set_model_map_for_test(&self, entries: Vec<(String, String)>) {
        let mut map = self.stores.catalog.model_map.write().await;
        map.clear();
        for (pid, mid) in entries {
            let bare = mid.rsplit('/').next().unwrap_or(&mid).to_string();
            map.entry((pid.clone(), mid.clone()))
                .or_insert_with(|| mid.clone());
            map.entry((pid, bare)).or_insert(mid);
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn set_provider_for_test(&self, p: engine::config::ProviderConfig) {
        self.stores
            .catalog
            .providers
            .write()
            .await
            .insert(p.id.clone(), p);
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn set_alias_for_test(&self, provider_id: String, model: &str, alias: &str) {
        let mut map = self.stores.catalog.model_map.write().await;
        map.insert((provider_id.clone(), model.to_string()), model.to_string());
        map.insert((provider_id.clone(), alias.to_string()), model.to_string());
        let tail = alias.rsplit('/').next().unwrap_or(alias).to_string();
        map.insert((provider_id.clone(), tail), model.to_string());
    }
}
