//! Cost estimate for a prospective chat request.
//!
//! Token counts are the engine's local heuristic (the same one used when an
//! upstream omits `usage`), and every candidate provider model is priced with
//! `model_prices` as of now. Money stays integer micro-USD the whole way:
//! components are summed in `i128` and rounded once by `engine::money`, so the
//! estimate uses exactly the arithmetic that bills a real request.

use std::collections::HashSet;

use axum::extract::State;
use axum::response::{IntoResponse, Json, Response};
use engine::SharedState;
use engine::domain::types::Message;
use engine::errors::ApiError;
use engine::money::{TokenCounts, cost_micro_usd};
use serde::{Deserialize, Serialize};

/// Completion budget assumed when the caller does not send `max_tokens`.
const DEFAULT_OUTPUT_TOKENS: u32 = 512;

#[derive(Debug, Deserialize)]
pub struct EstimateRequest {
    pub model: String,
    #[serde(default)]
    pub messages: Vec<serde_json::Value>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Serialize)]
struct EstimateOption {
    provider_id: String,
    provider_name: String,
    model: String,
    priced: bool,
    input_micro_usd: Option<i64>,
    output_micro_usd: Option<i64>,
    total_micro_usd: Option<i64>,
}

#[derive(Debug, sqlx::FromRow)]
struct ModelRow {
    provider_id: String,
    provider_name: String,
    provider_type: String,
    model_id: String,
    alias: Option<String>,
}

