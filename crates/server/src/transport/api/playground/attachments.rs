use super::scope_key_for;
use super::sessions::{not_found, session_exists};
use crate::transport::api::internal_error;
use axum::body::Bytes;
use axum::extract::{Json, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use encoding_rs::{UTF_16BE, UTF_16LE, WINDOWS_1252};
use engine::SharedState;
use engine::domain::time::{WIB_NOW, now_wib};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::sync::Arc;
pub const MAX_ATTACHMENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_ATTACHMENT_NAME_BYTES: usize = 256;
pub const MAX_ATTACHMENT_BODY_BYTES: usize = 32 * 1024 * 1024;
const ATTACHMENT_TEXT_CAP: usize = 256 * 1024;
const ATTACHMENT_PREVIEW_CHARS: usize = 200;
const ATTACHMENT_DIR: &str = "raplay";
const TEXT_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "csv", "tsv", "json", "jsonl", "yaml", "yml", "toml", "ini", "cfg",
    "conf", "env", "log", "xml", "html", "htm", "css", "js", "mjs", "cjs", "ts", "tsx", "jsx",
    "py", "rs", "go", "java", "kt", "c", "cpp", "h", "hpp", "cs", "rb", "php", "sh", "ps1", "bat",
    "sql", "graphql", "proto", "swift", "dart", "lua", "r", "pl", "vue", "svelte", "svg",
];
const IMAGE_MIMES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "image/bmp",
];
fn serving_mime(row: &AttachmentRow) -> (&'static str, &'static str) {
    match row.kind.as_str() {
        "text" => ("text/plain; charset=utf-8", "inline"),
        "image" if IMAGE_MIMES.contains(&row.mime.as_str()) => (
            IMAGE_MIMES
                .iter()
                .find(|m| **m == row.mime)
                .copied()
                .unwrap_or("application/octet-stream"),
            "inline",
        ),
        _ => ("application/octet-stream", "attachment"),
    }
}
#[allow(clippy::result_large_err)]
async fn ensure_attachment_owned(
    pool: &SharedState,
    headers: &HeaderMap,
    row: &AttachmentRow,
) -> Result<(), Response> {
    let Some(key_id) = scope_key_for(pool, headers).await? else {
        return Ok(());
    };
    let Some(session_id) = row.session_id.as_ref() else {
        return Err(attachment_not_found());
    };
    let owned: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM playground_sessions WHERE id = ? AND key_id = ?")
            .bind(session_id)
            .bind(key_id)
            .fetch_one(pool.as_ref())
            .await
            .map_err(|e| internal_error("playground attachments", e))?;
    if owned == 0 {
        return Err(attachment_not_found());
    }
    Ok(())
}
#[derive(Debug, sqlx::FromRow)]
struct AttachmentRow {
    id: String,
    session_id: Option<String>,
    name: String,
    mime: String,
    bytes: i64,
    kind: String,
    text_content: String,
    stored_path: String,
    created_at: String,
}
impl AttachmentRow {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "session_id": self.session_id,
            "name": self.name,
            "mime": self.mime,
            "bytes": self.bytes,
            "kind": self.kind,
            "chars": self.text_content.chars().count(),
            "truncated": self.kind == "text" && self.text_content.len() >= ATTACHMENT_TEXT_CAP,
            "text": self.text_content,
            "preview": self
                .text_content
                .chars()
                .take(ATTACHMENT_PREVIEW_CHARS)
                .collect::<String>(),
            "created_at": self.created_at,
        })
    }
}
#[derive(Debug, Default, Deserialize)]
pub struct AttachmentUploadQuery {
    pub name: Option<String>,
    pub session_id: Option<String>,
}
pub(super) enum AttachmentLookupError {
    Unknown(String),
    Db(sqlx::Error),
}
pub async fn playground_upload_attachment(
    State(pool): State<SharedState>,
    Query(query): Query<AttachmentUploadQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let name = match query
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        Some(name) => name.to_string(),
        None => {
            return (
                StatusCode::BAD_REQUEST,
                engine::errors::body("playground_name_required", "name is required"),
            )
                .into_response();
        }
    };
    if name.len() > MAX_ATTACHMENT_NAME_BYTES {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "playground_name_too_long",
                "name is too long (max 256 bytes)",
            ),
        )
            .into_response();
    }
    if body.len() > MAX_ATTACHMENT_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            engine::errors::body("playground_file_too_large", "file too large (max 16 MB)"),
        )
            .into_response();
    }
    if let Some(session_id) = query.session_id.as_ref() {
        match session_exists(&pool, session_id).await {
            Ok(true) => {}
            Ok(false) => return not_found(),
            Err(e) => return internal_error("playground attachments", e),
        }
        let key_id = match scope_key_for(&pool, &headers).await {
            Ok(key_id) => key_id,
            Err(resp) => return resp,
        };
        if let Some(key_id) = key_id {
            let owned: i64 = match sqlx::query_scalar(
                "SELECT COUNT(*) FROM playground_sessions WHERE id = ? AND key_id = ?",
            )
            .bind(session_id)
            .bind(key_id)
            .fetch_one(&*pool)
            .await
            {
                Ok(v) => v,
                Err(e) => return internal_error("playground attachments", e),
            };
            if owned == 0 {
                return not_found();
            }
        }
    }
    let mime = resolve_mime(&name, &headers);
    let kind = classify_attachment(&name, &mime, &body);
    let (text_content, _) = if kind == "text" {
        decode_text(&body)
    } else {
        (String::new(), false)
    };
    let now = now_wib();
    let attachment_id = engine::domain::ids::new_id();
    let stored_path = format!(
        "{ATTACHMENT_DIR}/{attachment_id}_{}",
        sanitize_file_name(&name)
    );
    let inserted = sqlx::query(
        "INSERT INTO playground_attachments \
                 (id, session_id, name, mime, bytes, kind, text_content, stored_path, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&attachment_id)
    .bind(query.session_id)
    .bind(&name)
    .bind(&mime)
    .bind(body.len() as i64)
    .bind(kind)
    .bind(&text_content)
    .bind(&stored_path)
    .bind(&now)
    .execute(&*pool)
    .await;
    let id = match inserted {
        Ok(_) => attachment_id,
        Err(e) => return internal_error("playground attachments", e),
    };
    if let Err(e) = store_bytes(&stored_path, &body).await {
        let _ = sqlx::query("DELETE FROM playground_attachments WHERE id = ?")
            .bind(id)
            .execute(&*pool)
            .await;
        return internal_error("playground attachments", e);
    }
    match fetch_attachment(&pool, &id).await {
        Ok(Some(row)) => (StatusCode::CREATED, Json(row.json())).into_response(),
        Ok(None) => internal_error("playground attachments", "attachment vanished after insert"),
        Err(e) => internal_error("playground attachments", e),
    }
}
pub async fn playground_get_attachment(
    State(pool): State<SharedState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match fetch_attachment(&pool, &id).await {
        Ok(Some(row)) => {
            if let Err(resp) = ensure_attachment_owned(&pool, &headers, &row).await {
                return resp;
            }
            Json(row.json()).into_response()
        }
        Ok(None) => attachment_not_found(),
        Err(e) => internal_error("playground attachments", e),
    }
}
pub async fn playground_attachment_raw(
    State(pool): State<SharedState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let row = match fetch_attachment(&pool, &id).await {
        Ok(Some(row)) => row,
        Ok(None) => return attachment_not_found(),
        Err(e) => return internal_error("playground attachments", e),
    };
    if let Err(resp) = ensure_attachment_owned(&pool, &headers, &row).await {
        return resp;
    }
    let data = match tokio::fs::read(&row.stored_path).await {
        Ok(data) => data,
        Err(e) => return internal_error("playground attachments", e),
    };
    let (mime, inline) = serving_mime(&row);
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("{inline}; filename=\"{}\"", header_safe_name(&row.name)),
            ),
        ],
        data,
    )
        .into_response()
}
pub async fn playground_delete_attachment(
    State(pool): State<SharedState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let row = match fetch_attachment(&pool, &id).await {
        Ok(Some(row)) => row,
        Ok(None) => return attachment_not_found(),
        Err(e) => return internal_error("playground attachments", e),
    };
    if let Err(resp) = ensure_attachment_owned(&pool, &headers, &row).await {
        return resp;
    }
    match sqlx::query("DELETE FROM playground_attachments WHERE id = ?")
        .bind(id)
        .execute(&*pool)
        .await
    {
        Ok(_) => {
            remove_attachment_files(&[row.stored_path]).await;
            Json(json!({ "deleted": true })).into_response()
        }
        Err(e) => internal_error("playground attachments", e),
    }
}
async fn fetch_attachment(
    pool: &SharedState,
    id: &str,
) -> Result<Option<AttachmentRow>, sqlx::Error> {
    sqlx::query_as::<_, AttachmentRow>(
        "SELECT id, session_id, name, mime, bytes, kind, text_content, stored_path, created_at \
             FROM playground_attachments WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&**pool)
    .await
}
pub(super) async fn resolve_attachments(
    pool: &SharedState,
    ids: &[String],
) -> Result<Option<String>, AttachmentLookupError> {
    if ids.is_empty() {
        return Ok(None);
    }
    let mut metas = Vec::with_capacity(ids.len());
    for id in ids {
        let row: Option<(String, String, String, String, i64)> = sqlx::query_as(
            "SELECT id, name, mime, kind, bytes FROM playground_attachments WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&**pool)
        .await
        .map_err(AttachmentLookupError::Db)?;
        match row {
            Some((id, name, mime, kind, bytes)) => metas.push(json!({
                "id": id,
                "name": name,
                "mime": mime,
                "kind": kind,
                "bytes": bytes,
            })),
            None => return Err(AttachmentLookupError::Unknown(id.clone())),
        }
    }
    Ok(Some(Value::Array(metas).to_string()))
}
pub(super) async fn claim_attachments(
    pool: &SharedState,
    session_id: &str,
    ids: &[String],
) -> Result<(), sqlx::Error> {
    for id in ids {
        sqlx::query(
            "UPDATE playground_attachments SET session_id = ? WHERE id = ? AND session_id IS NULL",
        )
        .bind(session_id)
        .bind(id)
        .execute(&**pool)
        .await?;
    }
    Ok(())
}
pub(super) async fn session_attachment_paths(
    pool: &SharedState,
    session_id: &str,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT stored_path FROM playground_attachments WHERE session_id = ?")
        .bind(session_id)
        .fetch_all(&**pool)
        .await
}
pub(super) async fn all_attachment_paths(pool: &SharedState) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT stored_path FROM playground_attachments")
        .fetch_all(&**pool)
        .await
}
pub(super) async fn remove_attachment_files(paths: &[String]) {
    for path in paths {
        if let Err(e) = tokio::fs::remove_file(path).await {
            tracing::warn!("playground attachments: could not remove {path}: {e}");
        }
    }
}
const ORPHAN_ATTACHMENT_TTL_HOURS: i64 = 24;
pub async fn sweep_orphan_attachments(pool: &SharedState) {
    let bound = format!("datetime({WIB_NOW}, '-{ORPHAN_ATTACHMENT_TTL_HOURS} hours')");
    let paths = match sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(format!(
        "SELECT stored_path FROM playground_attachments \
             WHERE session_id IS NULL AND created_at < {bound}"
    )))
    .fetch_all(&**pool)
    .await
    {
        Ok(paths) => paths,
        Err(e) => {
            tracing::warn!("playground attachments: orphan scan failed: {e}");
            return;
        }
    };
    if paths.is_empty() {
        return;
    }
    let removed = sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM playground_attachments \
             WHERE session_id IS NULL AND created_at < {bound}"
    )))
    .execute(&**pool)
    .await
    .map(|r| r.rows_affected())
    .unwrap_or(0);
    if removed > 0 {
        remove_attachment_files(&paths).await;
        tracing::info!("playground attachments: reclaimed {removed} unclaimed upload(s)");
    }
}
pub fn spawn_attachment_sweep(pool: SqlitePool) {
    let shared: SharedState = Arc::new(pool);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
        loop {
            interval.tick().await;
            sweep_orphan_attachments(&shared).await;
        }
    });
}
fn resolve_mime(name: &str, headers: &HeaderMap) -> String {
    let declared = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| v.parse::<mime::Mime>().ok())
        .map(|m| m.essence_str().to_string())
        .filter(|m| m != "application/octet-stream");
    declared
        .or_else(|| {
            mime_guess::from_path(name)
                .first()
                .map(|m| m.essence_str().to_string())
        })
        .unwrap_or_else(|| "application/octet-stream".to_string())
}
fn classify_attachment(name: &str, mime: &str, bytes: &[u8]) -> &'static str {
    let guess = mime_guess::from_path(name)
        .first()
        .map(|m| m.essence_str().to_string());
    if IMAGE_MIMES.contains(&mime) || guess.as_deref().is_some_and(|g| IMAGE_MIMES.contains(&g)) {
        return "image";
    }
    if TEXT_EXTENSIONS.contains(&file_extension(name).as_str())
        || mime.starts_with("text/")
        || (std::str::from_utf8(bytes).is_ok() && !bytes.contains(&0))
    {
        return "text";
    }
    "binary"
}
fn file_extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        _ => name.to_ascii_lowercase(),
    }
}
fn decode_text(bytes: &[u8]) -> (String, bool) {
    let decoded = if bytes.starts_with(&[0xFF, 0xFE]) {
        UTF_16LE.decode(bytes).0.into_owned()
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        UTF_16BE.decode(bytes).0.into_owned()
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        text.trim_start_matches('\u{feff}').to_string()
    } else {
        WINDOWS_1252.decode(bytes).0.into_owned()
    };
    truncate_text(decoded)
}
fn truncate_text(text: String) -> (String, bool) {
    if text.len() <= ATTACHMENT_TEXT_CAP {
        return (text, false);
    }
    let mut end = ATTACHMENT_TEXT_CAP;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}
fn sanitize_file_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len().min(80));
    let mut previous_dot = false;
    for ch in name.chars() {
        if !(ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-') {
            continue;
        }
        if ch == '.' && previous_dot {
            continue;
        }
        if out.len() >= 80 {
            break;
        }
        previous_dot = ch == '.';
        out.push(ch);
    }
    let trimmed = out.trim_end_matches('.');
    if trimmed.is_empty() {
        "file".to_string()
    } else {
        trimmed.to_string()
    }
}
fn header_safe_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii() && !c.is_ascii_control() && *c != '"' && *c != '\\')
        .take(120)
        .collect()
}
async fn store_bytes(path: &str, body: &[u8]) -> std::io::Result<()> {
    tokio::fs::create_dir_all(ATTACHMENT_DIR).await?;
    tokio::fs::write(path, body).await
}
fn attachment_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        engine::errors::body("playground_attachment_not_found", "attachment not found"),
    )
        .into_response()
}
