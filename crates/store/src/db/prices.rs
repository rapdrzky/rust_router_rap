use engine::money::TokenPrices;
use serde::Serialize;
use sqlx::SqlitePool;

/// One stored price card, including the date it becomes effective.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct PriceEntry {
    pub provider_id: String,
    pub model_id: String,
    pub input_micro_per_mtok: i64,
    pub output_micro_per_mtok: i64,
    pub cached_input_micro_per_mtok: Option<i64>,
    pub reasoning_micro_per_mtok: Option<i64>,
    pub effective_from: String,
}

impl From<&PriceEntry> for TokenPrices {
    fn from(entry: &PriceEntry) -> Self {
        Self {
            input_micro_per_mtok: entry.input_micro_per_mtok,
            output_micro_per_mtok: entry.output_micro_per_mtok,
            cached_input_micro_per_mtok: entry.cached_input_micro_per_mtok,
            reasoning_micro_per_mtok: entry.reasoning_micro_per_mtok,
        }
    }
}

#[derive(sqlx::FromRow)]
struct PriceRow {
    input_micro_per_mtok: i64,
    output_micro_per_mtok: i64,
    cached_input_micro_per_mtok: Option<i64>,
    reasoning_micro_per_mtok: Option<i64>,
}

impl From<PriceRow> for TokenPrices {
    fn from(row: PriceRow) -> Self {
        Self {
            input_micro_per_mtok: row.input_micro_per_mtok,
            output_micro_per_mtok: row.output_micro_per_mtok,
            cached_input_micro_per_mtok: row.cached_input_micro_per_mtok,
            reasoning_micro_per_mtok: row.reasoning_micro_per_mtok,
        }
    }
}

/// Price in force at `at` (a `YYYY-MM-DD[ HH:MM:SS]` timestamp) for one
/// provider model. Prices are versioned: a newer row never rewrites the cost
/// of an older request, because lookups are pinned to the request timestamp.
pub async fn price_at(
    pool: &SqlitePool,
    provider_id: &str,
    model_id: &str,
    at: &str,
) -> Option<TokenPrices> {
    if provider_id.is_empty() || model_id.is_empty() {
        return None;
    }
    sqlx::query_as::<_, PriceRow>(
        "SELECT input_micro_per_mtok, output_micro_per_mtok, \
                cached_input_micro_per_mtok, reasoning_micro_per_mtok \
         FROM model_prices \
         WHERE provider_id = ? AND model_id = ? AND effective_from <= ? \
         ORDER BY effective_from DESC LIMIT 1",
    )
    .bind(provider_id)
    .bind(model_id)
    .bind(at)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .map(Into::into)
}

/// Inserts or replaces the price card for `(provider, model, effective_from)`.
pub async fn set_price(
    pool: &SqlitePool,
    provider_id: &str,
    model_id: &str,
    effective_from: &str,
    prices: TokenPrices,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO model_prices (id, provider_id, model_id, input_micro_per_mtok, \
             output_micro_per_mtok, cached_input_micro_per_mtok, reasoning_micro_per_mtok, effective_from) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(provider_id, model_id, effective_from) DO UPDATE SET \
             input_micro_per_mtok = excluded.input_micro_per_mtok, \
             output_micro_per_mtok = excluded.output_micro_per_mtok, \
             cached_input_micro_per_mtok = excluded.cached_input_micro_per_mtok, \
             reasoning_micro_per_mtok = excluded.reasoning_micro_per_mtok",
    )
    .bind(engine::domain::ids::new_id())
    .bind(provider_id)
    .bind(model_id)
    .bind(prices.input_micro_per_mtok)
    .bind(prices.output_micro_per_mtok)
    .bind(prices.cached_input_micro_per_mtok)
    .bind(prices.reasoning_micro_per_mtok)
    .bind(effective_from)
    .execute(pool)
    .await?;
    Ok(())
}

