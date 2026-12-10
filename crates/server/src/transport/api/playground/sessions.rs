use super::attachments::{
    AttachmentLookupError, all_attachment_paths, claim_attachments, remove_attachment_files,
    resolve_attachments, session_attachment_paths,
};
use crate::transport::api::internal_error;
use axum::extract::{Json, Path, Query, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use engine::SharedState;
use engine::domain::time::now_wib;
use engine::domain::types::ChatCompletionRequest;
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::{Value, json};
fn key_scope_clause(key_id: Option<String>) -> (String, Option<String>) {
    match key_id {
        Some(k) => (" AND s.key_id = ?2".to_string(), Some(k)),
        None => (String::new(), None),
    }
}
#[allow(clippy::result_large_err)]
async fn ensure_session_owned(
    pool: &SharedState,
    headers: &HeaderMap,
    id: &str,
) -> Result<(), Response> {
    let Some(key_id) = super::scope_key_for(pool, headers).await? else {
        return Ok(());
    };
    let owned: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM playground_sessions WHERE id = ? AND key_id = ?")
            .bind(id)
            .bind(key_id)
            .fetch_one(pool.as_ref())
            .await
            .unwrap_or(0);
    if owned == 0 {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": { "code": engine::codes::USER_FORBIDDEN, "message": "Not your session" } })),
        )
            .into_response())
    } else {
        Ok(())
    }
}
const PLAYGROUND_CLIENT: &str = "rapsis";
pub async fn playground_chat(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<ChatCompletionRequest>,
) -> Response {
    if payload.model.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("playground_model_required", "model is required"),
        )
            .into_response();
    }
    if payload.messages.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("playground_messages_required", "messages must not be empty"),
        )
            .into_response();
    }
    let key_policy = match super::key_policy_for(&state.pool, &headers).await {
        Ok(policy) => policy,
        Err(resp) => return resp,
    };
    providers::proxy::handle_chat_as(
        state,
        key_policy,
        None,
        None,
        payload,
        true,
        PLAYGROUND_CLIENT.to_string(),
        None,
    )
    .await
}
#[derive(Debug, sqlx::FromRow)]
struct SessionRow {
    id: String,
    title: String,
    model: String,
    system_prompt: String,
    temperature: Option<f64>,
    top_p: Option<f64>,
    max_tokens: Option<i64>,
    project_id: Option<i64>,
    folder_id: Option<i64>,
    created_at: String,
    updated_at: String,
}
impl SessionRow {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "model": self.model,
            "system_prompt": self.system_prompt,
            "temperature": self.temperature,
            "top_p": self.top_p,
            "max_tokens": self.max_tokens,
            "project_id": self.project_id,
            "folder_id": self.folder_id,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }
}
#[derive(Debug, sqlx::FromRow)]
struct MessageRow {
    id: String,
    #[allow(dead_code)]
    session_id: String,
    role: String,
    content: String,
    reasoning: String,
    model: Option<String>,
    usage_json: Option<String>,
    latency_ms: Option<i64>,
    error: Option<String>,
    attachments: Option<String>,
    tool_calls: Option<String>,
    tool_call_id: Option<String>,
    finish_reason: Option<String>,
    created_at: String,
}
impl MessageRow {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "role": self.role,
            "content": self.content,
            "reasoning": self.reasoning,
            "model": self.model,
            "latency_ms": self.latency_ms,
            "error": self.error,
            "created_at": self.created_at,
            "usage": self.usage_json.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok()),
            "attachments": self
                .attachments
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .filter(Value::is_array)
                .unwrap_or_else(|| Value::Array(Vec::new())),
            "tool_calls": self
                .tool_calls
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .filter(Value::is_array),
            "tool_call_id": self.tool_call_id,
            "finish_reason": self.finish_reason,
        })
    }
}
const SESSION_COLUMNS: &str = "id, title, model, system_prompt, temperature, top_p, max_tokens, \
         project_id, folder_id, created_at, updated_at";
