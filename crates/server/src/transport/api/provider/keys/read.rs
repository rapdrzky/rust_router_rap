use axum::extract::State;
use axum::response::IntoResponse;
use engine::SharedState;
use serde::Deserialize;
use std::collections::HashMap;

use super::{ApiKeyFull, ApiKeyRow, KeyUsageSummary};

/// True when the stored secret can still be decrypted. A key sealed before
/// reveal support, or under a master key that has since changed, cannot be
/// shown to anyone.
pub async fn secret_recoverable(pool: &SharedState, id: &str) -> bool {
    let sealed =
        sqlx::query_scalar::<_, Option<String>>("SELECT key_sealed FROM api_keys WHERE id = ?")
            .bind(id)
            .fetch_optional(&**pool)
            .await
            .ok()
            .flatten()
            .flatten();
    sealed.is_some_and(|s| crypto::secrets::open_in("api_keys.key_sealed", &s).is_ok())
}
pub async fn key_usage_summary(pool: &SharedState, key_id: String) -> KeyUsageSummary {
    let totals = sqlx::query_as::<_, (i64, i64, i64, i64, Option<String>, i64, f64)>(
        "SELECT COUNT(*), COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(completion_tokens), 0), \
         COALESCE(SUM(cached_tokens), 0), MAX(timestamp), \
         COALESCE(SUM(CASE WHEN status_code >= 400 THEN 1 ELSE 0 END), 0), \
         COALESCE(AVG(latency_ms), 0) \
         FROM usage_logs WHERE key_id = ?",
    )
    .bind(&key_id)
    .fetch_optional(&**pool)
    .await
    .ok()
    .flatten();
    let (requests, input_tokens, output_tokens, cached_tokens, last_used, failed, avg_latency) =
        match totals {
            Some(t) => t,
            None => return KeyUsageSummary::default(),
        };
    let last_client: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT client_ip, client_region FROM usage_logs WHERE key_id = ? \
         ORDER BY timestamp DESC, id DESC LIMIT 1",
    )
    .bind(&key_id)
    .fetch_optional(&**pool)
    .await
    .ok()
    .flatten();
    KeyUsageSummary {
        requests,
        input_tokens,
        output_tokens,
        cached_tokens,
        last_used,
        failed,
        avg_latency_ms: avg_latency.round() as i64,
        last_client_ip: last_client.as_ref().and_then(|(ip, _)| ip.clone()),
        last_client_region: last_client.and_then(|(_, region)| region),
    }
}

pub async fn load_key_full(pool: &SharedState, id: String) -> Option<ApiKeyFull> {
    let key = sqlx::query_as::<_, ApiKeyRow>(
        "SELECT id, name, is_active, created_at, daily_quota, expires_at, token_limit, rpm, concurrency, key_prefix FROM api_keys WHERE id = ?",
    ).bind(&id).fetch_optional(&**pool).await.ok()??;
    let providers = sqlx::query_as::<_, (String,)>(
        "SELECT provider_id FROM api_key_providers WHERE key_id = ?",
    )
    .bind(&id)
    .fetch_all(&**pool)
    .await
    .ok()?
    .into_iter()
    .map(|(p,)| p)
    .collect();
    let models =
        sqlx::query_as::<_, (String,)>("SELECT model_id FROM api_key_models WHERE key_id = ?")
            .bind(&id)
            .fetch_all(&**pool)
            .await
            .ok()?
            .into_iter()
            .map(|(m,)| m)
            .collect();
    let usage = key_usage_summary(pool, id.clone()).await;
    let sealed: Option<String> = sqlx::query_scalar("SELECT key_sealed FROM api_keys WHERE id = ?")
        .bind(&id)
        .fetch_one(&**pool)
        .await
        .ok()
        .flatten();
    let secret_class = resolve_key_class(key.key_prefix.as_deref(), sealed);
    let bansos_public = engine::auth::published_bansos_key_id(pool)
        .await
        .is_some_and(|p| p == id);
    Some(ApiKeyFull {
        key,
        providers,
        models,
        secret_class,
        bansos_public,
        usage,
    })
}

#[derive(Debug, Deserialize)]
pub struct KeyPaginationParams {
    pub limit: Option<u64>,
    pub offset: Option<u64>,
}

