static HTTP_CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
    reqwest::Client::builder()
        .dns_resolver(std::sync::Arc::new(crate::upstream::GuardedResolver))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if redirect_allowed(attempt.previous(), attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .unwrap_or_default()
});

/// A redirect may only be followed when the target keeps the same scheme, host,
/// and effective port. Comparing hosts alone lets an `https` hop downgrade to
/// `http` (or move to another port), which would leak the request's
/// `Authorization` header over a weaker or unexpected connection.
pub fn same_origin(a: &reqwest::Url, b: &reqwest::Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

fn redirect_allowed(previous: &[reqwest::Url], next: &reqwest::Url) -> bool {
    if previous.len() >= 5 {
        return false;
    }
    previous.last().is_none_or(|last| same_origin(last, next))
}

pub fn http_client() -> &'static reqwest::Client {
    &HTTP_CLIENT
}

#[cfg(test)]
mod tests {
    use super::redirect_allowed;
    use reqwest::Url;

    fn url(raw: &str) -> Url {
        Url::parse(raw).unwrap()
    }

    #[test]
    fn follows_same_scheme_host_and_port() {
        assert!(redirect_allowed(&[], &url("https://api.example.com/v2")));
        assert!(redirect_allowed(
            &[url("https://api.example.com/v1")],
            &url("https://api.example.com/v2")
        ));
        // Explicit default ports compare equal to the scheme default.
        assert!(redirect_allowed(
            &[url("https://api.example.com:443/v1")],
            &url("https://api.example.com/v2")
        ));
        assert!(redirect_allowed(
            &[url("http://api.example.com:80/v1")],
            &url("http://api.example.com/v2")
        ));
    }

    #[test]
    fn refuses_scheme_downgrade() {
        assert!(!redirect_allowed(
            &[url("https://api.example.com/v1")],
            &url("http://api.example.com/v2")
        ));
        assert!(!redirect_allowed(
            &[url("https://api.example.com:443/v1")],
            &url("http://api.example.com:443/v2")
        ));
    }

    #[test]
    fn refuses_port_or_host_change() {
        assert!(!redirect_allowed(
            &[url("https://api.example.com/v1")],
            &url("https://api.example.com:8443/v2")
        ));
        assert!(!redirect_allowed(
            &[url("https://api.example.com:8443/v1")],
            &url("https://api.example.com/v2")
        ));
        assert!(!redirect_allowed(
            &[url("https://api.example.com/v1")],
            &url("https://other.example.com/v2")
        ));
    }

    #[test]
    fn refuses_more_than_five_hops() {
        let four: Vec<Url> = (0..4)
            .map(|i| url(&format!("https://api.example.com/{i}")))
            .collect();
        assert!(redirect_allowed(
            &four,
            &url("https://api.example.com/next")
        ));
        let five: Vec<Url> = (0..5)
            .map(|i| url(&format!("https://api.example.com/{i}")))
            .collect();
        assert!(!redirect_allowed(
            &five,
            &url("https://api.example.com/next")
        ));
    }
}
