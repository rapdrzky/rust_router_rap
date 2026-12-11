use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use engine::SharedState;
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::{Value, json};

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
    let entries = match entries {
        Ok(entries) => entries,
        Err(e) => return internal_error("price list", e),
    };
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

    let saved = match store::db::prices::list_prices(&state.pool, Some(provider_id), Some(model_id))
        .await
    {
        Ok(entries) => entries
            .into_iter()
            .find(|entry| entry.effective_from == effective_from),
        Err(e) => return internal_error("price read back", e),
    };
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

/// One row of a price import. `provider` accepts either the provider id or its
/// unique name (case-insensitive); `effective_from` defaults to the current
/// WIB wall clock when omitted or null.
#[derive(Debug, Deserialize)]
pub struct PriceImportRow {
    pub provider: String,
    pub model: String,
    pub input_micro_per_mtok: i64,
    pub output_micro_per_mtok: i64,
    #[serde(default)]
    pub cached_input_micro_per_mtok: Option<i64>,
    #[serde(default)]
    pub reasoning_micro_per_mtok: Option<i64>,
    #[serde(default)]
    pub effective_from: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PriceImportRequest {
    pub rows: Vec<PriceImportRow>,
}

#[derive(sqlx::FromRow)]
struct ProviderLookup {
    id: String,
    name: String,
}

struct ImportWrite {
    provider_id: String,
    model_id: String,
    effective_from: String,
    prices: engine::money::TokenPrices,
}

struct ImportPlan {
    added: Vec<Value>,
    changed: Vec<Value>,
    unchanged: i64,
    errors: Vec<Value>,
    writes: Vec<ImportWrite>,
}

fn import_row_error(
    errors: &mut Vec<Value>,
    row: usize,
    provider: &str,
    model: &str,
    message: impl Into<String>,
) {
    errors.push(json!({
        "row": row,
        "provider": provider,
        "model": model,
        "message": message.into(),
    }));
}

fn price_values_json(prices: &engine::money::TokenPrices) -> Value {
    json!({
        "input_micro_per_mtok": prices.input_micro_per_mtok,
        "output_micro_per_mtok": prices.output_micro_per_mtok,
        "cached_input_micro_per_mtok": prices.cached_input_micro_per_mtok,
        "reasoning_micro_per_mtok": prices.reasoning_micro_per_mtok,
    })
}

fn current_price_json(entry: &store::db::prices::PriceEntry) -> Value {
    json!({
        "input_micro_per_mtok": entry.input_micro_per_mtok,
        "output_micro_per_mtok": entry.output_micro_per_mtok,
        "cached_input_micro_per_mtok": entry.cached_input_micro_per_mtok,
        "reasoning_micro_per_mtok": entry.reasoning_micro_per_mtok,
        "effective_from": entry.effective_from,
    })
}

/// Resolves every row against the provider list and the price card currently
/// in force (latest `effective_from` at or before now, WIB). Nothing is written
/// here; `writes` carries the versions apply is allowed to persist.
async fn build_import_plan(
    pool: &SharedState,
    body: &PriceImportRequest,
) -> Result<ImportPlan, Response> {
    let providers = sqlx::query_as::<_, ProviderLookup>("SELECT id, name FROM providers")
        .fetch_all(&**pool)
        .await
        .map_err(|e| internal_error("price import provider list", e))?;
    let entries = store::db::prices::list_prices(pool, None, None)
        .await
        .map_err(|e| internal_error("price import price list", e))?;

    let now = engine::domain::time::now_wib();
    let mut current: HashMap<(String, String), &store::db::prices::PriceEntry> = HashMap::new();
    for entry in &entries {
        if entry.effective_from.as_str() <= now.as_str() {
            current
                .entry((entry.provider_id.clone(), entry.model_id.clone()))
                .or_insert(entry);
        }
    }

    let mut plan = ImportPlan {
        added: Vec::new(),
        changed: Vec::new(),
        unchanged: 0,
        errors: Vec::new(),
        writes: Vec::new(),
    };
    let mut seen: HashSet<(String, String, String)> = HashSet::new();

    for (index, row) in body.rows.iter().enumerate() {
        let row_no = index + 1;
        let provider_raw = row.provider.trim();
        let model = row.model.trim();
        if provider_raw.is_empty() {
            import_row_error(
                &mut plan.errors,
                row_no,
                provider_raw,
                model,
                "provider is required",
            );
            continue;
        }
        let provider = providers
            .iter()
            .find(|p| p.id == provider_raw)
            .or_else(|| {
                providers
                    .iter()
                    .find(|p| p.id.eq_ignore_ascii_case(provider_raw))
            })
            .or_else(|| {
                providers
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(provider_raw))
            });
        let provider = match provider {
            Some(provider) => provider,
            None => {
                import_row_error(
                    &mut plan.errors,
                    row_no,
                    provider_raw,
                    model,
                    format!("provider {provider_raw:?} was not found by id or name"),
                );
                continue;
            }
        };
        if model.is_empty() {
            import_row_error(
                &mut plan.errors,
                row_no,
                provider_raw,
                model,
                "model is required",
            );
            continue;
        }
        let prices = engine::money::TokenPrices {
            input_micro_per_mtok: row.input_micro_per_mtok,
            output_micro_per_mtok: row.output_micro_per_mtok,
            cached_input_micro_per_mtok: row.cached_input_micro_per_mtok,
            reasoning_micro_per_mtok: row.reasoning_micro_per_mtok,
        };
        let mut valid = true;
        for (field, value) in [
            ("input_micro_per_mtok", prices.input_micro_per_mtok),
            ("output_micro_per_mtok", prices.output_micro_per_mtok),
        ] {
            if let Err(message) = check_price(field, value) {
                import_row_error(&mut plan.errors, row_no, provider_raw, model, message);
                valid = false;
            }
        }
        for (field, value) in [
            (
                "cached_input_micro_per_mtok",
                prices.cached_input_micro_per_mtok,
            ),
            ("reasoning_micro_per_mtok", prices.reasoning_micro_per_mtok),
        ] {
            if let Some(value) = value
                && let Err(message) = check_price(field, value)
            {
                import_row_error(&mut plan.errors, row_no, provider_raw, model, message);
                valid = false;
            }
        }
        if !valid {
            continue;
        }
        let effective_from = match row.effective_from.as_deref() {
            Some(raw) if !raw.trim().is_empty() => match normalize_effective_from(raw) {
                Ok(value) => value,
                Err(message) => {
                    import_row_error(&mut plan.errors, row_no, provider_raw, model, message);
                    continue;
                }
            },
            _ => now.clone(),
        };
        if !seen.insert((
            provider.id.clone(),
            model.to_string(),
            effective_from.clone(),
        )) {
            import_row_error(
                &mut plan.errors,
                row_no,
                provider_raw,
                model,
                "duplicate provider, model, and effective_from in the import",
            );
            continue;
        }

        let key = (provider.id.clone(), model.to_string());
        match current.get(&key) {
            None => {
                plan.added.push(json!({
                    "provider": provider.name,
                    "provider_id": provider.id,
                    "model": model,
                    "effective_from": effective_from,
                    "new": price_values_json(&prices),
                }));
            }
            Some(entry) => {
                let old = engine::money::TokenPrices {
                    input_micro_per_mtok: entry.input_micro_per_mtok,
                    output_micro_per_mtok: entry.output_micro_per_mtok,
                    cached_input_micro_per_mtok: entry.cached_input_micro_per_mtok,
                    reasoning_micro_per_mtok: entry.reasoning_micro_per_mtok,
                };
                if old == prices {
                    plan.unchanged += 1;
                    continue;
                }
                plan.changed.push(json!({
                    "provider": provider.name,
                    "provider_id": provider.id,
                    "model": model,
                    "effective_from": effective_from,
                    "old": current_price_json(entry),
                    "new": price_values_json(&prices),
                }));
            }
        }
        plan.writes.push(ImportWrite {
            provider_id: provider.id.clone(),
            model_id: model.to_string(),
            effective_from,
            prices,
        });
    }

