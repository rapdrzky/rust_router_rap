use super::{ActiveRequests, CacheFlights, STATUS_CLIENT_ABORT};
use engine::SharedState;
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
pub(super) struct CacheFlightGuard {
    flights: CacheFlights,
    key: String,
    semaphore: Option<Arc<Semaphore>>,
    permit: Option<OwnedSemaphorePermit>,
}
impl Drop for CacheFlightGuard {
    fn drop(&mut self) {
        self.permit.take();
        // Release our own handle before pruning. What remains is the map's
        // reference, plus one for every queued waiter or successor holding the
        // same semaphore.
        let Some(semaphore) = self.semaphore.take() else {
            return;
        };
        let weak = Arc::downgrade(&semaphore);
        drop(semaphore);
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let flights = self.flights.clone();
        let key = self.key.clone();
        handle.spawn(async move {
            let mut active = flights.lock().await;
            let Some(current) = weak.upgrade() else {
                return;
            };
            // Prune only when the map and this upgrade are the sole references.
            // Removing an entry that a waiter or successor still holds would let
            // a later request build a second semaphore and run alongside it,
            // which breaks single-flight.
            if active
                .get(&key)
                .is_some_and(|entry| Arc::ptr_eq(entry, &current))
                && Arc::strong_count(&current) == 2
            {
                active.remove(&key);
            }
        });
    }
}
pub(super) async fn acquire_cache_flight(flights: &CacheFlights, key: &str) -> CacheFlightGuard {
    let semaphore = {
        let mut active = flights.lock().await;
        // Entries left behind by a drop that raced a new waiter are pruned here;
        // only semaphores nothing else references are removable.
        active.retain(|_, semaphore| Arc::strong_count(semaphore) > 1);
        active
            .entry(key.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(1)))
            .clone()
    };
    let permit = semaphore
        .clone()
        .acquire_owned()
        .await
        .expect("cache semaphore is never closed");
    CacheFlightGuard {
        flights: flights.clone(),
        key: key.to_string(),
        semaphore: Some(semaphore),
        permit: Some(permit),
    }
}
pub(super) struct ReleaseGuard {
    pub(super) policy: Option<engine::auth::KeyInfo>,
    pub(super) quota_lease: Option<Arc<engine::auth::QuotaLease>>,
}
impl Drop for ReleaseGuard {
    fn drop(&mut self) {
        if let Some(k) = &self.policy {
            let id = k.id.clone();
            let took_concurrency = k.concurrency.is_some();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    if took_concurrency {
                        engine::auth::release_request(id).await;
                    }
                });
            }
        }
        // The quota slot lives until the usage writer commits the row that
        // carries this lease. Dropping the last lease releases it.
        self.quota_lease.take();
    }
}
#[allow(dead_code)]
#[derive(Clone)]
pub(super) struct KeepAlive {
    pub(super) flight: Option<Arc<CacheFlightGuard>>,
    pub(super) release: Option<Arc<ReleaseGuard>>,
}
pub(super) struct ActiveRequestGuard {
    pub(super) tracker: ActiveRequests,
    pub(super) id: u64,
}
impl Drop for ActiveRequestGuard {
    fn drop(&mut self) {
        let tracker = self.tracker.clone();
        let id = self.id;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut active = tracker.write().await;
                if let Some(pos) = active.iter().position(|a| a.id == id) {
                    active.remove(pos);
                    drop(active);
                    engine::domain::events::publish_active();
                }
            });
        }
    }
}
pub(super) type CapturedUsage = Arc<tokio::sync::Mutex<Option<crate::providers::UsageTokens>>>;
pub(super) type CapturedTtft = Arc<std::sync::Mutex<super::TtftSample>>;
pub(super) struct StreamLogGuard {
    pub(super) pool: SharedState,
    pub(super) model_req: String,
    pub(super) model_act: String,
    pub(super) provider: String,
    pub(super) provider_id: String,
    pub(super) engine: std::sync::Arc<crate::router::RoutingEngine>,
    pub(super) client_name: String,
    pub(super) connection: Option<String>,
    pub(super) client_ip: Option<String>,
    pub(super) user_ip: Option<String>,
    pub(super) key_id: Option<String>,
    pub(super) key_masked: Option<String>,
    pub(super) is_stream: bool,
    pub(super) tag: Option<String>,
    pub(super) start: std::time::Instant,
    pub(super) ttft: CapturedTtft,
    pub(super) captured: Option<CapturedUsage>,
    pub(super) usage_probe: Option<crate::providers::UsageProbe>,
    pub(super) fallback: crate::providers::UsageTokens,
    pub(super) estimated_prompt: i64,
    pub(super) completion_chars: Option<Arc<std::sync::atomic::AtomicUsize>>,
    pub(super) usage_estimated: bool,
    pub(super) quota_lease: Option<Arc<engine::auth::QuotaLease>>,
    pub(super) upstream_error: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) logged: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl StreamLogGuard {
    pub(super) fn disarm(&self) {
        self.logged.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}
impl Drop for StreamLogGuard {
    fn drop(&mut self) {
        if self.logged.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let usage = match &self.captured {
            Some(cell) => cell.try_lock().ok().and_then(|g| *g),
            None => None,
        }
        .or_else(|| {
            self.usage_probe
                .as_ref()
                .and_then(|cell| cell.try_lock().ok().and_then(|g| *g))
        });
        let upstream_failed = self
            .upstream_error
            .load(std::sync::atomic::Ordering::SeqCst);
        let had_usage = usage.is_some();
        let mut usage_estimated = false;
        let mut tokens = match usage {
            Some(tokens) => tokens,
            None => {
                usage_estimated = self.usage_estimated;
                self.fallback
            }
        };
        if tokens.prompt <= 0 {
            tokens.prompt = self.estimated_prompt;
            usage_estimated |= tokens.prompt > 0;
        }
        if tokens.completion <= 0
            && let Some(chars) = &self.completion_chars
        {
            let chars = chars.load(std::sync::atomic::Ordering::Relaxed);
            tokens.completion = engine::tokens::estimate_chars(chars);
            usage_estimated |= tokens.completion > 0;
        }
        let (status, error_message) = if had_usage {
            (200, None)
        } else if upstream_failed {
            (502, Some("upstream stream error"))
        } else {
            (STATUS_CLIENT_ABORT, Some("client aborted"))
        };
        let latency = self.start.elapsed().as_millis() as i64;
        let ttft_ms = self.ttft.lock().ok().and_then(|g| super::ttft_ms(*g));
        let pool = self.pool.clone();
        let model_req = self.model_req.clone();
        let model_act = self.model_act.clone();
        let provider = self.provider.clone();
        let client_name = self.client_name.clone();
        let client_ip = self.client_ip.clone();
        let user_ip = self.user_ip.clone();
        let connection = self.connection.clone();
        let key_id = self.key_id.clone();
        let key_masked = self.key_masked.clone();
        let is_stream = self.is_stream;
        let engine = self.engine.clone();
        let provider_id = self.provider_id.clone();
        let tag = self.tag.clone();
        let quota_lease = self.quota_lease.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = super::usage::log_usage(
                    &pool,
                    super::usage::UsageRecord {
                        engine: engine.clone(),
                        model_requested: model_req,
                        model_actual: model_act,
                        provider_name: provider,
                        provider_id: Some(provider_id.clone()),
                        tokens,
                        usage_estimated,
                        quota_lease,
                        latency_ms: latency,
                        ttft_ms,
                        status_code: status,
                        error_message: error_message.map(str::to_string),
                        client_name,
                        key_id,
                        key_masked,
                        client_ip,
                        user_ip,
                        connection,
                        is_stream,
                        tag,
                        attempts: None,
                    },
                )
                .await;
                if status == 502 {
                    engine.record_failure(provider_id).await;
                }
            });
        }
    }
}
#[cfg(test)]
mod cache_flight_tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Mutex;
    #[tokio::test]
    async fn concurrent_waiters_do_not_poll_or_run_together() {
        let flights: CacheFlights = Arc::new(Mutex::new(HashMap::new()));
        let first = acquire_cache_flight(&flights, "same-key").await;
        let entered = Arc::new(AtomicUsize::new(0));
        let mut waiters = Vec::new();
        for _ in 0..8 {
            let flights = flights.clone();
            let entered = entered.clone();
            waiters.push(tokio::spawn(async move {
                let _guard = acquire_cache_flight(&flights, "same-key").await;
                entered.fetch_add(1, Ordering::SeqCst);
            }));
        }
        tokio::task::yield_now().await;
        assert_eq!(entered.load(Ordering::SeqCst), 0);
        drop(first);
        for waiter in waiters {
            waiter.await.unwrap();
        }
        assert_eq!(entered.load(Ordering::SeqCst), 8);
    }

    #[tokio::test]
    async fn cleanup_does_not_split_a_flight_a_waiter_still_holds() {
        let flights: CacheFlights = Arc::new(Mutex::new(HashMap::new()));
        let first = acquire_cache_flight(&flights, "same-key").await;
        let (acquired_tx, acquired_rx) = tokio::sync::oneshot::channel();
        let waiter = tokio::spawn({
            let flights = flights.clone();
            async move {
                let guard = acquire_cache_flight(&flights, "same-key").await;
                let _ = acquired_tx.send(());
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                drop(guard);
            }
        });
        // Let the waiter clone the semaphore and queue on its permit.
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        drop(first);
        acquired_rx.await.unwrap();
        // The waiter now owns the permit, so a successor must queue on the same
        // semaphore instead of running beside it on a recreated one.
        let mut successor = tokio::spawn({
            let flights = flights.clone();
            async move { acquire_cache_flight(&flights, "same-key").await }
        });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut successor)
                .await
                .is_err(),
            "successor ran while the waiter still held the flight"
        );
        waiter.await.unwrap();
        successor.await.unwrap();
    }
}
