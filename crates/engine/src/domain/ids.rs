pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
pub fn oauth_provider_id(connection_id: &str) -> String {
    format!("oauth:{connection_id}")
}
pub fn oauth_connection_id(provider_id: &str) -> Option<&str> {
    provider_id.strip_prefix("oauth:")
}