fn tail(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Mirrors the routing catalog's key set (`model_id`, its tail, `alias`, its
/// tail) so a target string produced by the dashboard resolves to the same
/// provider models the gateway would actually route to.
fn row_matches(row: &ModelRow, requested: &str) -> bool {
    let mut names: Vec<&str> = vec![row.model_id.as_str()];
    if let Some(alias) = non_blank(row.alias.as_deref()) {
        names.push(alias);
    }
    if let Some((prefix, rest)) = requested.split_once('/')
        && (row.provider_name == prefix || row.provider_type == prefix)
    {
        return names.iter().any(|name| *name == rest || tail(name) == rest);
    }
    names
        .iter()
        .any(|name| *name == requested || tail(name) == requested)
}

fn micro_for(prompt: i64, completion: i64, prices: engine::money::TokenPrices) -> i64 {
    cost_micro_usd(
        TokenCounts {
            prompt,
            completion,
            ..Default::default()
        },
        prices,
    )
}

pub async fn estimate(
    State(state): State<SharedState>,
    Json(body): Json<EstimateRequest>,
) -> Response {
    let requested = body.model.trim();
    if requested.is_empty() {
        return ApiError::bad_request("invalid_model", "model must not be empty").into_response();
    }
    if body.messages.is_empty() {
        return ApiError::bad_request("invalid_messages", "messages must not be empty")
            .into_response();
    }
    if body.max_tokens == Some(0) {
        return ApiError::bad_request("invalid_max_tokens", "max_tokens must be greater than zero")
            .into_response();
    }
    let mut messages = Vec::with_capacity(body.messages.len());
    for value in &body.messages {
        match serde_json::from_value::<Message>(value.clone()) {
            Ok(message) => messages.push(message),
            Err(_) => {
                return ApiError::bad_request(
                    "invalid_messages",
                    "every message must be an object with a role",
                )
                .into_response();
            }
        }
    }

    let prompt_tokens = engine::tokens::estimate_messages_tokens(&messages);
    let output_tokens = i64::from(body.max_tokens.unwrap_or(DEFAULT_OUTPUT_TOKENS));
    let at = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

    let rows = sqlx::query_as::<_, ModelRow>(
        "SELECT pm.provider_id, p.name AS provider_name, p.type AS provider_type, \
                pm.model_id, pm.alias \
         FROM provider_models pm JOIN providers p ON p.id = pm.provider_id \
         WHERE pm.enabled = 1 AND (pm.is_valid IS NULL OR pm.is_valid <> 0) \
           AND p.is_active = 1",
    )
    .fetch_all(&*state)
    .await
    .unwrap_or_default();

    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut options: Vec<EstimateOption> = Vec::new();
    for row in &rows {
        if !row_matches(row, requested)
            || !seen.insert((row.provider_id.clone(), row.model_id.clone()))
        {
            continue;
        }
        let prices =
            store::db::prices::price_at(&state, &row.provider_id, &row.model_id, &at).await;
        let option = match prices {
            Some(prices) => EstimateOption {
                provider_id: row.provider_id.clone(),
                provider_name: row.provider_name.clone(),
                model: row.model_id.clone(),
                priced: true,
                input_micro_usd: Some(micro_for(prompt_tokens, 0, prices)),
                output_micro_usd: Some(micro_for(0, output_tokens, prices)),
                total_micro_usd: Some(micro_for(prompt_tokens, output_tokens, prices)),
            },
            None => EstimateOption {
                provider_id: row.provider_id.clone(),
                provider_name: row.provider_name.clone(),
                model: row.model_id.clone(),
                priced: false,
                input_micro_usd: None,
                output_micro_usd: None,
                total_micro_usd: None,
            },
        };
        options.push(option);
    }

    // Cheapest first, unpriced last; provider/model tiebreak keeps the order
    // stable for the dashboard highlight.
    options.sort_by(|a, b| match (a.total_micro_usd, b.total_micro_usd) {
        (Some(left), Some(right)) => left
            .cmp(&right)
            .then_with(|| a.provider_name.cmp(&b.provider_name))
            .then_with(|| a.model.cmp(&b.model)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a
            .provider_name
            .cmp(&b.provider_name)
            .then_with(|| a.model.cmp(&b.model)),
    });

    Json(serde_json::json!({
        "data": {
            "prompt_tokens": prompt_tokens,
            "output_tokens": output_tokens,
            "options": options,
        }
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::StatusCode;
    use engine::money::TokenPrices;
    use serde_json::{Value, json};

    fn shared(pool: &sqlx::SqlitePool) -> SharedState {
        std::sync::Arc::new(pool.clone())
    }

    async fn call(state: &SharedState, body: Value) -> (StatusCode, Value) {
        let request: EstimateRequest = serde_json::from_value(body).unwrap();
        let response = estimate(State(state.clone()), Json(request)).await;
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn seed_provider(
        pool: &sqlx::SqlitePool,
        id: &str,
        name: &str,
        model: &str,
        alias: &str,
    ) {
        sqlx::query(
            "INSERT INTO providers (id, name, type, api_key, is_active) \
             VALUES (?, ?, 'openai', 'sk-test', 1)",
        )
        .bind(id)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO provider_models (provider_id, model_id, alias, is_valid, enabled) \
             VALUES (?, ?, ?, 1, 1)",
        )
        .bind(id)
        .bind(model)
        .bind(alias)
        .execute(pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn prices_the_prompt_and_output_tokens_with_money_rounding() {
        let pool = crate::tests::common::test_db("estimate-priced").await;
        seed_provider(&pool, "p1", "alpha", "m1", "fast").await;
        let prices = TokenPrices {
            input_micro_per_mtok: 2_000_000,
            output_micro_per_mtok: 4_000_000,
            cached_input_micro_per_mtok: None,
            reasoning_micro_per_mtok: None,
        };
        store::db::prices::set_price(&pool, "p1", "m1", "2020-01-01 00:00:00", prices)
            .await
            .unwrap();

        let state = shared(&pool);
        let (status, body) = call(
            &state,
            json!({
                "model": "alpha/fast",
                "messages": [{ "role": "user", "content": "hello world" }],
                "max_tokens": 100,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let data = &body["data"];
        assert_eq!(data["prompt_tokens"], 11);
        assert_eq!(data["output_tokens"], 100);
        let option = &data["options"][0];
        assert_eq!(option["provider_id"], "p1");
        assert_eq!(option["model"], "m1");
        assert_eq!(option["priced"], true);
        // (11 * 2_000_000 + 100 * 4_000_000) / 1_000_000, rounded half away
        // from zero exactly as `engine::money::cost_micro_usd` does.
        let expected = (11_i128 * 2_000_000 + 100_i128 * 4_000_000 + 500_000) / 1_000_000;
        assert_eq!(option["total_micro_usd"], i64::try_from(expected).unwrap());
        assert_eq!(option["input_micro_usd"], 22);
        assert_eq!(option["output_micro_usd"], 400);
    }

    #[tokio::test]
    async fn model_without_price_is_reported_unpriced() {
        let pool = crate::tests::common::test_db("estimate-unpriced").await;
        seed_provider(&pool, "p2", "beta", "m2", "cheap").await;
        let state = shared(&pool);
        let (status, body) = call(
            &state,
            json!({
                "model": "beta/m2",
                "messages": [{ "role": "user", "content": "hi" }],
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["data"]["output_tokens"], DEFAULT_OUTPUT_TOKENS);
        let option = &body["data"]["options"][0];
        assert_eq!(option["priced"], false);
        assert!(option["total_micro_usd"].is_null());
        assert!(option["input_micro_usd"].is_null());
        assert!(option["output_micro_usd"].is_null());
    }

    #[tokio::test]
    async fn empty_model_is_rejected_with_the_error_envelope() {
        let pool = crate::tests::common::test_db("estimate-invalid").await;
        let state = shared(&pool);
        let (status, body) = call(
            &state,
            json!({
                "model": "  ",
                "messages": [{ "role": "user", "content": "hi" }],
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], "invalid_model");
        assert!(body["error"]["message"].is_string());
    }
}