/// All stored cards, newest effective date first within each
/// `(provider, model)`. `provider_id` / `model_id` narrow the listing when
/// non-empty.
pub async fn list_prices(
    pool: &SqlitePool,
    provider_id: Option<&str>,
    model_id: Option<&str>,
) -> Result<Vec<PriceEntry>, sqlx::Error> {
    let provider_id = provider_id.filter(|v| !v.is_empty());
    let model_id = model_id.filter(|v| !v.is_empty());
    let mut sql = String::from(
        "SELECT provider_id, model_id, input_micro_per_mtok, output_micro_per_mtok, \
                cached_input_micro_per_mtok, reasoning_micro_per_mtok, effective_from \
         FROM model_prices",
    );
    let mut clauses: Vec<&str> = Vec::new();
    if provider_id.is_some() {
        clauses.push("provider_id = ?");
    }
    if model_id.is_some() {
        clauses.push("model_id = ?");
    }
    if !clauses.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&clauses.join(" AND "));
    }
    sql.push_str(" ORDER BY provider_id ASC, model_id ASC, effective_from DESC");
    let mut query = sqlx::query_as::<_, PriceEntry>(sqlx::AssertSqlSafe(sql));
    if let Some(provider_id) = provider_id {
        query = query.bind(provider_id);
    }
    if let Some(model_id) = model_id {
        query = query.bind(model_id);
    }
    query.fetch_all(pool).await
}

