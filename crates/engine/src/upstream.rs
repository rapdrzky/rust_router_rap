use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeaderPair {
    pub name: String,
    pub value: String,
}
const RESERVED_HEADERS: &[&str] = &[
    "authorization",
    "x-api-key",
    "content-length",
    "transfer-encoding",
    "connection",
    "host",
    "content-type",
];
pub fn parse_custom_headers(raw: Option<&str>) -> Vec<(String, String)> {
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<HeaderPair>>(raw)
        .map(|v| v.into_iter().map(|h| (h.name, h.value)).collect())
        .unwrap_or_default()
}
pub fn validate_custom_headers(pairs: &[HeaderPair]) -> Result<Vec<HeaderPair>, String> {
    let mut out = Vec::with_capacity(pairs.len());
    for p in pairs {
        let name = p.name.trim();
        if name.is_empty() {
            return Err("custom header name cannot be empty".to_string());
        }
        let lower = name.to_lowercase();
        if RESERVED_HEADERS.contains(&lower.as_str()) {
            return Err(format!(
                "custom header '{name}' is managed by the gateway and cannot be overridden"
            ));
        }
        if name.contains(['\r', '\n', ':']) || p.value.contains(['\r', '\n']) {
            return Err(format!(
                "custom header '{name}' contains an invalid character"
            ));
        }
        out.push(HeaderPair {
            name: name.to_string(),
            value: p.value.clone(),
        });
    }
    Ok(out)
}
pub fn serialize_custom_headers(pairs: &[HeaderPair]) -> Option<String> {
    if pairs.is_empty() {
        return None;
    }
    serde_json::to_string(pairs).ok()
}
pub fn trim_base(base_url: Option<&str>, default: &str) -> String {
    let raw = base_url.unwrap_or(default).trim();
    let mut trimmed = raw;
    while trimmed.len() > 1 && trimmed.ends_with('/') {
        trimmed = &trimmed[..trimmed.len() - 1];
    }
    trimmed.to_string()
}
pub fn canonical_base_url(raw: &str) -> String {
    let mut s = trim_base(Some(raw), "");
    while s.ends_with("/v1") && s[..s.len() - 3].ends_with("/v1") {
        s.truncate(s.len() - 3);
    }
    if s.ends_with("/v1") {
        s
    } else {
        format!("{}/v1", s)
    }
}
/// Test builds opt out of the private-address guard: integration tests serve
/// upstreams from loopback. The opt-out is process-wide and cannot be an env var,
/// because parallel tests race on the environment.
pub fn private_upstream_allowed() -> bool {
    if cfg!(any(test, feature = "test-support")) {
        return true;
    }
    matches!(
        std::env::var("RAPROUTER_ALLOW_PRIVATE_UPSTREAM")
            .ok()
            .as_deref(),
        Some("1") | Some("true")
    )
}
/// The host a browser or HTTP client would actually connect to. Splitting the
/// authority by hand disagrees with WHATWG URL parsing: `\` terminates the
/// authority, userinfo hides the real host, and numeric forms such as
/// `2130706433` or `0x7f000001` are loopback. Always parse instead.
fn parse_http_url(raw: &str) -> Result<reqwest::Url, String> {
    let trimmed = raw.trim();
    if trimmed.contains('\\') {
        return Err("base_url must not contain a backslash".into());
    }
    let url = reqwest::Url::parse(trimmed).map_err(|e| {
        if trimmed.contains("://") {
            format!("base_url is not a valid URL: {e}")
        } else {
            "base_url must start with http:// or https://".to_string()
        }
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("base_url must start with http:// or https://".into());
    }
    if raw_authority(trimmed).is_some_and(|authority| authority.contains('@'))
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("base_url must not contain userinfo (user:password@host)".into());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("base_url must not contain a query or fragment".into());
    }
    Ok(url)
}
fn raw_authority(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("://")?;
    Some(rest.split(['/', '?', '#']).next().unwrap_or(""))
}
/// Canonical host in [`std::net::IpAddr`]-parsable form: IPv6 loses its brackets,
/// domains keep the parser's punycode/lowercase normalization.
fn parsed_host(url: &reqwest::Url) -> Result<String, String> {
    let host = url
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| "base_url has no host".to_string())?;
    Ok(host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host)
        .to_string())
}
fn canonical_from_parsed_url(url: &reqwest::Url) -> String {
    let mut base = format!("{}://{}", url.scheme(), url.host_str().unwrap_or(""));
    if let Some(port) = url.port() {
        base.push_str(&format!(":{port}"));
    }
    base.push_str(url.path().trim_end_matches('/'));
    canonical_base_url(&base)
}
fn numeric_label(label: &str) -> bool {
    if label.is_empty() {
        return false;
    }
    label.bytes().all(|b| b.is_ascii_digit())
        || (label.len() > 2
            && matches!(label.get(..2), Some("0x") | Some("0X"))
            && label[2..].bytes().all(|b| b.is_ascii_hexdigit()))
}
/// Hosts that spell an IP address in a non-canonical numeric form. The URL
/// parser leaves these as domains, but the resolver still connects to the
/// address, so they are refused. A trailing dot marks the fully-qualified form
/// of the same name: `127.0.0.1.` is still loopback after the dot is stripped.
fn is_ambiguous_numeric_host(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        return false;
    }
    if host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    host.split('.').all(numeric_label)
}
fn check_base_url_host(host: &str) -> Result<(), String> {
    if host.is_empty() {
        return Err("base_url has no host".into());
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        if is_blocked_ip(ip) {
            return Err(format!(
                "base_url host {host} is a private/loopback/link-local address"
            ));
        }
        return Ok(());
    }
    // A trailing dot only marks the name as fully qualified; a numeric name
    // still resolves to the address, so validate the stripped form too.
    let numeric = host.trim_end_matches('.');
    if numeric.len() != host.len()
        && let Ok(ip) = numeric.parse::<std::net::IpAddr>()
        && is_blocked_ip(ip)
    {
        return Err(format!(
            "base_url host {host} is a private/loopback/link-local address"
        ));
    }
    // Unparsable numeric forms that the URL parser left as a domain
    // (`1.2.3.4.5`, bare integers) must never reach the resolver.
    if is_ambiguous_numeric_host(host) {
        return Err(format!(
            "base_url host {host} is an ambiguous numeric IP form"
        ));
    }
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower == "metadata.google.internal"
    {
        return Err(format!("base_url host {host} is internal-only"));
    }
    Ok(())
}
pub fn validate_and_canonicalize_base_url(raw: &str) -> Result<String, String> {
    let url = parse_http_url(raw)?;
    check_base_url_host(&parsed_host(&url)?)?;
    Ok(canonical_from_parsed_url(&url))
}
pub fn validate_upstream_url(raw: &str) -> Result<String, String> {
    if private_upstream_allowed() {
        // Still parse so the canonical form matches what the HTTP client will
        // connect to; only the private-address guard is relaxed.
        let url = parse_http_url(raw)?;
        parsed_host(&url)?;
        return Ok(canonical_from_parsed_url(&url));
    }
    validate_and_canonicalize_base_url(raw)
}
pub fn is_blocked_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => is_blocked_v4(v4),
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_blocked_v4(v4);
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || (first & 0xfe00) == 0xfc00 // fc00::/7 unique local
                || (first & 0xffc0) == 0xfe80 // fe80::/10 link local
                || (first & 0xffc0) == 0xfec0 // fec0::/10 deprecated site-local
                || (first & 0xff00) == 0xff00 // ff00::/8 multicast
                || (first == 0x0064 && v6.segments()[1] == 0xff9b) // 64:ff9b::/96 NAT64
                || (first == 0x2001 && v6.segments()[1] == 0) // 2001::/32 Teredo
                || (first == 0x2001 && v6.segments()[1] == 0x0db8) // 2001:db8::/32
                || first == 0x2002 // 2002::/16 6to4
        }
    }
}

