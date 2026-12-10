use axum::extract::{Query, State};
use axum::response::{IntoResponse, Json, Response};
use engine::SharedState;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
pub struct AuditParams {
    pub limit: Option<u64>,
    pub offset: Option<u64>,
    pub severity: Option<String>,
    pub category: Option<String>,
    pub outcome: Option<String>,
    pub q: Option<String>,
}

pub async fn list_audit(
    State(pool): State<SharedState>,
    Query(params): Query<AuditParams>,
) -> Response {
    let limit = params.limit.unwrap_or(50).clamp(1, 200);
    let offset = params.offset.unwrap_or(0).min(1_000_000);
    let (rows, total) = store::logs::list_audit_logs(
        &pool,
        store::logs::AuditQuery {
            limit,
            offset,
            severity: params.severity,
            category: params.category,
            outcome: params.outcome,
            q: params.q,
        },
    )
    .await;
    Json(json!({
        "data": rows,
        "total": total,
        "limit": limit,
        "offset": offset,
        "has_more": offset + limit < total as u64,
    }))
    .into_response()
}
