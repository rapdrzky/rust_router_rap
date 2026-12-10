use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::json;

use crate::transport::api::internal_error;

/// Largest accepted price: 1_000_000_000 micro-USD per million tokens, i.e.
/// 1000 USD per million tokens.
const MAX_MICRO_PER_MTOK: i64 = 1_000_000_000;

fn error_response(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({
            "error": {
                "message": message,
                "type": "invalid_request_error",
                "code": code,
            }
        })),
    )
        .into_response()
}

fn bad_request(message: &str) -> Response {
    error_response(StatusCode::BAD_REQUEST, "invalid_price", message)
}

/// Accepts `YYYY-MM-DD` and `YYYY-MM-DD HH:MM:SS`, normalising a bare date to
/// midnight so the stored `effective_from` always has one shape.
fn normalize_effective_from(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.len() == 10 {
        let date = chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
            .map_err(|_| "effective_from must be YYYY-MM-DD or YYYY-MM-DD HH:MM:SS".to_string())?;
        return Ok(date.format("%Y-%m-%d 00:00:00").to_string());
    }
    let stamp = chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S")
        .map_err(|_| "effective_from must be YYYY-MM-DD or YYYY-MM-DD HH:MM:SS".to_string())?;
    Ok(stamp.format("%Y-%m-%d %H:%M:%S").to_string())
}

fn check_price(field: &str, value: i64) -> Result<(), String> {
    if !(0..=MAX_MICRO_PER_MTOK).contains(&value) {
        return Err(format!(
            "{field} must be between 0 and {MAX_MICRO_PER_MTOK} micro-USD per Mtok"
        ));
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct PriceQuery {
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
}

pub async fn list_prices(
    State(state): State<AppState>,
    Query(query): Query<PriceQuery>,
) -> Response {
    let entries = store::db::prices::list_prices(
        &state.pool,
        query.provider_id.as_deref(),
        query.model_id.as_deref(),
    )
    .await;
    Json(json!({ "data": entries })).into_response()
}

#[derive(Debug, Deserialize)]
pub struct PriceInput {
    pub provider_id: String,
    pub model_id: String,
    pub effective_from: String,
    pub input_micro_per_mtok: i64,
    pub output_micro_per_mtok: i64,
    #[serde(default)]
    pub cached_input_micro_per_mtok: Option<i64>,
    #[serde(default)]
    pub reasoning_micro_per_mtok: Option<i64>,
}

pub async fn put_price(State(state): State<AppState>, Json(body): Json<PriceInput>) -> Response {
    let provider_id = body.provider_id.trim();
    let model_id = body.model_id.trim();
    if provider_id.is_empty() {
        return bad_request("provider_id is required");
    }
    if model_id.is_empty() {
        return bad_request("model_id is required");
    }
    let effective_from = match normalize_effective_from(&body.effective_from) {
        Ok(value) => value,
        Err(message) => return bad_request(&message),
    };
    if let Err(message) = check_price("input_micro_per_mtok", body.input_micro_per_mtok) {
        return bad_request(&message);
    }
    if let Err(message) = check_price("output_micro_per_mtok", body.output_micro_per_mtok) {
        return bad_request(&message);
    }
    if let Some(value) = body.cached_input_micro_per_mtok
        && let Err(message) = check_price("cached_input_micro_per_mtok", value)
    {
        return bad_request(&message);
    }
    if let Some(value) = body.reasoning_micro_per_mtok
        && let Err(message) = check_price("reasoning_micro_per_mtok", value)
    {
        return bad_request(&message);
    }

    match sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM providers WHERE id = ?")
        .bind(provider_id)
        .fetch_one(&*state.pool)
        .await
    {
        Ok(0) => {
            return error_response(
                StatusCode::NOT_FOUND,
                "provider_not_found",
                "no provider with that id",
            );
        }
        Ok(_) => {}
        Err(e) => return internal_error("price provider lookup", e),
    }

    let prices = engine::money::TokenPrices {
        input_micro_per_mtok: body.input_micro_per_mtok,
        output_micro_per_mtok: body.output_micro_per_mtok,
        cached_input_micro_per_mtok: body.cached_input_micro_per_mtok,
        reasoning_micro_per_mtok: body.reasoning_micro_per_mtok,
    };
    if let Err(e) =
        store::db::prices::set_price(&state.pool, provider_id, model_id, &effective_from, prices)
            .await
    {
        return internal_error("price upsert", e);
    }
    crate::transport::api::refresh_routing(&state, "price update").await;

    let saved = store::db::prices::list_prices(&state.pool, Some(provider_id), Some(model_id))
        .await
        .into_iter()
        .find(|entry| entry.effective_from == effective_from);
    match saved {
        Some(entry) => Json(json!({ "data": entry })).into_response(),
        None => internal_error("price read back", "saved entry is missing"),
    }
}

#[derive(Debug, Deserialize)]
pub struct PriceDeleteQuery {
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub effective_from: Option<String>,
}

pub async fn delete_price(
    State(state): State<AppState>,
    Query(query): Query<PriceDeleteQuery>,
) -> Response {
    let provider_id = query.provider_id.as_deref().unwrap_or("").trim();
    let model_id = query.model_id.as_deref().unwrap_or("").trim();
    if provider_id.is_empty() || model_id.is_empty() {
        return bad_request("provider_id and model_id are required");
    }
    let raw_effective = query.effective_from.as_deref().unwrap_or("");
    let effective_from = match normalize_effective_from(raw_effective) {
        Ok(value) => value,
        Err(message) => return bad_request(&message),
    };

    match store::db::prices::delete_price(&state.pool, provider_id, model_id, &effective_from).await
    {
        true => {
            crate::transport::api::refresh_routing(&state, "price delete").await;
            Json(json!({ "deleted": true })).into_response()
        }
        false => error_response(
            StatusCode::NOT_FOUND,
            "price_not_found",
            "no price card for that provider, model, and effective date",
        ),
    }
}