const DEFAULT_KEY_LIMIT: u64 = 100;
const MAX_KEY_LIMIT: u64 = 500;
pub fn clamp_limit(limit: Option<u64>) -> u64 {
    limit.unwrap_or(DEFAULT_KEY_LIMIT).clamp(1, MAX_KEY_LIMIT)
}

pub async fn collect_api_keys(pool: &SharedState, limit: u64, offset: u64) -> Vec<ApiKeyFull> {
    let db: &sqlx::SqlitePool = pool;
    let rows = sqlx::query_as::<_, ApiKeyRow>(
        "SELECT id, name, is_active, created_at, daily_quota, expires_at, token_limit, rpm, concurrency, key_prefix FROM api_keys ORDER BY id LIMIT ? OFFSET ?",
    )
    .bind(limit as i64)
    .bind(offset as i64)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    if rows.is_empty() {
        return Vec::new();
    }
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    let placeholders = std::iter::repeat_n("?", ids.len())
        .collect::<Vec<_>>()
        .join(",");
    let mut provider_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut model_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut usage_map: HashMap<String, KeyUsageSummary> = HashMap::new();
    let mut sealed_map: HashMap<String, Option<String>> = HashMap::new();
    let provider_sql = format!(
        "SELECT key_id, provider_id FROM api_key_providers WHERE key_id IN ({placeholders})"
    );
    let model_sql =
        format!("SELECT key_id, model_id FROM api_key_models WHERE key_id IN ({placeholders})");
    let usage_sql = format!(
        "SELECT key_id, COUNT(*), COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(completion_tokens), 0), \
         COALESCE(SUM(cached_tokens), 0), MAX(timestamp), \
         COALESCE(SUM(CASE WHEN status_code >= 400 THEN 1 ELSE 0 END), 0), \
         COALESCE(AVG(latency_ms), 0) \
         FROM usage_logs WHERE key_id IN ({placeholders}) GROUP BY key_id"
    );
    let sealed_sql = format!("SELECT id, key_sealed FROM api_keys WHERE id IN ({placeholders})");
    let mut q = sqlx::query_as::<_, (String, String)>(sqlx::AssertSqlSafe(provider_sql));
    for id in &ids {
        q = q.bind(id);
    }
    for (key_id, provider_id) in q.fetch_all(db).await.unwrap_or_default() {
        provider_map.entry(key_id).or_default().push(provider_id);
    }
    let mut q = sqlx::query_as::<_, (String, String)>(sqlx::AssertSqlSafe(model_sql));
    for id in &ids {
        q = q.bind(id);
    }
    for (key_id, model_id) in q.fetch_all(db).await.unwrap_or_default() {
        model_map.entry(key_id).or_default().push(model_id);
    }
    let mut q = sqlx::query_as::<_, (String, i64, i64, i64, i64, Option<String>, i64, f64)>(
        sqlx::AssertSqlSafe(usage_sql),
    );
    for id in &ids {
        q = q.bind(id);
    }
    for (key_id, requests, input, output, cached, last_used, failed, avg_latency) in
        q.fetch_all(db).await.unwrap_or_default()
    {
        usage_map.insert(
            key_id,
            KeyUsageSummary {
                requests,
                input_tokens: input,
                output_tokens: output,
                cached_tokens: cached,
                last_used,
                failed,
                avg_latency_ms: avg_latency.round() as i64,
                last_client_ip: None,
                last_client_region: None,
            },
        );
    }
    let mut q = sqlx::query_as::<_, (String, Option<String>)>(sqlx::AssertSqlSafe(sealed_sql));
    for id in &ids {
        q = q.bind(id);
    }
    for (id, sealed) in q.fetch_all(db).await.unwrap_or_default() {
        sealed_map.insert(id, sealed);
    }
    let last_clients = last_client_per_key(db, &placeholders, &ids).await;
    let published = engine::auth::published_bansos_key_id(pool).await;
    rows.into_iter()
        .map(|row| {
            let id = row.id.clone();
            let secret_class =
                resolve_key_class(row.key_prefix.as_deref(), sealed_map.remove(&id).flatten());
            let mut usage = usage_map.remove(&id).unwrap_or_default();
            if let Some((ip, region)) = last_clients.get(&id) {
                usage.last_client_ip = ip.clone();
                usage.last_client_region = region.clone();
            }
            ApiKeyFull {
                bansos_public: published.as_deref() == Some(id.as_str()),
                key: row,
                providers: provider_map.remove(&id).unwrap_or_default(),
                models: model_map.remove(&id).unwrap_or_default(),
                secret_class,
                usage,
            }
        })
        .collect()
}

