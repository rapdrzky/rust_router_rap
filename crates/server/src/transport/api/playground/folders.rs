use super::sessions::not_found;
use crate::transport::api::internal_error;
use axum::extract::{Json, Path, Query, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use engine::SharedState;
use engine::domain::time::now_wib;
#[allow(clippy::result_large_err)]
async fn ensure_owned(
    pool: &SharedState,
    headers: &HeaderMap,
    table: &str,
    id: &str,
) -> Result<(), Response> {
    let Some(key_id) = super::scope_key_for(pool, headers).await? else {
        return Ok(());
    };
    let owned: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM {} WHERE id = ? AND key_id = ?",
        table
    )))
    .bind(id)
    .bind(key_id)
    .fetch_one(pool.as_ref())
    .await
    .unwrap_or(0);
    if owned == 0 {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": { "code": engine::codes::USER_FORBIDDEN, "message": "Not yours" } })),
        )
            .into_response())
    } else {
        Ok(())
    }
}
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Debug, sqlx::FromRow)]
struct ProjectRow {
    id: String,
    name: String,
    created_at: String,
    updated_at: String,
}
impl ProjectRow {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }
}
#[derive(Debug, sqlx::FromRow)]
struct FolderRow {
    id: String,
    name: String,
    project_id: Option<i64>,
    created_at: String,
    updated_at: String,
}
impl FolderRow {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "project_id": self.project_id,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ProjectInput {
    pub name: String,
}
#[derive(Debug, Default, Deserialize)]
pub struct ProjectUpdate {
    pub name: Option<String>,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct FolderInput {
    pub name: String,
    pub project_id: Option<i64>,
}
#[derive(Debug, Default, Deserialize)]
pub struct FolderUpdate {
    pub name: Option<String>,
    pub project_id: Option<Option<i64>>,
}
pub async fn playground_list_projects(
    State(pool): State<SharedState>,
    headers: HeaderMap,
) -> Response {
    let key_id = match super::scope_key_for(&pool, &headers).await {
        Ok(key_id) => key_id,
        Err(resp) => return resp,
    };
    let rows = if let Some(k) = key_id {
        sqlx::query_as::<_, ProjectRow>(
                "SELECT id, name, created_at, updated_at FROM playground_projects WHERE key_id = ? ORDER BY name",
            )
            .bind(k)
            .fetch_all(&*pool)
            .await
    } else {
        sqlx::query_as::<_, ProjectRow>(
            "SELECT id, name, created_at, updated_at FROM playground_projects ORDER BY name",
        )
        .fetch_all(&*pool)
        .await
    };
    match rows {
        Ok(rows) => Json(json!({ "data": rows.iter().map(ProjectRow::json).collect::<Vec<_>>() }))
            .into_response(),
        Err(e) => internal_error("playground projects", e),
    }
}
pub async fn playground_create_project(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Json(input): Json<ProjectInput>,
) -> Response {
    let key_id = match super::scope_key_for(&pool, &headers).await {
        Ok(key_id) => key_id,
        Err(resp) => return resp,
    };
    let now = now_wib();
    let name = input.name.trim();
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("playground_name_required", "name required"),
        )
            .into_response();
    }
    let id = engine::domain::ids::new_id();
    match sqlx::query(
            "INSERT INTO playground_projects (id, name, key_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(name)
        .bind(key_id)
        .bind(&now)
        .bind(&now)
        .execute(&*pool)
        .await
        {
            Ok(_) => {
                match sqlx::query_as::<_, ProjectRow>(
                    "SELECT id, name, created_at, updated_at FROM playground_projects WHERE id = ?",
                )
                .bind(&id)
                .fetch_optional(&*pool)
                .await
                {
                    Ok(Some(row)) => (StatusCode::CREATED, Json(row.json())).into_response(),
                    Ok(None) => internal_error("playground projects", "vanished after insert"),
                    Err(e) => internal_error("playground projects", e),
                }
            }
            Err(e) => internal_error("playground projects", e),
        }
}
pub async fn playground_update_project(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ProjectUpdate>,
) -> Response {
    if let Err(resp) = ensure_owned(&pool, &headers, "playground_projects", &id).await {
        return resp;
    }
    if body.name.is_none() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("playground_nothing_to_update", "nothing to update"),
        )
            .into_response();
    }
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM playground_projects WHERE id = ?")
        .bind(&id)
        .fetch_optional(&*pool)
        .await
        .unwrap_or(None);
    if exists.is_none() {
        return not_found();
    }
    if let Some(name) = body.name
        && let Err(e) =
            sqlx::query("UPDATE playground_projects SET name = ?, updated_at = ? WHERE id = ?")
                .bind(name.trim())
                .bind(now_wib())
                .bind(id)
                .execute(&*pool)
                .await
    {
        return internal_error("playground projects", e);
    }
    Json(json!({ "updated": true })).into_response()
}
pub async fn playground_delete_project(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = ensure_owned(&pool, &headers, "playground_projects", &id).await {
        return resp;
    }
    match sqlx::query("DELETE FROM playground_projects WHERE id = ?")
        .bind(id)
        .execute(&*pool)
        .await
    {
        Ok(r) => {
            if r.rows_affected() == 0 {
                not_found()
            } else {
                Json(json!({ "deleted": true })).into_response()
            }
        }
        Err(e) => internal_error("playground projects", e),
    }
}
pub async fn playground_list_folders(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let project_id = q.get("project_id").and_then(|v| v.parse::<i64>().ok());
    let key_id = match super::scope_key_for(&pool, &headers).await {
        Ok(key_id) => key_id,
        Err(resp) => return resp,
    };
    let sql = match (project_id, key_id.as_ref()) {
            (Some(_pid), Some(_k)) => "SELECT id, name, project_id, created_at, updated_at FROM playground_folders \
                 WHERE project_id = ? AND key_id = ? ORDER BY name".to_string(),
            (None, Some(_k)) => "SELECT id, name, project_id, created_at, updated_at FROM playground_folders \
                 WHERE key_id = ? ORDER BY name".to_string(),
            (Some(_pid), None) => "SELECT id, name, project_id, created_at, updated_at FROM playground_folders \
                 WHERE project_id = ? ORDER BY name".to_string(),
            (None, None) => "SELECT id, name, project_id, created_at, updated_at FROM playground_folders ORDER BY name".to_string(),
        };
    let mut query = sqlx::query_as::<_, FolderRow>(sqlx::AssertSqlSafe(sql));
    if let Some(pid) = project_id {
        query = query.bind(pid);
    }
    if let Some(k) = key_id.as_ref() {
        query = query.bind(k);
    }
    match query.fetch_all(&*pool).await {
        Ok(rows) => Json(json!({ "data": rows.iter().map(FolderRow::json).collect::<Vec<_>>() }))
            .into_response(),
        Err(e) => internal_error("playground folders", e),
    }
}
pub async fn playground_create_folder(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Json(input): Json<FolderInput>,
) -> Response {
    let key_id = match super::scope_key_for(&pool, &headers).await {
        Ok(key_id) => key_id,
        Err(resp) => return resp,
    };
    let now = now_wib();
    let name = input.name.trim();
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("playground_name_required", "name required"),
        )
            .into_response();
    }
    let id = engine::domain::ids::new_id();
    match sqlx::query(
            "INSERT INTO playground_folders (id, name, project_id, key_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(name)
        .bind(input.project_id)
        .bind(key_id)
        .bind(&now)
        .bind(&now)
        .execute(&*pool)
        .await
        {
            Ok(_) => {
                match sqlx::query_as::<_, FolderRow>(
                    "SELECT id, name, project_id, created_at, updated_at FROM playground_folders WHERE id = ?",
                )
                .bind(&id)
                .fetch_optional(&*pool)
                .await
                {
                    Ok(Some(row)) => (StatusCode::CREATED, Json(row.json())).into_response(),
                    Ok(None) => internal_error("playground folders", "vanished after insert"),
                    Err(e) => internal_error("playground folders", e),
                }
            }
            Err(e) => internal_error("playground folders", e),
        }
}
pub async fn playground_update_folder(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<FolderUpdate>,
) -> Response {
    if let Err(resp) = ensure_owned(&pool, &headers, "playground_folders", &id).await {
        return resp;
    }
    if body.name.is_none() && body.project_id.is_none() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("playground_nothing_to_update", "nothing to update"),
        )
            .into_response();
    }
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM playground_folders WHERE id = ?")
        .bind(&id)
        .fetch_optional(&*pool)
        .await
        .unwrap_or(None);
    if exists.is_none() {
        return not_found();
    }
    if let Some(name) = body.name
        && let Err(e) =
            sqlx::query("UPDATE playground_folders SET name = ?, updated_at = ? WHERE id = ?")
                .bind(name.trim())
                .bind(now_wib())
                .bind(&id)
                .execute(&*pool)
                .await
    {
        return internal_error("playground folders", e);
    }
    if let Some(pid) = body.project_id
        && let Err(e) =
            sqlx::query("UPDATE playground_folders SET project_id = ?, updated_at = ? WHERE id = ?")
                .bind(pid)
                .bind(now_wib())
                .bind(id)
                .execute(&*pool)
                .await
    {
        return internal_error("playground folders", e);
    }
    Json(json!({ "updated": true })).into_response()
}
pub async fn playground_delete_folder(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = ensure_owned(&pool, &headers, "playground_folders", &id).await {
        return resp;
    }
    match sqlx::query("DELETE FROM playground_folders WHERE id = ?")
        .bind(id)
        .execute(&*pool)
        .await
    {
        Ok(r) => {
            if r.rows_affected() == 0 {
                not_found()
            } else {
                Json(json!({ "deleted": true })).into_response()
            }
        }
        Err(e) => internal_error("playground folders", e),
    }
}
