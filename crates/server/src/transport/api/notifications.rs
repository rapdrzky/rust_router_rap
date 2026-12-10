use axum::{
    Json,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use engine::SharedState;
use serde::Deserialize;
use serde_json::json;
use std::convert::Infallible;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

#[derive(Debug, Deserialize)]
pub struct NotificationParams {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub unread: Option<i64>,
    pub kind: Option<String>,
}

pub async fn list_notifications(
    State(pool): State<SharedState>,
    Query(params): Query<NotificationParams>,
) -> Response {
    let limit = params.limit.unwrap_or(50).clamp(1, 100);
    let offset = params.offset.unwrap_or(0).clamp(0, 1_000_000);
    let kind = params
        .kind
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let (rows, total) = store::notifications::list(
        pool.as_ref(),
        &store::notifications::ListQuery {
            limit,
            offset,
            unread_only: params.unread.unwrap_or(0) != 0,
            kind,
        },
    )
    .await;
    let unread = store::notifications::unread_count(pool.as_ref()).await;
    Json(json!({
        "data": rows,
        "total": total,
        "unread": unread,
        "limit": limit,
        "offset": offset,
        "has_more": offset + limit < total,
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
pub struct ReadInput {
    pub id: String,
}

pub async fn mark_notification_read(
    State(pool): State<SharedState>,
    Json(input): Json<ReadInput>,
) -> Response {
    match store::notifications::mark_read(pool.as_ref(), &input.id).await {
        Ok(updated) => Json(json!({
            "ok": true,
            "updated": updated,
            "unread": store::notifications::unread_count(pool.as_ref()).await,
        }))
        .into_response(),
        Err(e) => crate::transport::api::internal_error("notification read", e),
    }
}

pub async fn mark_all_notifications_read(State(pool): State<SharedState>) -> Response {
    match store::notifications::mark_all_read(pool.as_ref()).await {
        Ok(updated) => Json(json!({ "ok": true, "updated": updated, "unread": 0 })).into_response(),
        Err(e) => crate::transport::api::internal_error("notifications read all", e),
    }
}

pub async fn clear_read_notifications(State(pool): State<SharedState>) -> Response {
    match store::notifications::clear_read(pool.as_ref()).await {
        Ok(removed) => Json(json!({
            "ok": true,
            "removed": removed,
            "unread": store::notifications::unread_count(pool.as_ref()).await,
        }))
        .into_response(),
        Err(e) => crate::transport::api::internal_error("notifications clear read", e),
    }
}

pub async fn delete_notification(
    State(pool): State<SharedState>,
    Path(id): Path<String>,
) -> Response {
    match store::notifications::delete(pool.as_ref(), &id).await {
        Ok(removed) => Json(json!({
            "ok": true,
            "removed": removed,
            "unread": store::notifications::unread_count(pool.as_ref()).await,
        }))
        .into_response(),
        Err(e) => crate::transport::api::internal_error("notification delete", e),
    }
}

pub async fn stream_notifications(State(state): State<SharedState>) -> Response {
    let pool = state.clone();
    let mut rx = engine::domain::events::subscribe_notifications();
    let stream = async_stream::stream! {
        let initial = store::notifications::unread_count(pool.as_ref()).await;
        yield Ok::<_, Infallible>(format!(
            "event: unread\ndata: {}\n\n",
            json!({ "count": initial })
        ));
        let mut tick = tokio::time::interval(Duration::from_secs(15));
        loop {
            tokio::select! {
                event = rx.recv() => {
                    match event {
                        Ok(note) => {
                            if let Ok(data) = serde_json::to_string(&note) {
                                yield Ok(format!("event: notification\ndata: {data}\n\n"));
                            }
                            let count = store::notifications::unread_count(pool.as_ref()).await;
                            yield Ok(format!(
                                "event: unread\ndata: {}\n\n",
                                json!({ "count": count })
                            ));
                        }
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => break,
                    }
                }
                _ = tick.tick() => {
                    let count = store::notifications::unread_count(pool.as_ref()).await;
                    yield Ok(format!(
                        "event: unread\ndata: {}\n\n",
                        json!({ "count": count })
                    ));
                }
            }
        }
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONNECTION, "keep-alive")
        .header("X-Accel-Buffering", "no")
        .body(axum::body::Body::from_stream(stream))
        .unwrap()
}
