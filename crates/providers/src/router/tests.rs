use super::*;
use engine::SharedState;
use std::time::{Duration, Instant};

fn p(id: &str, name: &str, weight: i64) -> ProviderConfig {
    ProviderConfig {
        id: id.to_string(),
        name: name.to_string(),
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

/// One connection per pool: `sqlite::memory:` databases are per connection,
/// and every test asserts on rows this same pool wrote.
async fn pool() -> SharedState {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("in-memory sqlite");
    for ddl in [
        "CREATE TABLE gateway_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        "CREATE TABLE breaker_state (provider_id TEXT PRIMARY KEY, open_until INTEGER NOT NULL)",
        "CREATE TABLE notifications (id TEXT PRIMARY KEY, ts DATETIME NOT NULL, kind TEXT NOT NULL, \
         severity TEXT NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL DEFAULT '', link TEXT, \
         meta_json TEXT NOT NULL DEFAULT '{}', read_at DATETIME)",
    ] {
        sqlx::query(ddl).execute(&pool).await.expect("schema");
    }
    std::sync::Arc::new(pool)
}

async fn engine() -> RoutingEngine {
    RoutingEngine::new(pool().await)
}

/// Move a persisted cooldown into the past so the next request is the
/// half-open probe, without sleeping for the configured cooldown.
async fn lapse_cooldown(engine: &RoutingEngine, id: &str) {
    let mut breakers = engine.stores.breaker.breakers.write().await;
    let state = breakers.get_mut(id).expect("provider has breaker state");
    state.open_until = Some(Instant::now() - Duration::from_secs(1));
    state.half_open_probe = false;
}

#[tokio::test]
async fn breaker_opens_after_three_consecutive_failures() {
    let engine = engine().await;
    for _ in 0..2 {
        engine.record_failure("p1".to_string()).await;
        assert!(
            engine.allow_request("p1".to_string()).await,
            "below the threshold the breaker must stay closed"
        );
    }
    engine.record_failure("p1".to_string()).await;
    assert!(
        !engine.allow_request("p1".to_string()).await,
        "the third consecutive failure must open the breaker"
    );
    let status = engine.breaker_status_for_all().await;
    let (_, state, remaining) = status
        .iter()
        .find(|(id, _, _)| id == "p1")
        .expect("breaker state is reported");
    assert_eq!(*state, "open");
    assert!(remaining.is_some(), "an open breaker reports a cooldown");
    let persisted: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM breaker_state WHERE provider_id = ?")
            .bind("p1")
            .fetch_one(&*engine.pool)
            .await
            .unwrap();
    assert_eq!(persisted, 1, "an open breaker is mirrored to SQLite");
}

#[tokio::test]
async fn half_open_probe_success_closes_breaker() {
    let engine = engine().await;
    for _ in 0..3 {
        engine.record_failure("p1".to_string()).await;
    }
    assert!(!engine.allow_request("p1".to_string()).await);
    lapse_cooldown(&engine, "p1").await;
    assert!(
        engine.allow_request("p1".to_string()).await,
        "a lapsed cooldown admits exactly one probe"
    );
    assert!(
        !engine.allow_request("p1".to_string()).await,
        "a second request while probing is rejected"
    );
    engine.record_success("p1".to_string()).await;
    assert!(
        engine.allow_request("p1".to_string()).await,
        "a successful probe must close the breaker"
    );
    let status = engine.breaker_status_for_all().await;
    assert!(
        status
            .iter()
            .all(|(id, state, _)| id != "p1" || *state == "closed"),
        "breaker must report closed after recovery, got {status:?}"
    );
}

#[tokio::test]
async fn unknown_model_is_rejected_with_a_clear_error() {
    let engine = engine().await;
    engine.set_provider_for_test(p("1", "alpha", 10)).await;
    engine.set_provider_for_test(p("2", "beta", 1)).await;
    engine.set_model_map_for_test(Vec::new()).await;

    let Err(err) = engine.resolve_chain_for("unknown-model", "anonymous").await else {
        panic!("an unadvertised model must not resolve");
    };
    let message = err.to_string();
    assert!(
        message.contains("unknown-model") && message.contains("not advertised"),
        "the error must name the model and why it has no route, got: {message}"
    );

    let Err(err) = engine
        .resolve_chain_for("ghost-prefix/model", "anonymous")
        .await
    else {
        panic!("an unknown provider prefix must not resolve");
    };
    assert!(
        !err.to_string().is_empty(),
        "an unknown prefix must produce a descriptive error"
    );
}

#[tokio::test]
async fn disabled_model_is_rejected() {
    let engine = engine().await;
    engine.set_provider_for_test(p("1", "alpha", 1)).await;
    engine.set_provider_for_test(p("2", "beta", 1)).await;
    engine.set_model_map_for_test(Vec::new()).await;
    engine
        .stores
        .catalog
        .disabled_models
        .write()
        .await
        .insert(("2".to_string(), "blocked".to_string()));

    let Err(err) = engine.resolve_chain_for("blocked", "anonymous").await else {
        panic!("a disabled model must not resolve");
    };
    assert!(
        err.to_string().to_lowercase().contains("disabled"),
        "the error must explain the model is disabled, got: {err}"
    );

    let Err(err) = engine.resolve_chain_for("beta/blocked", "anonymous").await else {
        panic!("a disabled model must not resolve through its prefix either");
    };
    assert!(
        err.to_string().to_lowercase().contains("disabled"),
        "the prefixed error must explain the model is disabled, got: {err}"
    );
}

#[tokio::test]
async fn explicit_prefix_is_respected() {
    let engine = engine().await;
    engine.set_provider_for_test(p("1", "alpha", 1)).await;
    engine.set_provider_for_test(p("2", "beta", 100)).await;

    let chain = engine
        .resolve_chain_for("alpha/mistral", "anonymous")
        .await
        .expect("the alpha prefix resolves even without a catalog listing");
    assert_eq!(
        chain.providers.len(),
        1,
        "an explicit prefix must not leak to other providers"
    );
    assert_eq!(chain.providers[0].id, "1");
    assert_eq!(chain.providers[0].name, "alpha");
}

#[tokio::test]
async fn bare_model_chain_lists_every_provider_serving_it() {
    let engine = engine().await;
    engine.set_provider_for_test(p("1", "alpha", 10)).await;
    engine.set_provider_for_test(p("2", "beta", 1)).await;
    engine
        .set_model_map_for_test(vec![
            ("1".to_string(), "shared-model".to_string()),
            ("2".to_string(), "shared-model".to_string()),
        ])
        .await;

    let chain = engine
        .resolve_chain_for("shared-model", "anonymous")
        .await
        .expect("both providers advertise the model");
    let mut ids: Vec<&str> = chain
        .providers
        .iter()
        .map(|provider| provider.id.as_str())
        .collect();
    ids.sort();
    assert_eq!(ids, vec!["1", "2"], "the chain must cover every listing");
}
