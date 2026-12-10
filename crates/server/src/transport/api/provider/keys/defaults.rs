use axum::extract::{Json, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use engine::SharedState;
use engine::errors::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::json;
pub const KEY_DEFAULTS_KEY: &str = "key_defaults";
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeyDefaults {
    #[serde(default)]
    pub daily_quota: Option<i64>,
    #[serde(default)]
    pub token_limit: Option<i64>,
    #[serde(default)]
    pub rpm: Option<i64>,
    #[serde(default)]
    pub concurrency: Option<i64>,
}

pub async fn read_key_defaults(pool: &SharedState) -> KeyDefaults {
    let stored: Option<String> =
        sqlx::query_scalar("SELECT value FROM gateway_settings WHERE key = ?")
            .bind(KEY_DEFAULTS_KEY)
            .fetch_optional(&**pool)
            .await
            .ok()
            .flatten();
    stored
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub async fn get_key_defaults(State(pool): State<SharedState>) -> impl IntoResponse {
    engine::errors::data(
        StatusCode::OK,
        json!({ "defaults": read_key_defaults(&pool).await }),
    )
}

pub async fn put_key_defaults(
    State(pool): State<SharedState>,
    Json(input): Json<KeyDefaults>,
) -> Response {
    for (name, value) in [
        ("daily_quota", input.daily_quota),
        ("token_limit", input.token_limit),
        ("rpm", input.rpm),
        ("concurrency", input.concurrency),
    ] {
        if let Some(n) = value
            && n < 0
        {
            return ApiError::bad_request(
                "key_default_negative",
                format!("{name} cannot be negative"),
            )
            .into_response();
        }
    }
    let text = match serde_json::to_string(&input) {
        Ok(t) => t,
        Err(e) => return crate::transport::api::internal_error("serialize key defaults", e),
    };
    let result = sqlx::query(
        "INSERT INTO gateway_settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(KEY_DEFAULTS_KEY)
    .bind(text)
    .execute(&*pool)
    .await;
    if let Err(e) = result {
        return crate::transport::api::internal_error("write key defaults", e);
    }
    store::logs::audit(store::logs::SecurityEvent::new(
        store::logs::SEV_NOTICE,
        store::logs::CAT_KEY,
        "key_defaults_updated",
        store::logs::OUT_ALLOW,
        "Changed the policy new secret keys inherit",
    ));
    engine::errors::data(StatusCode::OK, json!({ "ok": true, "defaults": input }))
}
