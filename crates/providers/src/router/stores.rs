use crate::router::breaker::BreakerState;
use engine::{config::ProviderConfig, egress::EgressProxy};
use std::collections::{HashMap, HashSet};
use tokio::sync::{Mutex, RwLock};

pub type PriceHistory = HashMap<(String, String), Vec<(String, engine::money::TokenPrices)>>;

pub struct CatalogStore {
    pub providers: RwLock<HashMap<String, ProviderConfig>>,
    pub model_map: RwLock<HashMap<(String, String), String>>,
    pub clones: RwLock<HashMap<(String, String), String>>,
    pub display_names: RwLock<HashMap<(String, String), String>>,
    pub context_lengths: RwLock<HashMap<(String, String), i64>>,
    pub disabled_models: RwLock<HashSet<(String, String)>>,
    pub advertised_models: RwLock<Option<String>>,
    /// Price versions sorted ascending by `effective_from`, captured at the
    /// same refresh as the routing catalog. Accounting resolves a row against
    /// this snapshot so a price edit cannot rewrite a request that was already
    /// accepted.
    pub prices: RwLock<PriceHistory>,
}

impl CatalogStore {
    pub fn new() -> Self {
        Self {
            providers: RwLock::new(HashMap::new()),
            model_map: RwLock::new(HashMap::new()),
            clones: RwLock::new(HashMap::new()),
            display_names: RwLock::new(HashMap::new()),
            context_lengths: RwLock::new(HashMap::new()),
            disabled_models: RwLock::new(HashSet::new()),
            advertised_models: RwLock::new(None),
            prices: RwLock::new(HashMap::new()),
        }
    }
}

pub struct ProxyStore {
    pub proxies: RwLock<HashMap<String, EgressProxy>>,
    pub proxy_pools: RwLock<HashMap<String, Vec<String>>>,
    pub pool_strategy: RwLock<HashMap<String, String>>,
    pub pool_rotation: RwLock<HashMap<String, usize>>,
}

impl ProxyStore {
    pub fn new() -> Self {
        Self {
            proxies: RwLock::new(HashMap::new()),
            proxy_pools: RwLock::new(HashMap::new()),
            pool_strategy: RwLock::new(HashMap::new()),
            pool_rotation: RwLock::new(HashMap::new()),
        }
    }
}

pub struct FooterStore {
    pub footers: RwLock<HashMap<(String, String), String>>,
    pub footer_default: RwLock<Option<String>>,
    pub api_key_footers: RwLock<HashMap<String, String>>,
    pub injections: RwLock<HashMap<(String, String), String>>,
}

impl FooterStore {
    pub fn new() -> Self {
        Self {
            footers: RwLock::new(HashMap::new()),
            footer_default: RwLock::new(None),
            api_key_footers: RwLock::new(HashMap::new()),
            injections: RwLock::new(HashMap::new()),
        }
    }
}

pub struct BreakerStore {
    pub breakers: RwLock<HashMap<String, BreakerState>>,
    pub provider_window: RwLock<HashMap<String, Vec<i64>>>,
    pub key_rotation: RwLock<HashMap<String, Vec<i64>>>,
    pub rotation_rows: RwLock<HashMap<String, Vec<String>>>,
}

impl BreakerStore {
    pub fn new() -> Self {
        Self {
            breakers: RwLock::new(HashMap::new()),
            provider_window: RwLock::new(HashMap::new()),
            key_rotation: RwLock::new(HashMap::new()),
            rotation_rows: RwLock::new(HashMap::new()),
        }
    }
}

pub type KeyCatalogOverrides =
    HashMap<String, HashMap<(String, String), crate::router::KeyCatalogOverride>>;

pub struct PromptStore {
    pub prompt_library: RwLock<Vec<(String, String)>>,
    pub key_catalog_overrides: RwLock<KeyCatalogOverrides>,
}

impl PromptStore {
    pub fn new() -> Self {
        Self {
            prompt_library: RwLock::new(Vec::new()),
            key_catalog_overrides: RwLock::new(HashMap::new()),
        }
    }
}

pub struct ShadowStore {
    pub route_shadow: RwLock<HashSet<(String, String)>>,
    pub provider_config_shadow: RwLock<HashMap<String, String>>,
    pub prompt_footer_digest: RwLock<Option<String>>,
    /// Bumped whenever the prompt/footer digest changes; mixed into the
    /// response-cache key so a write that started before a purge can never be
    /// served after it.
    pub cache_generation: std::sync::atomic::AtomicU64,
}

impl ShadowStore {
    pub fn new() -> Self {
        Self {
            route_shadow: RwLock::new(HashSet::new()),
            provider_config_shadow: RwLock::new(HashMap::new()),
            prompt_footer_digest: RwLock::new(None),
            cache_generation: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

/// Weighted round-robin cursors keyed by bare model name. This is live
/// scheduling state, not catalog data: refreshing the catalog must not reset
/// it, and each process rotates independently.
pub struct RotationStore {
    pub cursors: Mutex<HashMap<String, u64>>,
}

impl RotationStore {
    pub fn new() -> Self {
        Self {
            cursors: Mutex::new(HashMap::new()),
        }
    }
}

pub struct EngineStores {
    pub catalog: CatalogStore,
    pub proxy: ProxyStore,
    pub footer: FooterStore,
    pub breaker: BreakerStore,
    pub prompt: PromptStore,
    pub shadow: ShadowStore,
    pub rotation: RotationStore,
}

impl EngineStores {
    pub fn new() -> Self {
        Self {
            catalog: CatalogStore::new(),
            proxy: ProxyStore::new(),
            footer: FooterStore::new(),
            breaker: BreakerStore::new(),
            prompt: PromptStore::new(),
            shadow: ShadowStore::new(),
            rotation: RotationStore::new(),
        }
    }
}
