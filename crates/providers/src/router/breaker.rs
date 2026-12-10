use super::RoutingEngine;
#[derive(Debug, Default, Clone)]
pub(super) struct BreakerState {
    pub(super) consecutive_failures: u32,
    pub(super) open_until: Option<std::time::Instant>,
    pub(super) half_open_probe: bool,
    /// When the current probe started. `half_open_probe` alone has no
    /// expiry, so a probe cancelled before it reports (client disconnect,
    /// total request timeout) would block the provider forever. The probe
    /// must be abandoned once it outlives a generous bound.
    pub(super) probe_started_at: Option<std::time::Instant>,
}
const BREAKER_THRESHOLD_KEY: &str = "breaker_threshold";
const BREAKER_COOLDOWN_KEY: &str = "breaker_cooldown_secs";
/// How long a half-open probe may live before it is considered abandoned.
/// Longer than any configured request timeout, so a healthy slow provider
/// is never re-probed while its own request is still in flight.
const BREAKER_PROBE_BUDGET: std::time::Duration = std::time::Duration::from_secs(120);
impl RoutingEngine {
    async fn breaker_threshold(&self) -> u32 {
        store::gateway_settings::resolve_i64(&self.pool, BREAKER_THRESHOLD_KEY)
            .await
            .max(1) as u32
    }
    async fn breaker_cooldown(&self) -> std::time::Duration {
        std::time::Duration::from_secs(
            store::gateway_settings::resolve_i64(&self.pool, BREAKER_COOLDOWN_KEY)
                .await
                .max(1) as u64,
        )
    }
    pub async fn allow_request(&self, provider_id: String) -> bool {
        let now = std::time::Instant::now();
        let mut breakers = self.stores.breaker.breakers.write().await;
        let state = breakers.entry(provider_id.clone()).or_default();
        if let Some(until) = state.open_until {
            if now < until {
                return false;
            }
            if state.half_open_probe {
                // A probe that never reports (client disconnect, total
                // request timeout) must not block the provider forever.
                let stale = state
                    .probe_started_at
                    .is_none_or(|started| now.duration_since(started) >= BREAKER_PROBE_BUDGET);
                if !stale {
                    return false;
                }
                tracing::warn!(
                    "Abandoning half-open probe for provider id={provider_id}: exceeded {:?}",
                    BREAKER_PROBE_BUDGET
                );
            }
            state.half_open_probe = true;
            state.probe_started_at = Some(now);
            return true;
        }
        true
    }
    pub async fn record_failure(&self, provider_id: String) {
        let threshold = self.breaker_threshold().await;
        let cooldown = self.breaker_cooldown().await;
        let now = std::time::Instant::now();
        let (opened, failures) = {
            let mut breakers = self.stores.breaker.breakers.write().await;
            let state = breakers.entry(provider_id.clone()).or_default();
            state.consecutive_failures += 1;
            if state.half_open_probe {
                state.half_open_probe = false;
                state.open_until = Some(now + cooldown);
                (true, state.consecutive_failures)
            } else if state.consecutive_failures >= threshold {
                state.open_until = Some(now + cooldown);
                tracing::warn!(
                    "Circuit OPEN for provider id={provider_id} after {} consecutive failures (cooldown {:?})",
                    state.consecutive_failures,
                    cooldown
                );
                (true, state.consecutive_failures)
            } else {
                (false, 0)
            }
        };
        if opened {
            let unix = chrono::Utc::now().timestamp() + cooldown.as_secs() as i64;
            self.persist_open(provider_id.clone(), unix).await;
            let notification = store::notifications::NewNotification::new(
                "provider",
                store::notifications::SEV_WARN,
                "Provider paused",
                format!(
                    "Provider {provider_id} opened its circuit breaker after {failures} consecutive \
                     failures. Cooldown {}s.",
                    cooldown.as_secs()
                ),
            )
            .link("providers")
            .meta(serde_json::json!({
                "provider_id": provider_id,
                "failures": failures,
                "cooldown_secs": cooldown.as_secs(),
            }));
            if let Err(e) = store::notifications::create(self.pool.as_ref(), &notification).await {
                tracing::warn!("breaker notification failed: {e}");
            }
        }
    }
    pub async fn record_success(&self, provider_id: String) {
        let was_open = {
            let mut breakers = self.stores.breaker.breakers.write().await;
            let state = breakers.entry(provider_id.clone()).or_default();
            if state.half_open_probe || state.open_until.is_some() {
                tracing::info!(
                    "Circuit CLOSED for provider id={provider_id} (probe or recovery succeeded)"
                );
            }
            let was = state.half_open_probe || state.open_until.is_some();
            *state = BreakerState::default();
            was
        };
        if was_open {
            let notify_id = provider_id.clone();
            self.clear_persisted_open(provider_id).await;
            let notification = store::notifications::NewNotification::new(
                "provider",
                store::notifications::SEV_SUCCESS,
                "Provider recovered",
                format!(
                    "Provider {notify_id} closed its circuit breaker and accepts requests again."
                ),
            )
            .link("providers")
            .meta(serde_json::json!({ "provider_id": notify_id }));
            if let Err(e) = store::notifications::create(self.pool.as_ref(), &notification).await {
                tracing::warn!("breaker recovery notification failed: {e}");
            }
        }
    }
    async fn persist_open(&self, provider_id: String, open_until_unix: i64) {
        let _ = sqlx::query(
            "INSERT INTO breaker_state (provider_id, open_until) VALUES (?, ?) \
             ON CONFLICT(provider_id) DO UPDATE SET open_until = excluded.open_until",
        )
        .bind(provider_id)
        .bind(open_until_unix)
        .execute(&*self.pool)
        .await;
    }
    async fn clear_persisted_open(&self, provider_id: String) {
        let _ = sqlx::query("DELETE FROM breaker_state WHERE provider_id = ?")
            .bind(provider_id)
            .execute(&*self.pool)
            .await;
    }
    pub async fn load_breaker_state(&self) {
        let now = chrono::Utc::now().timestamp();
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT provider_id, open_until FROM breaker_state WHERE open_until > ?",
        )
        .bind(now)
        .fetch_all(&*self.pool)
        .await
        .unwrap_or_default();
        if rows.is_empty() {
            return;
        }
        let mut breakers = self.stores.breaker.breakers.write().await;
        for (pid, until) in rows {
            let state = breakers.entry(pid.clone()).or_default();
            let remain = std::time::Duration::from_secs(((until - now).max(0)) as u64);
            state.open_until = Some(std::time::Instant::now() + remain);
            tracing::info!("Restored open circuit for provider id={pid} ({remain:?} remaining)");
        }
    }
    pub async fn end_probe(&self, provider_id: String) {
        let mut breakers = self.stores.breaker.breakers.write().await;
        if let Some(state) = breakers.get_mut(&provider_id) {
            state.half_open_probe = false;
            state.probe_started_at = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests force the default threshold rather than resolving it per case.
    const BREAKER_THRESHOLD: u32 = 3;

    async fn engine() -> RoutingEngine {
        let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
        sqlx::query(
            "CREATE TABLE breaker_state (provider_id TEXT PRIMARY KEY, open_until INTEGER NOT NULL)",
        )
        .execute(&*pool)
        .await
        .unwrap();
        RoutingEngine::new(pool)
    }

    async fn open_breaker(engine: &RoutingEngine, id: &str) {
        let mut breakers = engine.stores.breaker.breakers.write().await;
        let s = breakers.entry(id.to_string()).or_default();
        s.open_until = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        s.half_open_probe = true;
    }

    #[tokio::test]
    async fn breaker_opens_after_threshold() {
        let engine = engine().await;
        for _ in 0..(BREAKER_THRESHOLD - 1) {
            engine.record_failure("1".to_string()).await;
        }
        assert!(
            engine.allow_request("1".to_string()).await,
            "below threshold must stay closed"
        );
        engine.record_failure("1".to_string()).await;
        assert!(
            !engine.allow_request("1".to_string()).await,
            "at threshold breaker must open"
        );
        engine.record_success("1".to_string()).await;
        assert!(engine.allow_request("1".to_string()).await);
    }

    #[tokio::test]
    async fn breaker_half_open_admits_single_probe() {
        let engine = engine().await;
        for _ in 0..BREAKER_THRESHOLD {
            engine.record_failure("1".to_string()).await;
        }
        assert!(!engine.allow_request("1".to_string()).await);
        open_breaker(&engine, "1").await;
        assert!(
            engine.allow_request("1".to_string()).await,
            "lapsed cooldown admits probe"
        );
        assert!(
            !engine.allow_request("1".to_string()).await,
            "second request while probing rejected"
        );
        engine.record_success("1".to_string()).await;
        assert!(engine.allow_request("1".to_string()).await);
        open_breaker(&engine, "1").await;
        assert!(engine.allow_request("1".to_string()).await);
        engine.record_failure("1".to_string()).await;
        assert!(
            !engine.allow_request("1".to_string()).await,
            "failed probe re-opens"
        );
    }

    #[tokio::test]
    async fn stale_half_open_probe_is_abandoned() {
        let engine = engine().await;
        for _ in 0..BREAKER_THRESHOLD {
            engine.record_failure("1".to_string()).await;
        }
        {
            let mut breakers = engine.stores.breaker.breakers.write().await;
            let s = breakers.get_mut(&"1".to_string()).unwrap();
            s.open_until = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
            s.half_open_probe = true;
            s.probe_started_at = Some(
                std::time::Instant::now()
                    - BREAKER_PROBE_BUDGET
                    - std::time::Duration::from_secs(1),
            );
        }
        assert!(
            engine.allow_request("1".to_string()).await,
            "an abandoned probe must not block the provider forever"
        );
        assert!(
            !engine.allow_request("1".to_string()).await,
            "only one probe may be admitted after abandonment"
        );
    }

    #[tokio::test]
    async fn fresh_half_open_probe_still_rejects_others() {
        let engine = engine().await;
        for _ in 0..BREAKER_THRESHOLD {
            engine.record_failure("1".to_string()).await;
        }
        {
            let mut breakers = engine.stores.breaker.breakers.write().await;
            let s = breakers.get_mut(&"1".to_string()).unwrap();
            s.open_until = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
            s.half_open_probe = true;
            s.probe_started_at = Some(std::time::Instant::now());
        }
        assert!(
            !engine.allow_request("1".to_string()).await,
            "a live probe still gates"
        );
    }

    #[tokio::test]
    async fn breaker_open_is_persisted_and_closed_clears() {
        let engine = engine().await;
        engine.record_failure("7".to_string()).await;
        engine.record_failure("7".to_string()).await;
        engine.record_failure("7".to_string()).await;
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM breaker_state WHERE provider_id = ?")
            .bind("7")
            .fetch_one(&*engine.pool)
            .await
            .unwrap();
        assert_eq!(n, 1, "an open breaker must be mirrored to SQLite");
        engine.record_success("7".to_string()).await;
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM breaker_state WHERE provider_id = ?")
            .bind("7")
            .fetch_one(&*engine.pool)
            .await
            .unwrap();
        assert_eq!(n, 0, "a closed breaker must clear its mirror");
    }
}