/// Removes exactly one version. Returns `false` when no row matched.
pub async fn delete_price(
    pool: &SqlitePool,
    provider_id: &str,
    model_id: &str,
    effective_from: &str,
) -> bool {
    if provider_id.is_empty() || model_id.is_empty() || effective_from.is_empty() {
        return false;
    }
    sqlx::query(
        "DELETE FROM model_prices \
         WHERE provider_id = ? AND model_id = ? AND effective_from = ?",
    )
    .bind(provider_id)
    .bind(model_id)
    .bind(effective_from)
    .execute(pool)
    .await
    .map(|done| done.rows_affected() > 0)
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::money::TokenPrices;

    async fn temp_pool(tag: &str) -> (std::path::PathBuf, SqlitePool) {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-prices-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = crate::db::init_db(dir.join("test.db").to_str().unwrap())
            .await
            .unwrap();
        (dir, pool)
    }

    #[tokio::test]
    async fn price_lookup_is_pinned_to_the_request_timestamp() {
        let (dir, pool) = temp_pool("versioned").await;
        set_price(
            &pool,
            "p1",
            "m1",
            "2026-01-01 00:00:00",
            TokenPrices {
                input_micro_per_mtok: 1_000_000,
                output_micro_per_mtok: 2_000_000,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        set_price(
            &pool,
            "p1",
            "m1",
            "2026-06-01 00:00:00",
            TokenPrices {
                input_micro_per_mtok: 3_000_000,
                output_micro_per_mtok: 6_000_000,
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let old = price_at(&pool, "p1", "m1", "2026-03-01 12:00:00")
            .await
            .expect("old card in force");
        assert_eq!(old.input_micro_per_mtok, 1_000_000);
        let new = price_at(&pool, "p1", "m1", "2026-07-01 00:00:00")
            .await
            .expect("new card in force");
        assert_eq!(new.input_micro_per_mtok, 3_000_000);
        assert!(
            price_at(&pool, "p1", "m1", "2025-12-31 23:59:59")
                .await
                .is_none(),
            "nothing applies before the first effective date"
        );
        assert!(
            price_at(&pool, "p1", "other", "2026-07-01 00:00:00")
                .await
                .is_none(),
            "prices are per model"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn reinserting_the_same_effective_date_updates_the_card() {
        let (dir, pool) = temp_pool("upsert").await;
        let at = "2026-01-01 00:00:00";
        for input in [1_000_000_i64, 5_000_000_i64] {
            set_price(
                &pool,
                "p1",
                "m1",
                at,
                TokenPrices {
                    input_micro_per_mtok: input,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        }
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM model_prices")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 1, "one card per (provider, model, effective_from)");
        let price = price_at(&pool, "p1", "m1", at).await.unwrap();
        assert_eq!(price.input_micro_per_mtok, 5_000_000);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    async fn seed(pool: &SqlitePool, provider: &str, model: &str, at: &str, input: i64) {
        set_price(
            pool,
            provider,
            model,
            at,
            TokenPrices {
                input_micro_per_mtok: input,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn listing_filters_by_provider_and_model_newest_first() {
        let (dir, pool) = temp_pool("list").await;
        seed(&pool, "p1", "m1", "2026-01-01 00:00:00", 1_000_000).await;
        seed(&pool, "p1", "m1", "2026-06-01 00:00:00", 2_000_000).await;
        seed(&pool, "p1", "m2", "2026-02-01 00:00:00", 3_000_000).await;
        seed(&pool, "p2", "m1", "2026-03-01 00:00:00", 4_000_000).await;

        let all = list_prices(&pool, None, None).await.unwrap();
        assert_eq!(all.len(), 4);
        let p1m1: Vec<&PriceEntry> = all
            .iter()
            .filter(|e| e.provider_id == "p1" && e.model_id == "m1")
            .collect();
        assert_eq!(p1m1.len(), 2);
        assert_eq!(p1m1[0].effective_from, "2026-06-01 00:00:00");
        assert_eq!(p1m1[1].effective_from, "2026-01-01 00:00:00");

        let by_provider = list_prices(&pool, Some("p1"), None).await.unwrap();
        assert_eq!(by_provider.len(), 3);
        assert!(by_provider.iter().all(|e| e.provider_id == "p1"));

        let by_model = list_prices(&pool, None, Some("m1")).await.unwrap();
        assert_eq!(by_model.len(), 3);
        assert!(by_model.iter().all(|e| e.model_id == "m1"));

        assert_eq!(
            list_prices(&pool, Some("p1"), Some("m1"))
                .await
                .unwrap()
                .len(),
            2
        );
        assert!(
            list_prices(&pool, Some("nope"), None)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            list_prices(&pool, Some(""), None).await.unwrap().len(),
            4,
            "an empty filter lists everything"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn deleting_one_version_keeps_the_older_card_in_force() {
        let (dir, pool) = temp_pool("delete").await;
        seed(&pool, "p1", "m1", "2026-01-01 00:00:00", 1_000_000).await;
        seed(&pool, "p1", "m1", "2026-06-01 00:00:00", 2_000_000).await;
        seed(&pool, "p1", "m1", "2026-09-01 00:00:00", 3_000_000).await;

        assert!(
            delete_price(&pool, "p1", "m1", "2026-06-01 00:00:00").await,
            "the requested version is removed"
        );
        assert!(
            !delete_price(&pool, "p1", "m1", "2026-06-01 00:00:00").await,
            "deleting the same version twice reports no match"
        );

        let remaining = list_prices(&pool, Some("p1"), Some("m1")).await.unwrap();
        assert_eq!(remaining.len(), 2);
        assert_eq!(remaining[0].effective_from, "2026-09-01 00:00:00");
        assert_eq!(remaining[1].effective_from, "2026-01-01 00:00:00");

        let later = price_at(&pool, "p1", "m1", "2026-07-01 00:00:00")
            .await
            .expect("older card still applies after the deleted middle version");
        assert_eq!(later.input_micro_per_mtok, 1_000_000);

        assert!(delete_price(&pool, "p1", "m1", "2026-09-01 00:00:00").await);
        let switched = price_at(&pool, "p1", "m1", "2026-10-01 00:00:00")
            .await
            .expect("the oldest card is the only one left");
        assert_eq!(switched.input_micro_per_mtok, 1_000_000);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
