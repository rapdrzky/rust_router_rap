use crate::SharedState;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::{LazyLock, Mutex};
use tokio::sync::RwLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeoData {
    pub country: String,
    pub region: String,
    pub city: String,
    pub lat: f64,
    pub lon: f64,
}

const GEO_TTL: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
const GEO_MAX_ENTRIES: usize = 10_000;

struct CachedGeo {
    at: std::time::Instant,
    data: Option<GeoData>,
}

static CACHE: LazyLock<Mutex<HashMap<String, CachedGeo>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static INFLIGHT: LazyLock<RwLock<HashMap<String, Arc<tokio::sync::Semaphore>>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

fn cache_lookup(ip: &str) -> Option<Option<GeoData>> {
    let cache = CACHE.lock().ok()?;
    let fresh = cache.get(ip).filter(|entry| entry.at.elapsed() < GEO_TTL)?;
    Some(fresh.data.clone())
}

fn cache_key(ip: &str) -> Option<GeoData> {
    cache_lookup(ip).flatten()
}

fn remember(ip: &str, data: Option<GeoData>) {
    let Ok(mut cache) = CACHE.lock() else {
        return;
    };
    cache.retain(|_, entry| entry.at.elapsed() < GEO_TTL);
    if !cache.contains_key(ip)
        && cache.len() >= GEO_MAX_ENTRIES
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, entry)| entry.at)
            .map(|(key, _)| key.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(
        ip.to_string(),
        CachedGeo {
            at: std::time::Instant::now(),
            data,
        },
    );
}

fn should_lookup(ip: &str) -> bool {
    match ip.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => {
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast())
        }
        Ok(std::net::IpAddr::V6(v6)) => {
            !(v6.is_loopback()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80)
        }
        Err(_) => false,
    }
}

pub fn cached_region(ip: Option<&str>) -> Option<String> {
    let ip = ip?;
    cache_key(ip).map(|g| g.region)
}

/// Geo lookup sends the client IP to a third party over plain HTTP. It is
/// opt-in so a default install never leaks client addresses.
fn lookup_enabled() -> bool {
    std::env::var("RAPROUTER_GEO_LOOKUP")
        .ok()
        .is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
}
pub fn prefetch_region(ip: &str, pool: Option<&SharedState>) {
    if !lookup_enabled() || !should_lookup(ip) {
        return;
    }
    if cache_lookup(ip).is_some() {
        return;
    }
    let ip = ip.to_string();
    let pool = pool.cloned();
    tokio::spawn(async move {
        let region = resolve(&ip).await;
        if let (Some(pool), Some(region)) = (&pool, &region)
            && region.region != "Local"
        {
            let _ = sqlx::query(
                "UPDATE usage_logs SET client_region = ? WHERE client_ip = ? AND client_region IS NULL AND provider_name != 'cache'",
            ).bind(&region.region).bind(&ip).execute(&**pool).await;
        }
    });
}

async fn resolve(ip: &str) -> Option<GeoData> {
    if !lookup_enabled() {
        return None;
    }
    let cell = {
        let mut inflight = INFLIGHT.write().await;
        inflight
            .entry(ip.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(1)))
            .clone()
    };
    let _permit = cell.acquire().await.ok()?;
    if let Some(cached) = cache_key(ip) {
        return Some(cached);
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(4))
        .build()
        .ok()?;
    let resp = client
        .get(format!("http://ip-api.com/json/{}", ip))
        .send()
        .await
        .ok()?;
    let body: serde_json::Value = resp.json().await.ok()?;
    if body["status"].as_str()? != "success" {
        return None;
    }
    let data = GeoData {
        country: body["country"].as_str()?.to_string(),
        region: body["regionName"].as_str()?.to_string(),
        city: body["city"].as_str()?.to_string(),
        lat: body["lat"].as_f64()?,
        lon: body["lon"].as_f64()?,
    };
    remember(ip, Some(data.clone()));
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::lookup_enabled;

    #[test]
    fn geo_lookup_requires_an_explicit_opt_in() {
        let previous = std::env::var_os("RAPROUTER_GEO_LOOKUP");
        unsafe { std::env::remove_var("RAPROUTER_GEO_LOOKUP") };
        assert!(!lookup_enabled(), "geo lookup must default to off");
        unsafe { std::env::set_var("RAPROUTER_GEO_LOOKUP", "1") };
        assert!(lookup_enabled(), "an explicit opt-in enables it");
        unsafe {
            match previous {
                Some(value) => std::env::set_var("RAPROUTER_GEO_LOOKUP", value),
                None => std::env::remove_var("RAPROUTER_GEO_LOOKUP"),
            }
        }
    }
}