fn is_blocked_v4(v4: std::net::Ipv4Addr) -> bool {
    let [a, b, ..] = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || a == 0 // 0.0.0.0/8 "this network"
        || a >= 224 // multicast and reserved
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 CGNAT
        || (a == 192 && b == 0) // 192.0.0.0/24 IETF assignments
        || (a == 198 && (b == 18 || b == 19)) // 198.18.0.0/15 benchmarking
}
pub fn extract_host(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    parsed_host(&parsed).ok()
}
#[cfg(test)]
pub async fn assert_safe_upstream_host(host: &str) -> Result<(), String> {
    assert_safe_upstream_host_inner(host, private_upstream_allowed()).await
}
async fn assert_safe_upstream_host_inner(host: &str, allowed: bool) -> Result<(), String> {
    if allowed {
        return Ok(());
    }
    let host = host.trim();
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        if is_blocked_ip(ip) {
            return Err(format!(
                "upstream host {host} is a private/loopback/link-local address"
            ));
        }
        return Ok(());
    }
    match tokio::net::lookup_host((host, 0)).await {
        Err(e) => Err(format!("upstream host {host} failed DNS resolution: {e}")),
        Ok(addrs) => {
            for addr in addrs {
                if is_blocked_ip(addr.ip()) {
                    return Err(format!(
                        "upstream host {host} resolves to blocked address {}",
                        addr.ip()
                    ));
                }
            }
            Ok(())
        }
    }
}
pub async fn validate_upstream_url_for_fetch(raw: &str) -> Result<String, String> {
    validate_upstream_url_for_fetch_inner(raw, private_upstream_allowed()).await
}
async fn validate_upstream_url_for_fetch_inner(raw: &str, allowed: bool) -> Result<String, String> {
    let canonical = validate_upstream_url(raw)?;
    if let Some(host) = extract_host(&canonical) {
        assert_safe_upstream_host_inner(&host, allowed).await?;
    }
    Ok(canonical)
}
#[derive(Debug, Clone, Copy, Default)]
pub struct GuardedResolver;
impl reqwest::dns::Resolve for GuardedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let all = guarded_addrs(&host).await?;
            let allowed = private_upstream_allowed();
            if allowed {
                return Ok(Box::new(all.into_iter()) as reqwest::dns::Addrs);
            }
            let addrs: Vec<std::net::SocketAddr> = all
                .into_iter()
                .filter(|addr| !is_blocked_ip(addr.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(Box::new(std::io::Error::other(format!(
                    "upstream host {host} resolves only to blocked addresses"
                )))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}
async fn guarded_addrs(
    name: &str,
) -> Result<Vec<std::net::SocketAddr>, Box<dyn std::error::Error + Send + Sync>> {
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((name, 0))
        .await
        .map_err(Box::new)?
        .collect();
    Ok(addrs)
}
#[cfg(test)]
async fn guarded_addrs_inner(name: &str, allowed: bool) -> Result<Vec<String>, String> {
    let all = guarded_addrs(name)
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|a| a.to_string())
        .collect::<Vec<_>>();
    if allowed {
        return Ok(all);
    }
    let kept: Vec<String> = all
        .into_iter()
        .filter(|a| {
            a.parse::<std::net::SocketAddr>()
                .map(|s| !is_blocked_ip(s.ip()))
                .unwrap_or(true)
        })
        .collect();
    if kept.is_empty() {
        return Err(format!(
            "upstream host {name} resolves only to blocked addresses"
        ));
    }
    Ok(kept)
}
#[cfg(test)]
mod base_url_validation_tests {
    use super::{
        assert_safe_upstream_host, assert_safe_upstream_host_inner, extract_host,
        validate_and_canonicalize_base_url, validate_upstream_url_for_fetch_inner,
    };
    #[test]
    fn accepts_public_http_https_and_canonicalizes() {
        assert_eq!(
            validate_and_canonicalize_base_url("https://api.example.com").unwrap(),
            "https://api.example.com/v1"
        );
        assert_eq!(
            validate_and_canonicalize_base_url("https://api.example.com/v1/").unwrap(),
            "https://api.example.com/v1"
        );
        assert_eq!(
            validate_and_canonicalize_base_url("http://api.example.com").unwrap(),
            "http://api.example.com/v1"
        );
        assert_eq!(
            validate_and_canonicalize_base_url("http://api.example.com/v1/").unwrap(),
            "http://api.example.com/v1"
        );
    }
    #[test]
    fn rejects_missing_or_unknown_scheme() {
        let e = validate_and_canonicalize_base_url("api.example.com").unwrap_err();
        assert!(e.contains("http://") && e.contains("https://"), "got: {e}");
        assert!(validate_and_canonicalize_base_url("").is_err());
        assert!(validate_and_canonicalize_base_url("ftp://api.example.com").is_err());
    }
    #[test]
    fn rejects_loopback_private_and_metadata_ips() {
        for host in [
            "https://127.0.0.1",
            "http://127.0.0.1",
            "https://10.0.0.5",
            "http://10.0.0.5",
            "https://192.168.1.10",
            "http://192.168.1.10",
            "https://172.16.9.9",
            "http://172.16.9.9",
            "https://169.254.169.254",
            "http://169.254.169.254",
            "https://[::1]",
            "http://[::1]",
            "https://localhost",
            "http://localhost",
            "https://[::ffff:127.0.0.1]",
            "http://[::ffff:127.0.0.1]",
            "https://[::ffff:169.254.169.254]",
            "http://[::ffff:169.254.169.254]",
            "https://[::ffff:192.168.1.10]",
            "http://[::ffff:192.168.1.10]",
        ] {
            assert!(
                validate_and_canonicalize_base_url(host).is_err(),
                "{host} must be rejected as internal"
            );
        }
    }
    #[test]
    fn rejects_private_host_with_port() {
        assert!(validate_and_canonicalize_base_url("https://10.1.2.3:8443").is_err());
        assert!(validate_and_canonicalize_base_url("http://10.1.2.3:8443").is_err());
        assert!(
            validate_and_canonicalize_base_url("https://169.254.169.254/latest/meta-data").is_err()
        );
    }
    #[test]
    fn rejects_numeric_ip_integer_encodings() {
        assert!(validate_and_canonicalize_base_url("http://2130706433").is_err());
        assert!(validate_and_canonicalize_base_url("http://0x7f000001").is_err());
        assert!(validate_and_canonicalize_base_url("http://0x7f.0.0.1").is_err());
        assert!(validate_and_canonicalize_base_url("http://0177.0.0.1").is_err());
        assert!(validate_and_canonicalize_base_url("http://127.1").is_err());
        assert!(validate_and_canonicalize_base_url("http://1.2.3.4.5").is_err());
        assert!(validate_and_canonicalize_base_url("http://8.8.8.8").is_ok());
        assert!(validate_and_canonicalize_base_url("http://1.1.1.1:8080").is_ok());
    }
    #[test]
    fn rejects_ipv6_special_use_ranges() {
        for ip in [
            "fec0::1", // deprecated site-local fec0::/10
            "feff:ffff::1",
            "ff00::1", // multicast ff00::/8
            "ff02::1",
            "2001::1", // Teredo 2001::/32
            "2001:0000:4136:e378:8000:63bf:3fff:fdd2",
            "fe80::1", // link local must stay blocked
        ] {
            let ip: std::net::IpAddr = ip.parse().unwrap();
            assert!(super::is_blocked_ip(ip), "{ip} must be blocked");
        }
        // Ordinary global unicast addresses in the same /12 and /32 stay allowed.
        for ip in ["2001:4860:4860::8888", "2606:4700:4700::1111"] {
            let ip: std::net::IpAddr = ip.parse().unwrap();
            assert!(!super::is_blocked_ip(ip), "{ip} must stay allowed");
        }
    }
    #[test]
    fn rejects_special_use_ipv6_urls() {
        for url in [
            "https://[fec0::1]",
            "http://[fec0::1]:8443/v1",
            "https://[ff02::1]",
            "http://[ff00::1]",
            "https://[2001::1]",
            "http://[2001:0000:4136:e378:8000:63bf:3fff:fdd2]",
        ] {
            assert!(
                validate_and_canonicalize_base_url(url).is_err(),
                "{url} must be rejected"
            );
        }
    }
    #[test]
    fn rejects_numeric_host_with_trailing_dot() {
        for url in [
            "http://127.0.0.1./",
            "https://127.0.0.1.",
            "http://0x7f.0.0.1./",
            "http://2130706433./",
            "http://0177.0.0.1./",
        ] {
            assert!(
                validate_and_canonicalize_base_url(url).is_err(),
                "{url} must be rejected"
            );
        }
        // A trailing dot on a real name is still a valid canonical domain.
        assert!(validate_and_canonicalize_base_url("https://api.example.com./v1").is_ok());
    }
    #[test]
    fn rejects_userinfo_outright() {
        for url in [
            "http://user@127.0.0.1/",
            "https://user:pass@10.0.0.5/",
            "http://a@169.254.169.254/latest/meta-data/",
            "http://foo@localhost/",
            "https://user@api.example.com",
            "http://@api.example.com",
            "http://%40host@api.example.com",
        ] {
            let e = validate_and_canonicalize_base_url(url).unwrap_err();
            assert!(e.contains("userinfo"), "got: {e}");
        }
    }
    #[test]
    fn rejects_backslash_authority_confusion() {
        for url in [
            "http://127.0.0.1:8080\\@attacker.example/v1",
            "https://127.0.0.1:8080\\@attacker.example",
            "http://attacker.example\\@127.0.0.1/v1",
            "https://169.254.169.254\\@attacker.example/latest",
            "http://api.example.com\\v1",
        ] {
            let e = validate_and_canonicalize_base_url(url).unwrap_err();
            assert!(e.contains("backslash"), "{url} got: {e}");
        }
    }
    #[test]
    fn rejects_metadata_and_internal_names() {
        for url in [
            "http://metadata.google.internal",
            "https://metadata.google.internal/computeMetadata/v1",
            "http://metadata.google.internal./",
            "http://localhost./",
            "http://api.localhost/",
        ] {
            let e = validate_and_canonicalize_base_url(url).unwrap_err();
            assert!(e.contains("internal"), "{url} got: {e}");
        }
    }
    #[test]
    fn canonicalizes_from_the_parsed_url() {
        assert_eq!(
            validate_and_canonicalize_base_url("https://API.Example.COM:443/openai/").unwrap(),
            "https://api.example.com/openai/v1"
        );
        assert_eq!(
            validate_and_canonicalize_base_url("http://api.example.com:8080/v1").unwrap(),
            "http://api.example.com:8080/v1"
        );
        assert_eq!(
            validate_and_canonicalize_base_url("HTTP://api.example.com/").unwrap(),
            "http://api.example.com/v1"
        );
        assert_eq!(
            validate_and_canonicalize_base_url("https://api.example.com/v1/v1/").unwrap(),
            "https://api.example.com/v1"
        );
        assert!(validate_and_canonicalize_base_url("http://api.example.com?x=1").is_err());
        assert!(validate_and_canonicalize_base_url("http://api.example.com#frag").is_err());
    }
    #[test]
    fn extract_host_strips_scheme_port_and_brackets() {
        assert_eq!(
            extract_host("https://api.example.com/v1").as_deref(),
            Some("api.example.com")
        );
        assert_eq!(
            extract_host("http://api.example.com:8080/v1").as_deref(),
            Some("api.example.com")
        );
        assert_eq!(
            extract_host("http://user:pass@10.0.0.5/").as_deref(),
            Some("10.0.0.5")
        );
        assert_eq!(
            extract_host("http://[2001:db8::1]/v1").as_deref(),
            Some("2001:db8::1")
        );
        assert_eq!(extract_host("not-a-url"), None);
        assert_eq!(extract_host("http://"), None);
    }
    #[tokio::test]
    async fn assert_safe_upstream_host_accepts_public_targets() {
        assert!(assert_safe_upstream_host("1.1.1.1").await.is_ok());
        assert!(assert_safe_upstream_host("example.com").await.is_ok());
    }
    #[tokio::test]
    async fn assert_safe_upstream_host_rejects_loopback_resolution() {
        // The opt-out is process-wide, so exercise the guard through a private
        // helper with the flag forced off instead of mutating the environment.
        let e = assert_safe_upstream_host_inner("localhost", false)
            .await
            .unwrap_err();
        assert!(e.contains("local") || e.contains("private"), "got: {e}");
        assert!(
            assert_safe_upstream_host_inner("127.0.0.1", false)
                .await
                .is_err()
        );
        assert!(
            assert_safe_upstream_host_inner("fe80::1", false)
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn allow_private_upstream_opt_out_skips_the_dns_guard() {
        assert!(
            assert_safe_upstream_host_inner("localhost", true)
                .await
                .is_ok(),
            "opt-out must allow loopback hosts"
        );
    }
    #[tokio::test]
    async fn validate_upstream_url_for_fetch_rejects_dns_resolution_to_loopback() {
        let e = validate_upstream_url_for_fetch_inner("http://localhost/v1", false)
            .await
            .unwrap_err();
        assert!(e.contains("local") || e.contains("private"), "got: {e}");
        assert!(
            validate_upstream_url_for_fetch_inner("https://example.com", false)
                .await
                .is_ok()
        );
    }
    async fn resolve_via(
        resolver: super::GuardedResolver,
        name: &str,
    ) -> Result<Vec<String>, String> {
        use reqwest::dns::{Name, Resolve};
        let parsed: Name = name.parse().map_err(|_| format!("bad name {name}"))?;
        let addrs = resolver.resolve(parsed).await.map_err(|e| e.to_string())?;
        Ok(addrs.map(|a| a.to_string()).collect())
    }
    #[tokio::test]
    async fn guarded_resolver_passes_public_hosts() {
        let addrs = resolve_via(super::GuardedResolver, "example.com")
            .await
            .expect("a public host must resolve");
        assert!(
            !addrs.is_empty(),
            "resolver must yield at least one address"
        );
    }
    #[tokio::test]
    async fn guarded_resolver_rejects_loopback_names() {
        let err = super::guarded_addrs_inner("localhost", false)
            .await
            .unwrap_err();
        assert!(
            err.contains("blocked") || err.contains("local"),
            "loopback must be refused, got: {err}"
        );
    }
    #[tokio::test]
    async fn guarded_resolver_opt_out_allows_loopback() {
        let result = super::guarded_addrs_inner("localhost", true).await;
        assert!(
            result.is_ok(),
            "opt-out must let loopback through: {:?}",
            result.err()
        );
    }
}
