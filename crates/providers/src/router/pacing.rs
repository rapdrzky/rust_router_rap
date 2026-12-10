use super::RoutingEngine;
use anyhow::Result;
use engine::config::ProviderConfig;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

const KEY_PERSIST_INTERVAL_SECS: i64 = 30;
static KEY_LAST_PERSIST: LazyLock<Mutex<HashMap<String, i64>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
impl RoutingEngine {
    pub async fn upstream_key_for(&self, provider: &ProviderConfig) -> String {
        let has_primary = !provider.api_key.is_empty();
        let rot_len = provider.api_keys.len();
        let pool_len = rot_len + usize::from(has_primary);
        if pool_len == 0 {
            return String::new();
        }
        if pool_len == 1 {
            return if has_primary {
                provider.api_key.clone()
            } else {
                provider.api_keys[0].clone()
            };
        }
        let tick = {
            let mut rot = self.stores.breaker.key_rotation.write().await;
            let stamps = rot
                .entry(provider.id.clone())
                .or_insert_with(|| vec![0; pool_len]);
            stamps.resize(pool_len, 0);
            let (idx, _) = stamps
                .iter()
                .enumerate()
                .min_by_key(|(_, t)| **t)
                .expect("pool_len > 0 guarantees a minimum");
            let next = stamps.iter().max().copied().unwrap_or(0) + 1;
            stamps[idx] = next;
            idx
        };
        let (key, rot_slot) = if !has_primary {
            (provider.api_keys[tick].clone(), Some(tick))
        } else if tick == 0 {
            (provider.api_key.clone(), None)
        } else {
            (provider.api_keys[tick - 1].clone(), Some(tick - 1))
        };
        if let Some(slot) = rot_slot {
            let row_id = {
                let rows = self.stores.breaker.rotation_rows.read().await;
                rows.get(&provider.id)
                    .and_then(|ids| ids.get(slot))
                    .cloned()
            };
            if let Some(row_id) = row_id {
                let now = chrono::Utc::now().timestamp();
                let should_persist = {
                    let mut last = KEY_LAST_PERSIST.lock().unwrap();
                    match last.get(&provider.id) {
                        Some(at) if now - *at < KEY_PERSIST_INTERVAL_SECS => false,
                        _ => {
                            last.insert(provider.id.clone(), now);
                            true
                        }
                    }
                };
                if should_persist {
                    let pool = self.pool.clone();
                    tokio::spawn(async move {
                        let _ = sqlx::query(
                            "UPDATE provider_api_keys SET last_used_at = ? WHERE id = ?",
                        )
                        .bind(now)
                        .bind(row_id)
                        .execute(&*pool)
                        .await;
                    });
                }
            }
        }
        key
    }
    pub async fn admit_provider(&self, provider_id: String, rpm: i64) -> Result<(), String> {
        let mut windows = self.stores.breaker.provider_window.write().await;
        let now = chrono::Utc::now().timestamp();
        let win = windows.entry(provider_id).or_default();
        win.retain(|t| now - *t < 60);
        if win.len() as i64 >= rpm {
            return Err(format!(
                "provider rpm ceiling reached: {}/{} per minute",
                win.len(),
                rpm
            ));
        }
        win.push(now);
        Ok(())
    }
}