    Ok(plan)
}

fn import_summary(plan: &ImportPlan, applied: Option<usize>) -> Value {
    let mut summary = json!({
        "added": plan.added,
        "changed": plan.changed,
        "unchanged": plan.unchanged,
        "errors": plan.errors,
    });
    if let Some(applied) = applied {
        summary["applied"] = json!(applied);
    }
    summary
}

fn empty_import() -> Response {
    bad_request("rows must contain at least one entry")
}

pub async fn import_preview(
    State(pool): State<SharedState>,
    Json(body): Json<PriceImportRequest>,
) -> Response {
    if body.rows.is_empty() {
        return empty_import();
    }
    let plan = match build_import_plan(&pool, &body).await {
        Ok(plan) => plan,
        Err(response) => return response,
    };
    Json(import_summary(&plan, None)).into_response()
}

pub async fn import_apply(
    State(pool): State<SharedState>,
    Json(body): Json<PriceImportRequest>,
) -> Response {
    if body.rows.is_empty() {
        return empty_import();
    }
    let plan = match build_import_plan(&pool, &body).await {
        Ok(plan) => plan,
        Err(response) => return response,
    };
    let applied = plan.writes.len();
    for write in &plan.writes {
        if let Err(e) = store::db::prices::set_price(
            &pool,
            &write.provider_id,
            &write.model_id,
            &write.effective_from,
            write.prices,
        )
        .await
        {
            return internal_error("price import write", e);
        }
    }
    Json(import_summary(&plan, Some(applied))).into_response()
}
