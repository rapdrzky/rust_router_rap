use serde::Serialize;
use std::sync::LazyLock;
use tokio::sync::broadcast;
#[derive(Debug, Clone, Serialize)]
pub struct UsageEvent {
    pub id: String,
    pub timestamp: String,
    pub model_requested: String,
    pub model_actual: String,
    pub provider_name: String,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_tokens: i64,
    pub usage_estimated: i64,
    pub latency_ms: i64,
    pub ttft_ms: Option<i64>,
    pub status_code: i64,
    pub error_message: Option<String>,
    pub client_name: Option<String>,
    pub client_ip: Option<String>,
    pub user_ip: Option<String>,
    pub client_region: Option<String>,
    pub connection: Option<String>,
    pub is_stream: i64,
    pub key_masked: Option<String>,
    pub key_id: Option<String>,
}
static EVENTS: LazyLock<broadcast::Sender<UsageEvent>> =
    LazyLock::new(|| broadcast::channel(256).0);
pub fn publish(event: UsageEvent) {
    let _ = EVENTS.send(event);
}
pub fn subscribe() -> broadcast::Receiver<UsageEvent> {
    EVENTS.subscribe()
}
static ACTIVE: LazyLock<broadcast::Sender<()>> = LazyLock::new(|| broadcast::channel(256).0);
pub fn publish_active() {
    let _ = ACTIVE.send(());
}
pub fn subscribe_active() -> broadcast::Receiver<()> {
    ACTIVE.subscribe()
}
#[derive(Debug, Clone, Serialize)]
pub struct BoardEvent {
    pub kind: String,
}
static BOARD: LazyLock<broadcast::Sender<BoardEvent>> = LazyLock::new(|| broadcast::channel(128).0);
pub fn publish_board(kind: &str) {
    let _ = BOARD.send(BoardEvent {
        kind: kind.to_string(),
    });
}
pub fn subscribe_board() -> broadcast::Receiver<BoardEvent> {
    BOARD.subscribe()
}
#[derive(Debug, Clone, Serialize)]
pub struct NotificationEvent {
    pub id: String,
    pub ts: String,
    pub kind: String,
    pub severity: String,
    pub title: String,
    pub body: String,
    pub link: Option<String>,
    pub meta_json: String,
    pub read_at: Option<String>,
}
static NOTIFICATIONS: LazyLock<broadcast::Sender<NotificationEvent>> =
    LazyLock::new(|| broadcast::channel(256).0);
pub fn publish_notification(event: NotificationEvent) {
    let _ = NOTIFICATIONS.send(event);
}
pub fn subscribe_notifications() -> broadcast::Receiver<NotificationEvent> {
    NOTIFICATIONS.subscribe()
}
