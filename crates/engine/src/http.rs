static HTTP_CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
    reqwest::Client::builder()
        .dns_resolver(std::sync::Arc::new(crate::upstream::GuardedResolver))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let same_host = attempt
                .previous()
                .last()
                .map(|u| u.host_str() == attempt.url().host_str())
                .unwrap_or(true);
            if attempt.previous().len() >= 5 || !same_host {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .unwrap_or_default()
});
pub fn http_client() -> &'static reqwest::Client {
    &HTTP_CLIENT
}