const MESSAGE_COLUMNS: &str = "id, session_id, role, content, reasoning, model, usage_json, \
         latency_ms, error, attachments, tool_calls, tool_call_id, finish_reason, created_at";
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SessionInput {
    pub title: String,
    pub model: String,
    pub system_prompt: String,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub max_tokens: Option<i64>,
    pub project_id: Option<i64>,
    pub folder_id: Option<i64>,
}
fn tri_state_f64<'de, D>(d: D) -> Result<Option<Option<f64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<f64>::deserialize(d)?))
}
fn tri_state_i64<'de, D>(d: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<i64>::deserialize(d)?))
}
#[derive(Debug, Default, Deserialize)]
pub struct SessionUpdate {
    pub title: Option<String>,
    pub model: Option<String>,
    pub system_prompt: Option<String>,
    #[serde(default, deserialize_with = "tri_state_f64")]
    pub temperature: Option<Option<f64>>,
    #[serde(default, deserialize_with = "tri_state_f64")]
    pub top_p: Option<Option<f64>>,
    #[serde(default, deserialize_with = "tri_state_i64")]
    pub max_tokens: Option<Option<i64>>,
    #[serde(default, deserialize_with = "tri_state_i64")]
    pub project_id: Option<Option<i64>>,
    #[serde(default, deserialize_with = "tri_state_i64")]
    pub folder_id: Option<Option<i64>>,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MessageInput {
    pub role: String,
    pub content: String,
    pub reasoning: String,
    pub model: Option<String>,
    pub usage: Option<Value>,
    pub latency_ms: Option<i64>,
    pub error: Option<String>,
    pub attachments: Vec<String>,
    pub tool_calls: Option<Value>,
    pub tool_call_id: Option<String>,
    pub finish_reason: Option<String>,
}
fn auto_title(content: &str) -> String {
    content
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .take(60)
        .collect()
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SessionListQuery {
    pub q: Option<String>,
    pub limit: Option<i64>,
}
const SESSION_LIST_DEFAULT: i64 = 200;
const SESSION_LIST_MAX: i64 = 500;
fn like_escape(q: &str) -> String {
    let mut out = String::with_capacity(q.len());
    for ch in q.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
pub async fn playground_list_sessions(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Query(query): Query<SessionListQuery>,
) -> Response {
    let needle = query.q.as_deref().map(str::trim).unwrap_or("");
    let limit = query
        .limit
        .filter(|n| *n > 0)
        .unwrap_or(SESSION_LIST_DEFAULT)
        .min(SESSION_LIST_MAX);
    let pattern = format!("%{}%", like_escape(needle));
    let key_id = match super::scope_key_for(&pool, &headers).await {
        Ok(key_id) => key_id,
        Err(resp) => return resp,
    };
    let (scope_clause, scope_key) = key_scope_clause(key_id);
    let limit_param = if scope_key.is_some() { "?3" } else { "?2" };
    let sql = format!(
        "SELECT s.id, s.title, s.model, s.created_at, s.updated_at, \
                    (SELECT COUNT(*) FROM playground_messages m WHERE m.session_id = s.id), \
                    COALESCE((SELECT substr(replace(m.content, char(10), ' '), 1, 80) \
                              FROM playground_messages m WHERE m.session_id = s.id \
                              ORDER BY m.created_at DESC, m.rowid DESC LIMIT 1), '') \
             FROM playground_sessions s \
             WHERE ( s.title LIKE ?1 ESCAPE '\\' \
                OR EXISTS (SELECT 1 FROM playground_messages m \
                           WHERE m.session_id = s.id AND m.content LIKE ?1 ESCAPE '\\') ) \
             {scope_clause} \
             ORDER BY s.updated_at DESC, s.id DESC \
             LIMIT {limit_param}"
    );
    let mut q = sqlx::query_as::<_, (String, String, String, String, String, i64, String)>(
        sqlx::AssertSqlSafe(sql),
    )
    .bind(&pattern);
    if let Some(k) = scope_key {
        q = q.bind(k);
    }
    let rows = q.bind(limit).fetch_all(&*pool).await;
    match rows {
            Ok(rows) => Json(json!({
                "data": rows
                    .into_iter()
                    .map(|(id, title, model, created_at, updated_at, message_count, last_message)| json!({
                        "id": id,
                        "title": title,
                        "model": model,
                        "created_at": created_at,
                        "updated_at": updated_at,
                        "message_count": message_count,
                        "last_message": last_message,
                    }))
                    .collect::<Vec<_>>()
            }))
            .into_response(),
            Err(e) => internal_error("playground sessions", e),
        }
}
pub async fn playground_create_session(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Json(input): Json<SessionInput>,
) -> Response {
    let now = now_wib();
    let key_id = match super::scope_key_for(&pool, &headers).await {
        Ok(key_id) => key_id,
        Err(resp) => return resp,
    };
    let new_session_id = engine::domain::ids::new_id();
    let result = sqlx::query(
            "INSERT INTO playground_sessions \
                 (id, title, model, system_prompt, temperature, top_p, max_tokens, project_id, folder_id, key_id, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&new_session_id)
        .bind(input.title.trim())
        .bind(input.model.trim())
        .bind(&input.system_prompt)
        .bind(input.temperature)
        .bind(input.top_p)
        .bind(input.max_tokens)
        .bind(input.project_id)
        .bind(input.folder_id)
        .bind(key_id)
        .bind(&now)
        .bind(&now)
        .execute(&*pool)
        .await;
    match result {
        Ok(_) => {
            let row = fetch_session(&pool, &new_session_id).await;
            match row {
                Ok(Some(session)) => (StatusCode::CREATED, Json(session.json())).into_response(),
                Ok(None) => internal_error("playground sessions", "session vanished after insert"),
                Err(e) => internal_error("playground sessions", e),
            }
        }
        Err(e) => internal_error("playground sessions", e),
    }
}
pub async fn playground_get_session(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = ensure_session_owned(&pool, &headers, &id).await {
        return resp;
    }
    let session = match fetch_session(&pool, &id).await {
        Ok(Some(s)) => s,
        Ok(None) => return not_found(),
        Err(e) => return internal_error("playground sessions", e),
    };
    let messages = match sqlx::query_as::<_, MessageRow>(sqlx::AssertSqlSafe(format!(
            "SELECT {MESSAGE_COLUMNS} FROM playground_messages WHERE session_id = ? ORDER BY created_at, rowid"
        )))
        .bind(id)
        .fetch_all(&*pool)
        .await
        {
            Ok(rows) => rows,
            Err(e) => return internal_error("playground sessions", e),
        };
    let mut body = session.json();
    body["messages"] = Value::Array(messages.iter().map(MessageRow::json).collect());
    Json(body).into_response()
}
pub async fn playground_update_session(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<SessionUpdate>,
) -> Response {
    if let Err(resp) = ensure_session_owned(&pool, &headers, &id).await {
        return resp;
    }
    if body.title.is_none()
        && body.model.is_none()
        && body.system_prompt.is_none()
        && body.temperature.is_none()
        && body.top_p.is_none()
        && body.max_tokens.is_none()
        && body.project_id.is_none()
        && body.folder_id.is_none()
    {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("playground_nothing_to_update", "nothing to update"),
        )
            .into_response();
    }
    match session_exists(&pool, &id).await {
        Ok(true) => {}
        Ok(false) => return not_found(),
        Err(e) => return internal_error("playground sessions", e),
    }
    let mut writes: Vec<(&'static str, String)> = Vec::new();
    if let Some(title) = body.title {
        writes.push(("title", title.trim().to_string()));
    }
    if let Some(model) = body.model {
        writes.push(("model", model.trim().to_string()));
    }
    if let Some(system_prompt) = body.system_prompt {
        writes.push(("system_prompt", system_prompt));
    }
    for (column, value) in writes {
        if let Err(e) = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE playground_sessions SET {column} = ? WHERE id = ?"
        )))
        .bind(value)
        .bind(&id)
        .execute(&*pool)
        .await
        {
            return internal_error("playground sessions", e);
        }
    }
    for (column, setting) in [
        ("temperature", body.temperature),
        ("top_p", body.top_p),
        ("max_tokens", body.max_tokens.map(|v| v.map(|n| n as f64))),
    ] {
        if let Some(value) = setting
            && let Err(e) = write_session_number(&pool, &id, column, value).await
        {
            return internal_error("playground sessions", e);
        }
    }
    for (column, setting) in [
        ("project_id", body.project_id),
        ("folder_id", body.folder_id),
    ] {
        if let Some(value) = setting
            && let Err(e) = write_session_i64(&pool, &id, column, value).await
        {
            return internal_error("playground sessions", e);
        }
    }
    Json(json!({ "updated": true })).into_response()
}
async fn write_session_number(
    pool: &sqlx::SqlitePool,
    id: &str,
    column: &'static str,
    value: Option<f64>,
) -> Result<(), sqlx::Error> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE playground_sessions SET {column} = ? WHERE id = ?"
    )))
    .bind(value)
    .bind(id)
    .execute(pool)
    .await
    .map(|_| ())
}
async fn write_session_i64(
    pool: &sqlx::SqlitePool,
    id: &str,
    column: &'static str,
    value: Option<i64>,
) -> Result<(), sqlx::Error> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE playground_sessions SET {column} = ? WHERE id = ?"
    )))
    .bind(value)
    .bind(id)
    .execute(pool)
    .await
    .map(|_| ())
}
pub async fn playground_delete_session(
    State(pool): State<SharedState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = ensure_session_owned(&pool, &headers, &id).await {
        return resp;
    }
    let paths = match session_attachment_paths(&pool, &id).await {
        Ok(paths) => paths,
        Err(e) => return internal_error("playground attachments", e),
    };
    match sqlx::query("DELETE FROM playground_sessions WHERE id = ?")
        .bind(id)
        .execute(&*pool)
        .await
    {
        Ok(r) if r.rows_affected() == 0 => not_found(),
        Ok(_) => {
            remove_attachment_files(&paths).await;
            Json(json!({ "deleted": true })).into_response()
        }
        Err(e) => internal_error("playground sessions", e),
    }
}
pub async fn playground_append_message(
    State(pool): State<SharedState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<MessageInput>,
) -> Response {
    if let Err(resp) = ensure_session_owned(&pool, &headers, &id).await {
        return resp;
    }
    if input.role != "user" && input.role != "assistant" && input.role != "tool" {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "playground_role_invalid",
                "role must be user, assistant or tool",
            ),
        )
            .into_response();
    }
    let title =
        match sqlx::query_scalar::<_, String>("SELECT title FROM playground_sessions WHERE id = ?")
            .bind(&id)
            .fetch_optional(&*pool)
            .await
        {
            Ok(Some(title)) => title,
            Ok(None) => return not_found(),
            Err(e) => return internal_error("playground sessions", e),
        };
    let usage_json = input
        .usage
        .as_ref()
        .and_then(|u| serde_json::to_string(u).ok());
    let attachments_json = match resolve_attachments(&pool, &input.attachments).await {
        Ok(json) => json,
        Err(AttachmentLookupError::Unknown(missing)) => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body(
                    "playground_attachment_unknown",
                    format!("unknown attachment {missing}"),
                ),
            )
                .into_response();
        }
        Err(AttachmentLookupError::Db(e)) => {
            return internal_error("playground attachments", e);
        }
    };
    if let Err(e) = claim_attachments(&pool, &id, &input.attachments).await {
        return internal_error("playground attachments", e);
    }
    let now = now_wib();
    let tool_calls_json = input
        .tool_calls
        .as_ref()
        .filter(|calls| calls.as_array().is_some_and(|list| !list.is_empty()))
        .and_then(|calls| serde_json::to_string(calls).ok());
    let row = sqlx::query_as::<_, MessageRow>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO playground_messages \
                 (id, session_id, role, content, reasoning, model, usage_json, latency_ms, error, \
                  attachments, tool_calls, tool_call_id, finish_reason, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING {MESSAGE_COLUMNS}"
    )))
    .bind(engine::domain::ids::new_id())
    .bind(&id)
    .bind(&input.role)
    .bind(&input.content)
    .bind(&input.reasoning)
    .bind(
        input
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty()),
    )
    .bind(usage_json)
    .bind(input.latency_ms)
    .bind(input.error)
    .bind(attachments_json)
    .bind(tool_calls_json)
    .bind(
        input
            .tool_call_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty()),
    )
    .bind(
        input
            .finish_reason
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty()),
    )
    .bind(&now)
    .fetch_one(&*pool)
    .await;
    let row = match row {
        Ok(row) => row,
        Err(e) => return internal_error("playground sessions", e),
    };
    let new_title = if input.role == "user" && title.trim().is_empty() {
        auto_title(&input.content)
    } else {
        String::new()
    };
    let touch = if new_title.is_empty() {
        sqlx::query("UPDATE playground_sessions SET updated_at = ? WHERE id = ?")
    } else {
        sqlx::query("UPDATE playground_sessions SET updated_at = ?, title = ? WHERE id = ?")
    };
    let touch = if new_title.is_empty() {
        touch.bind(&now).bind(id)
    } else {
        touch.bind(&now).bind(&new_title).bind(id)
    };
    if let Err(e) = touch.execute(&*pool).await {
        return internal_error("playground sessions", e);
    }
    (StatusCode::CREATED, Json(row.json())).into_response()
}
pub async fn playground_clear_messages(
    State(pool): State<SharedState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = ensure_session_owned(&pool, &headers, &id).await {
        return resp;
    }
    match session_exists(&pool, &id).await {
        Ok(true) => {}
        Ok(false) => return not_found(),
        Err(e) => return internal_error("playground sessions", e),
    }
    match sqlx::query("DELETE FROM playground_messages WHERE session_id = ?")
        .bind(id)
        .execute(&*pool)
        .await
    {
        Ok(r) => Json(json!({ "deleted": r.rows_affected() })).into_response(),
        Err(e) => internal_error("playground sessions", e),
    }
}
pub async fn playground_delete_message(
    State(pool): State<SharedState>,
    Path((id, mid)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = ensure_session_owned(&pool, &headers, &id).await {
        return resp;
    }
    match sqlx::query("DELETE FROM playground_messages WHERE id = ? AND session_id = ?")
        .bind(mid)
        .bind(id)
        .execute(&*pool)
        .await
    {
        Ok(r) if r.rows_affected() == 0 => not_found(),
        Ok(_) => Json(json!({ "deleted": true })).into_response(),
        Err(e) => internal_error("playground sessions", e),
    }
}
pub async fn playground_clear_sessions(
    State(pool): State<SharedState>,
    headers: HeaderMap,
) -> Response {
    let key_id = match super::scope_key_for(&pool, &headers).await {
        Ok(key_id) => key_id,
        Err(resp) => return resp,
    };
    let paths: Vec<String> = if let Some(k) = key_id.as_ref() {
        let sess: Vec<String> =
            sqlx::query_scalar("SELECT id FROM playground_sessions WHERE key_id = ?")
                .bind(k)
                .fetch_all(&*pool)
                .await
                .unwrap_or_default();
        if sess.is_empty() {
            return Json(json!({ "deleted": 0 })).into_response();
        }
        let ph = vec!["?"; sess.len()].join(",");
        let q =
            format!("SELECT stored_path FROM playground_attachments WHERE session_id IN ({ph})");
        let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(q));
        for s in &sess {
            query = query.bind(s);
        }
        query.fetch_all(&*pool).await.unwrap_or_default()
    } else {
        match all_attachment_paths(&pool).await {
            Ok(p) => p,
            Err(e) => return internal_error("playground attachments", e),
        }
    };
    let deleted = if let Some(k) = key_id.as_ref() {
        sqlx::query("DELETE FROM playground_sessions WHERE key_id = ?")
            .bind(k)
            .execute(&*pool)
            .await
    } else {
        sqlx::query("DELETE FROM playground_sessions")
            .execute(&*pool)
            .await
    };
    let deleted = match deleted {
        Ok(r) => r.rows_affected(),
        Err(e) => return internal_error("playground sessions", e),
    };
    if key_id.is_none()
        && let Err(e) = sqlx::query("DELETE FROM playground_attachments")
            .execute(&*pool)
            .await
    {
        tracing::warn!("playground attachments: could not sweep session-less uploads: {e}");
    }
    remove_attachment_files(&paths).await;
    Json(json!({ "deleted": deleted })).into_response()
}
async fn fetch_session(pool: &SharedState, id: &str) -> Result<Option<SessionRow>, sqlx::Error> {
    sqlx::query_as::<_, SessionRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {SESSION_COLUMNS} FROM playground_sessions WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(&**pool)
    .await
}
pub(super) async fn session_exists(pool: &SharedState, id: &str) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query_scalar::<_, i64>("SELECT 1 FROM playground_sessions WHERE id = ?")
            .bind(id)
            .fetch_optional(&**pool)
            .await?
            .is_some(),
    )
}
pub(super) fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        engine::errors::body("playground_session_not_found", "session not found"),
    )
        .into_response()
}