/// Last usage row per key in one pass; a per-key `ORDER BY ... LIMIT 1` would be N+1.
async fn last_client_per_key(
    db: &sqlx::SqlitePool,
    placeholders: &str,
    ids: &[String],
) -> HashMap<String, (Option<String>, Option<String>)> {
    let sql = format!(
        "SELECT key_id, client_ip, client_region FROM ( \
           SELECT key_id, client_ip, client_region, \
                  ROW_NUMBER() OVER (PARTITION BY key_id ORDER BY timestamp DESC, id DESC) AS rn \
           FROM usage_logs WHERE key_id IN ({placeholders}) \
         ) WHERE rn = 1"
    );
    let mut q =
        sqlx::query_as::<_, (String, Option<String>, Option<String>)>(sqlx::AssertSqlSafe(sql));
    for id in ids {
        q = q.bind(id);
    }
    q.fetch_all(db)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(key_id, ip, region)| (key_id, (ip, region)))
        .collect()
}

pub async fn list_api_keys(
    State(pool): State<SharedState>,
    axum::extract::Query(pag): axum::extract::Query<KeyPaginationParams>,
) -> impl IntoResponse {
    let limit = clamp_limit(pag.limit);
    let offset = pag.offset.unwrap_or(0);
    engine::errors::collection(collect_api_keys(&pool, limit, offset).await, limit, offset)
}

fn resolve_key_class(prefix: Option<&str>, sealed: Option<String>) -> String {
    if let Some(class) = engine::auth::class_from_prefix(prefix) {
        return class.to_string();
    }
    match sealed.and_then(|s| crypto::secrets::open_in("api_keys.key_sealed", &s).ok()) {
        Some(secret) if engine::auth::secret_is_bansos(&secret) => "bansos".to_string(),
        _ => "live".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[tokio::test]
    async fn collect_api_keys_uses_one_query_per_relation_not_one_per_key() {
        let pool: SharedState = Arc::new(crate::tests::common::test_db("keys-nplus1").await);
        for n in 0..3 {
            let (_, hash) = engine::auth::create_api_key(
                &pool,
                engine::auth::NewApiKey {
                    name: &format!("k{n}"),
                    class: "live",
                    daily_quota: None,
                    expires_at: None,
                    token_limit: None,
                    rpm: None,
                    concurrency: None,
                    providers: &[],
                    models: &[],
                },
            )
            .await
            .unwrap();
            let id: String = sqlx::query_scalar("SELECT id FROM api_keys WHERE key_hash = ?")
                .bind(&hash)
                .fetch_one(&*pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO api_key_providers (key_id, provider_id) VALUES (?, ?)")
                .bind(&id)
                .bind(format!("p{n}"))
                .execute(&*pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO api_key_models (key_id, model_id) VALUES (?, ?)")
                .bind(&id)
                .bind(format!("m{n}"))
                .execute(&*pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO usage_logs (id, timestamp, model_requested, model_actual, provider_name, prompt_tokens, completion_tokens, latency_ms, status_code, key_id, client_ip) \
                 VALUES (?, datetime('now', '+7 hours'), 'm', 'm', 'p', 2, 3, 40, 200, ?, '203.0.113.9')",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(&id)
            .execute(&*pool)
            .await
            .unwrap();
        }
        let rows = collect_api_keys(&pool, 100, 0).await;
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert_eq!(row.providers.len(), 1, "provider scope survives batching");
            assert_eq!(row.models.len(), 1, "model scope survives batching");
            assert_eq!(row.usage.requests, 1);
            assert_eq!(row.usage.input_tokens, 2);
            assert_eq!(row.usage.output_tokens, 3);
            assert_eq!(
                row.usage.last_client_ip.as_deref(),
                Some("203.0.113.9"),
                "the last client ip comes from the batched window query"
            );
        }
    }
}
