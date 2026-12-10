use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::Deserialize;
use serde_json::json;
pub async fn get_catalog(State(state): State<providers::proxy::AppState>) -> impl IntoResponse {
    let entries = state.engine.catalog_snapshot().await;
    Json(json!({ "data": entries, "count": entries.len() }))
}
#[derive(Debug, Deserialize)]
pub struct CatalogEdit {
    pub model_id: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub response_footer: Option<String>,
    #[serde(default)]
    pub modality: Option<String>,
}
fn norm(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
const MODALITIES: [&str; 4] = ["text", "vision", "image", "video"];
fn valid_modality(value: Option<String>) -> Result<Option<Option<String>>, String> {
    let Some(v) = value else {
        return Ok(None);
    };
    let v = v.trim().to_lowercase();
    if v.is_empty() {
        return Ok(Some(None));
    }
    MODALITIES
        .contains(&v.as_str())
        .then_some(Some(Some(v)))
        .ok_or_else(|| format!("modality must be one of: {}", MODALITIES.join(", ")))
}
pub async fn update_provider_model(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path(provider_id): axum::extract::Path<String>,
    Json(edit): Json<CatalogEdit>,
) -> impl IntoResponse {
    let alias = norm(edit.alias);
    let prompt = norm(edit.system_prompt);
    let footer = norm(edit.response_footer);
    if alias.is_some() {
        let clone_of: Option<Option<String>> = sqlx::query_scalar(
            "SELECT clone_of FROM provider_models WHERE provider_id = ? AND model_id = ?",
        )
        .bind(&provider_id)
        .bind(&edit.model_id)
        .fetch_optional(&*state.pool)
        .await
        .ok()
        .flatten();
        if clone_of.is_some_and(|c| c.is_some()) {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body(
                    "catalog_clone_alias_unsupported",
                    "a cloned model is addressed by its own name; clear the alias to edit this row",
                ),
            )
                .into_response();
        }
    }
    let (sent, value) = match valid_modality(edit.modality) {
        Ok(None) => (false, None::<Option<String>>),
        Ok(m @ Some(_)) => (true, m),
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("catalog_invalid", e),
            )
                .into_response();
        }
    };
    let res = sqlx::query(
        "UPDATE provider_models SET alias = ?, system_prompt = ?, response_footer = ?, \
             modality = CASE WHEN ? THEN ? ELSE modality END \
         WHERE provider_id = ? AND model_id = ?",
    )
    .bind(&alias)
    .bind(&prompt)
    .bind(&footer)
    .bind(sent)
    .bind(&value)
    .bind(&provider_id)
    .bind(&edit.model_id)
    .execute(&*state.pool)
    .await;
    match res {
        Ok(r) if r.rows_affected() == 0 => (
            StatusCode::NOT_FOUND,
            engine::errors::body(
                "catalog_model_not_found",
                "model not found for this provider",
            ),
        )
            .into_response(),
        Ok(_) => {
            let _ = state.engine.refresh_cache().await;
            engine::domain::events::publish_board("models");
            (
                StatusCode::OK,
                Json(json!({
                    "provider_id": provider_id,
                    "model_id": edit.model_id,
                    "alias": alias,
                    "system_prompt": prompt,
                    "response_footer": footer
                })),
            )
                .into_response()
        }
        Err(e) => crate::transport::api::internal_error("catalog", e),
    }
}
#[derive(Debug, Deserialize)]
pub struct AddModelInput {
    pub model_id: String,
    #[serde(default)]
    pub display_name: Option<String>,
}
pub async fn add_provider_model(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path(provider_id): axum::extract::Path<String>,
    Json(input): Json<AddModelInput>,
) -> impl IntoResponse {
    let model_id = input.model_id.trim().to_string();
    if model_id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("catalog_model_id_required", "model_id is required"),
        )
            .into_response();
    }
    let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM providers WHERE id = ?")
        .bind(&provider_id)
        .fetch_one(&*state.pool)
        .await
        .unwrap_or(0);
    if exists == 0 {
        return (
            StatusCode::NOT_FOUND,
            engine::errors::body("catalog_provider_not_found", "provider not found"),
        )
            .into_response();
    }
    let display = input
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let res = sqlx::query(
        "INSERT INTO provider_models (id, provider_id, model_id, display_name, source) VALUES (?, ?, ?, ?, 'manual') \
         ON CONFLICT(provider_id, model_id) DO UPDATE SET display_name = excluded.display_name, source = 'manual'",
    )
    .bind(engine::domain::ids::new_id())
    .bind(&provider_id)
    .bind(&model_id)
    .bind(display)
    .execute(&*state.pool)
    .await;
    match res {
        Ok(_) => {
            let _ = state.engine.refresh_cache().await;
            engine::domain::events::publish_board("models");
            (
                StatusCode::OK,
                Json(json!({ "provider_id": provider_id, "model_id": model_id })),
            )
                .into_response()
        }
        Err(e) => crate::transport::api::internal_error("catalog", e),
    }
}
#[derive(Debug, Deserialize)]
pub struct CloneModelInput {
    pub source_model_id: String,
    pub name: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub system_prompt: Option<String>,
}
pub async fn clone_provider_model(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path(provider_id): axum::extract::Path<String>,
    Json(input): Json<CloneModelInput>,
) -> impl IntoResponse {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "catalog_clone_name_required",
                "a name for the cloned model is required",
            ),
        )
            .into_response();
    }
    if name.len() > 128 || name.contains('/') || name.chars().any(char::is_control) {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "catalog_clone_name_invalid",
                "a clone name must be 1-128 characters, contain no '/' and no control characters",
            ),
        )
            .into_response();
    }
    if name == input.source_model_id.trim() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "catalog_clone_name_invalid",
                "the clone name must differ from the source model id",
            ),
        )
            .into_response();
    }
    let source = sqlx::query_as::<_, (Option<String>, Option<i64>)>(
        "SELECT clone_of, context_length FROM provider_models \
         WHERE provider_id = ? AND model_id = ?",
    )
    .bind(&provider_id)
    .bind(input.source_model_id.trim())
    .fetch_optional(&*state.pool)
    .await;
    let (clone_of, context_length) = match source {
        Ok(Some(row)) => row,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                engine::errors::body(
                    "catalog_clone_source_not_found",
                    "the source model was not found for this provider",
                ),
            )
                .into_response();
        }
        Err(e) => return crate::transport::api::internal_error("catalog", e),
    };
    if clone_of.is_some() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "catalog_clone_source_is_clone",
                "clone from an original model, not from another clone",
            ),
        )
            .into_response();
    }
    let taken: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM provider_models WHERE provider_id = ? \
         AND (model_id = ? OR (alias IS NOT NULL AND trim(alias) = ?))",
    )
    .bind(&provider_id)
    .bind(&name)
    .bind(&name)
    .fetch_one(&*state.pool)
    .await
    .unwrap_or(0);
    let shadows_tail: bool = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT model_id, alias FROM provider_models WHERE provider_id = ?",
    )
    .bind(&provider_id)
    .fetch_all(&*state.pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .any(|(mid, alias)| {
        let mid_tail = mid.rsplit('/').next().unwrap_or(&mid);
        let alias_tail = alias
            .as_deref()
            .map(|a| a.rsplit('/').next().unwrap_or(a).trim().to_string());
        mid_tail == name || alias_tail.as_deref() == Some(name.as_str())
    });
    if taken > 0 || shadows_tail {
        return (
            StatusCode::CONFLICT,
            engine::errors::body(
                "catalog_clone_name_taken",
                "this provider already serves a model or alias with that name",
            ),
        )
            .into_response();
    }
    let prompt = norm(input.system_prompt);
    let display = input
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| name.clone());
    let res = sqlx::query(
        "INSERT INTO provider_models (id, provider_id, model_id, display_name, clone_of, \
             system_prompt, context_length, source) VALUES (?, ?, ?, ?, ?, ?, ?, 'clone')",
    )
    .bind(engine::domain::ids::new_id())
    .bind(&provider_id)
    .bind(&name)
    .bind(&display)
    .bind(input.source_model_id.trim())
    .bind(&prompt)
    .bind(context_length)
    .execute(&*state.pool)
    .await;
    match res {
        Ok(_) => {
            let _ = state.engine.refresh_cache().await;
            engine::domain::events::publish_board("models");
            (
                StatusCode::OK,
                Json(json!({
                    "provider_id": provider_id,
                    "model_id": name,
                    "clone_of": input.source_model_id.trim(),
                    "display_name": display,
                    "system_prompt": prompt,
                })),
            )
                .into_response()
        }
        Err(e) if e.to_string().contains("UNIQUE") => (
            StatusCode::CONFLICT,
            engine::errors::body(
                "catalog_clone_name_taken",
                "this provider already serves a model or alias with that name",
            ),
        )
            .into_response(),
        Err(e) => crate::transport::api::internal_error("catalog", e),
    }
}
pub async fn delete_clone_children(
    pool: &sqlx::SqlitePool,
    provider_id: &str,
    model_id: &str,
) -> Result<u64, sqlx::Error> {
    let clone_of: Option<Option<String>> = sqlx::query_scalar(
        "SELECT clone_of FROM provider_models WHERE provider_id = ? AND model_id = ?",
    )
    .bind(provider_id)
    .bind(model_id)
    .fetch_optional(pool)
    .await?;
    if !clone_of.is_some_and(|c| c.is_none()) {
        return Ok(0);
    }
    let r = sqlx::query("DELETE FROM provider_models WHERE provider_id = ? AND clone_of = ?")
        .bind(provider_id)
        .bind(model_id)
        .execute(pool)
        .await?;
    Ok(r.rows_affected())
}
pub async fn delete_provider_model(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path((provider_id, model_id)): axum::extract::Path<(String, String)>,
) -> impl IntoResponse {
    if let Err(e) = delete_clone_children(&state.pool, &provider_id, &model_id).await {
        return crate::transport::api::internal_error("catalog", e);
    }
    let res = sqlx::query("DELETE FROM provider_models WHERE provider_id = ? AND model_id = ?")
        .bind(&provider_id)
        .bind(&model_id)
        .execute(&*state.pool)
        .await;
    match res {
        Ok(r) if r.rows_affected() == 0 => (
            StatusCode::NOT_FOUND,
            engine::errors::body(
                "catalog_model_not_found",
                "model not found for this provider",
            ),
        )
            .into_response(),
        Ok(_) => {
            let _ = state.engine.refresh_cache().await;
            engine::domain::events::publish_board("models");
            (
                StatusCode::OK,
                Json(json!({ "deleted": true, "provider_id": provider_id, "model_id": model_id })),
            )
                .into_response()
        }
        Err(e) => crate::transport::api::internal_error("catalog", e),
    }
}
#[derive(Debug, Deserialize)]
pub struct CatalogReset {
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub alias: bool,
    #[serde(default)]
    pub system_prompt: bool,
    #[serde(default)]
    pub response_footer: bool,
}
impl CatalogReset {
    fn set_clause(&self) -> Option<String> {
        let mut clauses: Vec<&'static str> = Vec::new();
        if self.alias {
            clauses.push("alias = NULL");
        }
        if self.system_prompt {
            clauses.push("system_prompt = NULL");
        }
        if self.response_footer {
            clauses.push("response_footer = NULL");
        }
        if clauses.is_empty() {
            None
        } else {
            Some(clauses.join(", "))
        }
    }
    fn bulk_guard(&self) -> String {
        let mut predicates: Vec<&'static str> = Vec::new();
        if self.alias {
            predicates.push("alias IS NOT NULL");
        }
        if self.system_prompt {
            predicates.push("system_prompt IS NOT NULL");
        }
        if self.response_footer {
            predicates.push("response_footer IS NOT NULL");
        }
        format!("({})", predicates.join(" OR "))
    }
}
fn no_fields_selected() -> axum::response::Response {
    (
        StatusCode::BAD_REQUEST,
        engine::errors::body(
            "catalog_reset_empty",
            "select alias, system_prompt and/or response_footer to reset",
        ),
    )
        .into_response()
}
pub async fn reset_provider_model(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path(provider_id): axum::extract::Path<String>,
    Json(body): Json<CatalogReset>,
) -> impl IntoResponse {
    let set = match body.set_clause() {
        Some(s) => s,
        None => return no_fields_selected(),
    };
    let sql = match &body.model_id {
        Some(_) => {
            format!("UPDATE provider_models SET {set} WHERE provider_id = ? AND model_id = ?")
        }
        None => format!(
            "UPDATE provider_models SET {set} WHERE provider_id = ? AND {}",
            body.bulk_guard()
        ),
    };
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&provider_id);
    if let Some(mid) = &body.model_id {
        q = q.bind(mid);
    }
    match q.execute(&*state.pool).await {
        Ok(r) if r.rows_affected() == 0 && body.model_id.is_some() => (
            StatusCode::NOT_FOUND,
            engine::errors::body(
                "catalog_model_not_found",
                "model not found for this provider",
            ),
        )
            .into_response(),
        Ok(r) => {
            let _ = state.engine.refresh_cache().await;
            engine::domain::events::publish_board("models");
            (
                StatusCode::OK,
                Json(json!({
                    "updated": r.rows_affected(),
                    "alias": body.alias,
                    "system_prompt": body.system_prompt,
                    "response_footer": body.response_footer
                })),
            )
                .into_response()
        }
        Err(e) => crate::transport::api::internal_error("catalog", e),
    }
}
#[derive(Debug, Deserialize)]
pub struct CatalogToggle {
    pub model_id: String,
    pub enabled: bool,
}
pub async fn set_provider_model_enabled(
    State(state): State<providers::proxy::AppState>,
    axum::extract::Path(provider_id): axum::extract::Path<String>,
    Json(toggle): Json<CatalogToggle>,
) -> impl IntoResponse {
    let res = sqlx::query(
        "UPDATE provider_models SET enabled = ? WHERE provider_id = ? AND model_id = ?",
    )
    .bind(toggle.enabled)
    .bind(&provider_id)
    .bind(&toggle.model_id)
    .execute(&*state.pool)
    .await;
    match res {
        Ok(r) if r.rows_affected() == 0 => (
            StatusCode::NOT_FOUND,
            engine::errors::body(
                "catalog_model_not_found",
                "model not found for this provider",
            ),
        )
            .into_response(),
        Ok(_) => {
            let _ = state.engine.refresh_cache().await;
            engine::domain::events::publish_board("models");
            (
                StatusCode::OK,
                Json(json!({
                    "provider_id": provider_id,
                    "model_id": toggle.model_id,
                    "enabled": toggle.enabled
                })),
            )
                .into_response()
        }
        Err(e) => crate::transport::api::internal_error("catalog", e),
    }
}
