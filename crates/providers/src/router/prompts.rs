use super::RoutingEngine;
impl RoutingEngine {
    pub(super) async fn model_is_disabled(&self, provider_id: String, key: &str) -> bool {
        self.stores
            .catalog
            .disabled_models
            .read()
            .await
            .contains(&(provider_id, key.to_string()))
    }
    pub async fn provider_prompt_for(&self, provider_id: String) -> Option<String> {
        self.stores
            .catalog
            .providers
            .read()
            .await
            .get(&provider_id)
            .and_then(|p| p.system_prompt.clone())
            .filter(|p| !p.trim().is_empty())
    }
    pub async fn system_prompt_for(
        &self,
        provider_id: String,
        upstream_model: &str,
    ) -> Option<String> {
        self.stores
            .footer
            .injections
            .read()
            .await
            .get(&(provider_id, upstream_model.to_string()))
            .cloned()
            .filter(|p| !p.trim().is_empty())
    }
    pub async fn response_footer_for(
        &self,
        provider_id: String,
        upstream_model: Option<&str>,
        api_key_id: Option<String>,
    ) -> Option<String> {
        if let Some(kid) = &api_key_id
            && let Some(footer) = self.stores.footer.api_key_footers.read().await.get(kid)
        {
            return Some(footer.clone());
        }
        if let Some(kid) = &api_key_id
            && let Some(model) = upstream_model
            && let Some(o) = self
                .stores
                .prompt
                .key_catalog_overrides
                .read()
                .await
                .get(kid)
                .and_then(|m| m.get(&(provider_id.clone(), model.to_string())))
            && let Some(f) = o.response_footer.clone().filter(|x| !x.trim().is_empty())
        {
            return Some(f);
        }
        if let Some(model) = upstream_model
            && let Some(footer) = self
                .stores
                .footer
                .footers
                .read()
                .await
                .get(&(provider_id.clone(), model.to_string()))
        {
            return Some(footer.clone());
        }
        if let Some(footer) = self.provider_footer_for(provider_id).await {
            return Some(footer);
        }
        self.stores.footer.footer_default.read().await.clone()
    }
    pub async fn provider_footer_for(&self, provider_id: String) -> Option<String> {
        self.stores
            .catalog
            .providers
            .read()
            .await
            .get(&provider_id)
            .and_then(|p| p.response_footer.clone())
            .filter(|f| !f.trim().is_empty())
    }
    pub async fn global_footer(&self) -> Option<String> {
        self.stores.footer.footer_default.read().await.clone()
    }
    pub async fn api_key_footer_for(&self, api_key_id: String) -> Option<String> {
        self.stores
            .footer
            .api_key_footers
            .read()
            .await
            .get(&api_key_id)
            .cloned()
    }
    pub async fn library_prompts(&self) -> Vec<(String, String)> {
        self.stores.prompt.prompt_library.read().await.clone()
    }
    pub async fn footer_texts(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        out.extend(self.stores.footer.footer_default.read().await.clone());
        out.extend(
            self.stores
                .catalog
                .providers
                .read()
                .await
                .values()
                .filter_map(|p| p.response_footer.clone()),
        );
        out.extend(self.stores.footer.footers.read().await.values().cloned());
        out.extend(
            self.stores
                .footer
                .api_key_footers
                .read()
                .await
                .values()
                .cloned(),
        );
        out.retain(|f| !f.trim().is_empty());
        out.sort();
        out.dedup();
        out
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn set_injection_for_test(&self, provider_id: String, model: &str, prompt: &str) {
        self.stores
            .footer
            .injections
            .write()
            .await
            .insert((provider_id, model.to_string()), prompt.to_string());
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn set_global_footer_for_test(&self, footer: Option<&str>) {
        *self.stores.footer.footer_default.write().await = footer.map(|f| f.to_string());
    }
}
