use super::*;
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
#[tokio::test]
async fn breaker_opens_after_threshold() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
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
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    for _ in 0..BREAKER_THRESHOLD {
        engine.record_failure("1".to_string()).await;
    }
    assert!(!engine.allow_request("1".to_string()).await);
    {
        let mut breakers = engine.breakers.write().await;
        let s = breakers.get_mut(&"1".to_string()).unwrap();
        s.open_until = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
    }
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
    {
        let mut breakers = engine.breakers.write().await;
        let s = breakers.get_mut(&"1".to_string()).unwrap();
        s.open_until = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
    }
    assert!(engine.allow_request("1".to_string()).await);
    engine.record_failure("1".to_string()).await;
    assert!(
        !engine.allow_request("1".to_string()).await,
        "failed probe re-opens"
    );
}
#[tokio::test]
async fn breaker_open_is_persisted_and_closed_clears() {
    let pool: engine::SharedState =
        std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    sqlx::query(
        "CREATE TABLE breaker_state (provider_id TEXT PRIMARY KEY, open_until INTEGER NOT NULL)",
    )
    .execute(&*pool)
    .await
    .unwrap();
    let engine = RoutingEngine::new(pool.clone());
    engine.record_failure("7".to_string()).await;
    engine.record_failure("7".to_string()).await;
    engine.record_failure("7".to_string()).await;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM breaker_state WHERE provider_id = ?")
        .bind("7")
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(n, 1, "an open breaker must be mirrored to SQLite");
    engine.record_success("7".to_string()).await;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM breaker_state WHERE provider_id = ?")
        .bind("7")
        .fetch_one(&*pool)
        .await
        .unwrap();
    assert_eq!(n, 0, "a closed breaker must clear its mirror");
}
#[tokio::test]
async fn load_breaker_state_restores_open_circuit() {
    let pool: engine::SharedState =
        std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    sqlx::query(
        "CREATE TABLE breaker_state (provider_id TEXT PRIMARY KEY, open_until INTEGER NOT NULL)",
    )
    .execute(&*pool)
    .await
    .unwrap();
    let until = chrono::Utc::now().timestamp() + 10;
    sqlx::query("INSERT INTO breaker_state (provider_id, open_until) VALUES (?, ?)")
        .bind("5")
        .bind(until)
        .execute(&*pool)
        .await
        .unwrap();
    let engine = RoutingEngine::new(pool);
    assert!(
        engine.allow_request("5".to_string()).await,
        "closed before load"
    );
    engine.load_breaker_state().await;
    assert!(
        !engine.allow_request("5".to_string()).await,
        "open breaker must be restored and gate requests"
    );
}
#[tokio::test]
async fn prefixless_model_routes_to_providers_listing_it() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine.set_provider_for_test(p("1", "heavy", 10)).await;
    engine.set_provider_for_test(p("2", "light", 1)).await;
    engine
        .set_model_map_for_test(vec![("2".to_string(), "gpt-x".to_string())])
        .await;
    let picked = engine.resolve("gpt-x").await.unwrap();
    assert_eq!(
        picked.id, "2",
        "must route to provider listing the model, not highest weight"
    );
}
#[tokio::test]
async fn resolve_chain_orders_failover_targets_by_weight() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine.set_provider_for_test(p("1", "heavy", 100)).await;
    engine.set_provider_for_test(p("2", "light", 1)).await;
    engine
        .set_model_map_for_test(vec![
            ("1".to_string(), "gpt-x".to_string()),
            ("2".to_string(), "gpt-x".to_string()),
        ])
        .await;
    let chain = engine.resolve_chain("gpt-x").await.unwrap();
    assert_eq!(
        chain.providers.len(),
        2,
        "both providers should be in the chain"
    );
    assert_eq!(chain.providers[0].id, "1", "highest weight must be primary");
    assert_eq!(
        chain.providers[1].id, "2",
        "second candidate follows as fallback"
    );
}
#[tokio::test]
async fn resolve_chain_single_provider_stays_singleton() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine.set_provider_for_test(p("1", "solo", 5)).await;
    engine
        .set_model_map_for_test(vec![("1".to_string(), "solo-model".to_string())])
        .await;
    let chain = engine.resolve_chain("solo-model").await.unwrap();
    assert_eq!(
        chain.providers.len(),
        1,
        "single provider stays a one-member chain"
    );
    assert_eq!(chain.providers[0].id, "1");
}
#[tokio::test]
async fn resolve_chain_prefixed_only_lists_that_prefix() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine.set_provider_for_test(p("1", "alpha", 1)).await;
    engine.set_provider_for_test(p("2", "beta", 100)).await;
    let chain = engine.resolve_chain("alpha/mistral").await.unwrap();
    assert_eq!(
        chain.providers.len(),
        1,
        "explicit prefix must not leak to other prefixes"
    );
    assert_eq!(chain.providers[0].id, "1");
}
#[tokio::test]
async fn key_rotation_round_robins_least_recently_used() {
    let pool: engine::SharedState =
        std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    sqlx::query("CREATE TABLE provider_api_keys (id TEXT PRIMARY KEY, provider_id TEXT NOT NULL, api_key TEXT NOT NULL, label TEXT, last_used_at INTEGER, created_at DATETIME DEFAULT CURRENT_TIMESTAMP, UNIQUE(provider_id, api_key))")
        .execute(&*pool).await.unwrap();
    let engine = RoutingEngine::new(pool);
    let mut cfg = p("7", "multi", 1);
    cfg.api_key = "primary".into();
    cfg.api_keys = vec!["second".into(), "third".into()];
    let mut got = Vec::new();
    for _ in 0..3 {
        got.push(engine.upstream_key_for(&cfg).await);
    }
    got.sort();
    assert_eq!(
        got,
        vec!["primary", "second", "third"],
        "first sweep covers every key once"
    );
    let mut got2 = Vec::new();
    for _ in 0..3 {
        let k = engine.upstream_key_for(&cfg).await;
        got2.push(k);
    }
    got2.sort();
    assert_eq!(got2, vec!["primary", "second", "third"]);
    let solo = p("8", "solo", 1);
    for _ in 0..3 {
        assert_eq!(engine.upstream_key_for(&solo).await, "k");
    }
}
#[tokio::test]
async fn prefixless_model_unlisted_is_refused() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine.set_provider_for_test(p("1", "heavy", 10)).await;
    engine.set_provider_for_test(p("2", "light", 1)).await;
    engine.set_model_map_for_test(vec![]).await;
    let err = engine.resolve("unknown-model").await.unwrap_err();
    assert!(
        err.to_string().contains("not advertised"),
        "unlisted model must be refused, got: {err}"
    );
}
#[tokio::test]
async fn prefixed_model_routes_within_prefix() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine.set_provider_for_test(p("1", "alpha", 1)).await;
    engine.set_provider_for_test(p("2", "beta", 100)).await;
    let picked = engine.resolve("alpha/mistral").await.unwrap();
    assert_eq!(picked.id, "1", "explicit prefix must win over weight");
}
#[tokio::test]
async fn weighted_pick_respects_strictly_higher_weight() {
    let a = p("1", "a", 1);
    let b = p("2", "b", 100);
    let mut cands: Vec<&ProviderConfig> = vec![&a, &b];
    for _ in 0..20 {
        assert_eq!(
            super::chain::weighted_pick(&mut cands).unwrap().id,
            "2",
            "100× weight must always win against 1×"
        );
    }
}
#[tokio::test]
async fn weighted_pick_spreads_equal_weights() {
    let a = p("1", "a", 5);
    let b = p("2", "b", 5);
    let mut cands: Vec<&ProviderConfig> = vec![&a, &b];
    let mut picks = std::collections::HashSet::new();
    for _ in 0..50 {
        picks.insert(super::chain::weighted_pick(&mut cands).unwrap().id.clone());
    }
    assert!(
        picks.len() == 2,
        "equal weights should spread across providers, got {picks:?}"
    );
}
#[tokio::test]
async fn map_model_exact_and_bare_match() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine.set_provider_for_test(p("1", "prov", 1)).await;
    engine
        .set_model_map_for_test(vec![(
            "1".to_string(),
            "deepseek-ai/DeepSeek-V3".to_string(),
        )])
        .await;
    assert_eq!(
        engine
            .map_model("1".to_string(), "DeepSeek-V3")
            .await
            .unwrap(),
        "deepseek-ai/DeepSeek-V3"
    );
    assert_eq!(
        engine
            .map_model("1".to_string(), "deepseek-ai/DeepSeek-V3")
            .await
            .unwrap(),
        "deepseek-ai/DeepSeek-V3"
    );
    assert!(engine.map_model("1".to_string(), "nope").await.is_none());
}
#[tokio::test]
async fn map_model_suffix_matches_multi_segment_ids() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine.set_provider_for_test(p("25", "nt", 1)).await;
    engine
        .set_model_map_for_test(vec![
            (
                "25".to_string(),
                "dh/deepseek-ai/DeepSeek-V4-Flash-0731".to_string(),
            ),
            ("25".to_string(), "dh/zai-org/GLM-5.3-Flash".to_string()),
        ])
        .await;
    assert_eq!(
        engine
            .map_model("25".to_string(), "nt/zai-org/GLM-5.3-Flash")
            .await
            .unwrap(),
        "dh/zai-org/GLM-5.3-Flash"
    );
    assert_eq!(
        engine
            .map_model("25".to_string(), "GLM-5.3-Flash")
            .await
            .unwrap(),
        "dh/zai-org/GLM-5.3-Flash"
    );
    assert!(
        engine
            .map_model("1".to_string(), "nt/zai-org/GLM-5.3-Flash")
            .await
            .is_none(),
        "provider 1 must not resolve provider 25's upstream id"
    );
}
#[tokio::test]
async fn alias_routes_to_the_real_model() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine.set_provider_for_test(p("1", "acme", 1)).await;
    engine
        .set_alias_for_test("1".to_string(), "upstream-real-9b", "gpt-4o")
        .await;
    let picked = engine.resolve("gpt-4o").await.unwrap();
    assert_eq!(picked.id, "1", "alias must route to its provider");
    assert_eq!(
        engine.map_model("1".to_string(), "gpt-4o").await.unwrap(),
        "upstream-real-9b"
    );
    assert_eq!(
        engine
            .map_model("1".to_string(), "upstream-real-9b")
            .await
            .unwrap(),
        "upstream-real-9b"
    );
}
#[tokio::test]
async fn system_prompt_lookup_is_per_provider_and_model() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine
        .set_injection_for_test("1".to_string(), "m-a", "You are terse.")
        .await;
    assert_eq!(
        engine
            .system_prompt_for("1".to_string(), "m-a")
            .await
            .as_deref(),
        Some("You are terse.")
    );
    assert!(
        engine
            .system_prompt_for("1".to_string(), "m-b")
            .await
            .is_none()
    );
    assert!(
        engine
            .system_prompt_for("2".to_string(), "m-a")
            .await
            .is_none()
    );
}
#[tokio::test]
async fn clone_name_routes_to_its_source_but_is_not_a_suffix_key() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine.set_provider_for_test(p("1", "acme", 1)).await;
    engine
        .set_model_map_for_test(vec![("1".to_string(), "gpt-4o".to_string())])
        .await;
    {
        let mut map = engine.model_map.write().await;
        map.insert(
            ("1".to_string(), "gpt-4o-support".to_string()),
            "gpt-4o".to_string(),
        );
        let mut clones = engine.clones.write().await;
        clones.insert(
            ("1".to_string(), "gpt-4o-support".to_string()),
            "gpt-4o".to_string(),
        );
    }
    engine
        .set_injection_for_test("1".to_string(), "gpt-4o-support", "SUPPORT RULE")
        .await;
    assert_eq!(
        engine
            .map_model("1".to_string(), "gpt-4o-support")
            .await
            .as_deref(),
        Some("gpt-4o"),
        "the clone name resolves to the source upstream id"
    );
    assert_eq!(
        engine
            .system_prompt_for("1".to_string(), "gpt-4o-support")
            .await
            .as_deref(),
        Some("SUPPORT RULE"),
        "prompt lookup is keyed by the clone name"
    );
    assert_eq!(
        engine
            .clone_name_for("1".to_string(), "gpt-4o-support")
            .await
            .as_deref(),
        Some("gpt-4o-support")
    );
    assert!(
        engine
            .clone_name_for("1".to_string(), "gpt-4o")
            .await
            .is_none()
    );
    let chain = engine.resolve_chain("gpt-4o-support").await.unwrap();
    assert_eq!(chain.providers.len(), 1);
    assert_eq!(chain.providers[0].id, "1");
}
#[tokio::test]
async fn catalog_snapshot_lists_models_with_alias_and_prompt() {
    let pool = std::sync::Arc::new(sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap());
    let engine = RoutingEngine::new(pool);
    engine.set_provider_for_test(p("1", "acme", 1)).await;
    engine
        .set_alias_for_test("1".to_string(), "upstream-real-9b", "gpt-4o")
        .await;
    engine.display_names.write().await.insert(
        ("1".to_string(), "upstream-real-9b".to_string()),
        "gpt-4o".to_string(),
    );
    engine
        .set_injection_for_test("1".to_string(), "upstream-real-9b", "Be brief.")
        .await;
    let cat = engine.catalog_snapshot().await;
    let real: Vec<_> = cat
        .iter()
        .filter(|e| e.model_id == "upstream-real-9b")
        .collect();
    assert_eq!(
        real.len(),
        1,
        "alias must not duplicate the model in the catalog"
    );
    assert_eq!(real[0].provider_name, "acme");
    assert_eq!(real[0].display_name.as_deref(), Some("gpt-4o"));
    assert_eq!(real[0].system_prompt.as_deref(), Some("Be brief."));
}
