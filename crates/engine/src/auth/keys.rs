use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::collections::HashMap;
static KEY_CACHE: std::sync::LazyLock<tokio::sync::RwLock<KeyCache>> =
    std::sync::LazyLock::new(|| tokio::sync::RwLock::new(KeyCache::default()));
#[derive(Default)]
struct KeyCache {
    keys: HashMap<String, (KeyInfo, std::time::Instant)>,
    repaired: std::collections::HashSet<String>,
    loaded_count: Option<usize>,
}
const KEY_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(5);
pub async fn invalidate_key_cache() {
    let mut cache = KEY_CACHE.write().await;
    cache.keys.clear();
    cache.repaired.clear();
    cache.loaded_count = None;
}
#[derive(Clone, Debug)]
pub struct KeyInfo {
    pub id: String,
    pub name: String,
    pub daily_quota: Option<i64>,
    pub expires_at: Option<String>,
    pub token_limit: Option<i64>,
    pub rpm: Option<i64>,
    pub concurrency: Option<i64>,
    pub providers: Vec<String>,
    pub models: Vec<String>,
    pub key_prefix: Option<String>,
    pub sealed: bool,
}
/// Token yang membaca di depan rahasia dan tetap terbaca di bentuk tersamarnya.
/// `rr_nokey` menandai kunci normal, `rr_bankey` menandai kunci bansos.
pub const CLASS_TOKEN_NORMAL: &str = "rr_nokey";
pub const CLASS_TOKEN_BANSOS: &str = "rr_bankey";
/// Bentuk tersamar membuang panjang rahasia: hanya token kelas yang tersisa,
/// diikuti sembilan bintang tetap.
const MASK_TAIL: &str = "*********";
/// Awalan dan topeng gaya lama tetap dikenali supaya kunci yang sudah beredar
/// tidak berubah kelas sebelum dirotasi.
const LEGACY_PREFIX_NORMAL: &str = "sk_rap_live_";
const LEGACY_PREFIX_BANSOS: &str = "sk_rap_bansos_";
const LEGACY_MASK_NORMAL: &str = "sk_rap_l*********";
const LEGACY_MASK_BANSOS: &str = "sk_rap_b*********";
fn generate_secret(class: &str) -> String {
    use rand::Rng;
    let mut bytes = [0u8; 16];
    rand::rng().fill(&mut bytes);
    let rand_hex: String = bytes.iter().map(|b| format!("{:02x}", b)).collect();
    let token = if class == "bansos" {
        CLASS_TOKEN_BANSOS
    } else {
        CLASS_TOKEN_NORMAL
    };
    format!("{token}_{rand_hex}")
}
fn mask_prefix(secret: &str) -> String {
    for (token, legacy_prefix, legacy_mask) in [
        (CLASS_TOKEN_BANSOS, LEGACY_PREFIX_BANSOS, LEGACY_MASK_BANSOS),
        (CLASS_TOKEN_NORMAL, LEGACY_PREFIX_NORMAL, LEGACY_MASK_NORMAL),
    ] {
        if secret.starts_with(token) {
            return format!("{token}{MASK_TAIL}");
        }
        if let Some(rest) = secret.strip_prefix(legacy_prefix)
            && !rest.is_empty()
        {
            return legacy_mask.to_string();
        }
    }
    if secret.len() > 12 {
        format!("{}****{}", &secret[..8], &secret[secret.len() - 3..])
    } else {
        secret.to_string()
    }
}
pub fn auto_prefix(secret: &str) -> String {
    mask_prefix(secret)
}
/// Kunci bansos dibaca dari rahasianya sendiri, baik dari token baru maupun
/// dari awalan gaya lama yang masih beredar.
pub fn secret_is_bansos(secret: &str) -> bool {
    secret.starts_with(CLASS_TOKEN_BANSOS) || secret.starts_with(LEGACY_PREFIX_BANSOS)
}
pub fn class_from_prefix(prefix: Option<&str>) -> Option<&str> {
    match prefix {
        Some(p) if p.starts_with(CLASS_TOKEN_BANSOS) => Some("bansos"),
        Some(p) if p.starts_with(CLASS_TOKEN_NORMAL) => Some("live"),
        Some(p) if p.starts_with(LEGACY_PREFIX_BANSOS) || p.starts_with(LEGACY_MASK_BANSOS) => {
            Some("bansos")
        }
        Some(p) if p.starts_with(LEGACY_PREFIX_NORMAL) || p.starts_with(LEGACY_MASK_NORMAL) => {
            Some("live")
        }
        _ => None,
    }
}
pub fn hash_key(key: &str) -> String {
    let mut h = Sha256::new();
    h.update(key.as_bytes());
    hex::encode(h.finalize())
}
pub async fn lookup_key(pool: &SqlitePool, hash: &str) -> Result<Option<KeyInfo>, sqlx::Error> {
    {
        let cache = KEY_CACHE.read().await;
        if let Some((info, fetched)) = cache.keys.get(hash)
            && fetched.elapsed() < KEY_CACHE_TTL
        {
            return Ok(Some(info.clone()));
        }
    }
    let row = sqlx::query_as::<_, (String, String, Option<i64>, Option<String>, Option<i64>, Option<i64>, Option<i64>, Option<String>, Option<String>)>(
        "SELECT id, name, daily_quota, expires_at, token_limit, rpm, concurrency, key_prefix, key_sealed \
         FROM api_keys WHERE key_hash = ? AND is_active = 1",
    )
    .bind(hash)
    .fetch_optional(pool)
    .await?;
    let info = match row {
        Some((
            id,
            name,
            daily_quota,
            expires_at,
            token_limit,
            rpm,
            concurrency,
            key_prefix,
            key_sealed,
        )) => {
            let providers: Vec<String> =
                sqlx::query_scalar("SELECT provider_id FROM api_key_providers WHERE key_id = ?")
                    .bind(&id)
                    .fetch_all(pool)
                    .await?;
            let models: Vec<String> =
                sqlx::query_scalar("SELECT model_id FROM api_key_models WHERE key_id = ?")
                    .bind(&id)
                    .fetch_all(pool)
                    .await?;
            Some(KeyInfo {
                id,
                name,
                daily_quota,
                expires_at,
                token_limit,
                rpm,
                concurrency,
                providers,
                models,
                key_prefix,
                sealed: key_sealed.is_some(),
            })
        }
        None => None,
    };
    if let Some(info) = info.as_ref() {
        let mut cache = KEY_CACHE.write().await;
        cache
            .keys
            .retain(|_, (_, fetched)| fetched.elapsed() < KEY_CACHE_TTL);
        cache
            .keys
            .insert(hash.to_string(), (info.clone(), std::time::Instant::now()));
    }
    Ok(info)
}
/// True only for the first request that notices a legacy key needs sealing.
/// Once marked, later requests skip the `UPDATE api_keys` + AES seal entirely.
pub async fn key_repair_pending(hash: &str) -> bool {
    let cache = KEY_CACHE.read().await;
    !cache.repaired.contains(hash)
}
pub async fn mark_cached_repaired(hash: &str, prefix: &str) {
    let mut cache = KEY_CACHE.write().await;
    cache.repaired.insert(hash.to_string());
    if let Some((info, _)) = cache.keys.get_mut(hash) {
        info.key_prefix = Some(prefix.to_string());
        info.sealed = true;
    }
}
pub async fn key_info_by_id(pool: &SqlitePool, id: String) -> Result<Option<KeyInfo>, sqlx::Error> {
    let row = sqlx::query_as::<_, (String, Option<i64>, Option<String>, Option<i64>, Option<i64>, Option<i64>, Option<String>, Option<String>)>(
        "SELECT name, daily_quota, expires_at, token_limit, rpm, concurrency, key_prefix, key_sealed \
         FROM api_keys WHERE id = ? AND is_active = 1",
    )
    .bind(&id)
    .fetch_optional(pool)
    .await?;
    let Some((
        name,
        daily_quota,
        expires_at,
        token_limit,
        rpm,
        concurrency,
        key_prefix,
        key_sealed,
    )) = row
    else {
        return Ok(None);
    };
    let providers: Vec<String> =
        sqlx::query_scalar("SELECT provider_id FROM api_key_providers WHERE key_id = ?")
            .bind(&id)
            .fetch_all(pool)
            .await?;
    let models: Vec<String> =
        sqlx::query_scalar("SELECT model_id FROM api_key_models WHERE key_id = ?")
            .bind(&id)
            .fetch_all(pool)
            .await?;
    Ok(Some(KeyInfo {
        id,
        name,
        daily_quota,
        expires_at,
        token_limit,
        rpm,
        concurrency,
        providers,
        models,
        key_prefix,
        sealed: key_sealed.is_some(),
    }))
}
pub struct NewApiKey<'a> {
    pub name: &'a str,
    pub class: &'a str,
    pub daily_quota: Option<i64>,
    pub expires_at: Option<String>,
    pub token_limit: Option<i64>,
    pub rpm: Option<i64>,
    pub concurrency: Option<i64>,
    pub providers: &'a [String],
    pub models: &'a [String],
}
pub async fn create_api_key(
    pool: &SqlitePool,
    k: NewApiKey<'_>,
) -> Result<(String, String), sqlx::Error> {
    let NewApiKey {
        name,
        class,
        daily_quota,
        expires_at,
        token_limit,
        rpm,
        concurrency,
        providers,
        models,
    } = k;
    let secret = generate_secret(class);
    let hash = hash_key(&secret);
    let prefix = mask_prefix(&secret);
    let sealed = crypto::secrets::seal_in("api_keys.key_sealed", &secret).ok();
    let id = crate::domain::ids::new_id();
    sqlx::query(
        "INSERT INTO api_keys (id, key_hash, name, is_active, created_at, daily_quota, expires_at, token_limit, rpm, concurrency, key_prefix, key_sealed) \
         VALUES (?, ?, ?, 1, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&hash)
    .bind(name)
    .bind(crate::domain::time::now_wib())
    .bind(daily_quota)
    .bind(&expires_at)
    .bind(token_limit)
    .bind(rpm)
    .bind(concurrency)
    .bind(&prefix)
    .bind(&sealed)
    .execute(pool)
    .await?;
    for pid in providers {
        sqlx::query("INSERT OR IGNORE INTO api_key_providers (key_id, provider_id) VALUES (?, ?)")
            .bind(&id)
            .bind(pid)
            .execute(pool)
            .await?;
    }
    for m in models {
        sqlx::query("INSERT OR IGNORE INTO api_key_models (key_id, model_id) VALUES (?, ?)")
            .bind(&id)
            .bind(m)
            .execute(pool)
            .await?;
    }
    Ok((secret, hash))
}
pub fn validate_expires_at(exp: &str) -> Result<String, String> {
    let t = exp.trim();
    if t.is_empty() {
        return Ok(String::new());
    }
    let ok = chrono::NaiveDate::parse_from_str(t, "%Y-%m-%d").is_ok()
        || chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S").is_ok();
    if ok {
        Ok(t.to_string())
    } else {
        Err("expires_at must be YYYY-MM-DD or YYYY-MM-DD HH:MM:SS".to_string())
    }
}
pub async fn rotate_api_key(pool: &SqlitePool, id: String) -> Result<Option<String>, sqlx::Error> {
    let row =
        sqlx::query_as::<_, (Option<String>,)>("SELECT key_prefix FROM api_keys WHERE id = ?")
            .bind(&id)
            .fetch_optional(pool)
            .await?;
    let Some((current_prefix,)) = row else {
        return Ok(None);
    };
    let class = match class_from_prefix(current_prefix.as_deref()) {
        Some("bansos") => "bansos",
        _ => "live",
    };
    let secret = generate_secret(class);
    let hash = hash_key(&secret);
    let prefix = mask_prefix(&secret);
    let sealed = crypto::secrets::seal_in("api_keys.key_sealed", &secret).ok();
    sqlx::query("UPDATE api_keys SET key_hash = ?, key_prefix = ?, key_sealed = ? WHERE id = ?")
        .bind(&hash)
        .bind(&prefix)
        .bind(&sealed)
        .bind(&id)
        .execute(pool)
        .await?;
    invalidate_key_cache().await;
    Ok(Some(secret))
}
/// `gateway_settings` row naming the bansos key the public `/bansos` page
/// hands out. It stores the key id, never the secret, so a rotation is picked
/// up without a second write.
pub const BANSOS_PUBLIC_KEY_SETTING: &str = "bansos_public_key_id";
/// The stored id only counts while that key still exists and is switched on,
/// so deleting or disabling a key withdraws it from the public page.
pub async fn published_bansos_key_id(pool: &SqlitePool) -> Option<String> {
    sqlx::query_scalar::<_, String>(
        "SELECT s.value FROM gateway_settings s \
         JOIN api_keys k ON k.id = s.value \
         WHERE s.key = ? AND k.is_active = 1 \
           AND (k.expires_at IS NULL OR k.expires_at = '' OR k.expires_at > ?)",
    )
    .bind(BANSOS_PUBLIC_KEY_SETTING)
    .bind(crate::domain::time::now_wib())
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}
/// `None` withdraws the key from the public page.
pub async fn set_published_bansos_key(
    pool: &SqlitePool,
    id: Option<&str>,
) -> Result<(), sqlx::Error> {
    match id {
        Some(id) => sqlx::query(
            "INSERT INTO gateway_settings (key, value) VALUES (?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(BANSOS_PUBLIC_KEY_SETTING)
        .bind(id)
        .execute(pool)
        .await
        .map(|_| ()),
        None => sqlx::query("DELETE FROM gateway_settings WHERE key = ?")
            .bind(BANSOS_PUBLIC_KEY_SETTING)
            .execute(pool)
            .await
            .map(|_| ()),
    }
}
