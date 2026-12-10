pub const SENTINEL: &str = "<!-- RAP-ADS-SLOTS -->";
pub struct AdsConfig {
    pub gtag_id: Option<String>,
    pub meta_pixel_id: Option<String>,
    pub google_verification: Option<String>,
    pub facebook_domain_verification: Option<String>,
}
impl AdsConfig {
    pub fn google_enabled(&self) -> bool {
        self.gtag_id.is_some()
    }
    pub fn meta_enabled(&self) -> bool {
        self.meta_pixel_id.is_some()
    }
    pub fn any_enabled(&self) -> bool {
        self.google_enabled() || self.meta_enabled()
    }
}
fn valid_gtag_id(id: &str) -> bool {
    ["G-", "AW-", "GT-", "DC-"]
        .iter()
        .any(|prefix| id.starts_with(prefix))
}
fn valid_pixel_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}
fn env_trimmed(var: &str) -> Option<String> {
    std::env::var(var)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}
pub fn load_from_env() -> AdsConfig {
    AdsConfig {
        gtag_id: env_trimmed("RAPROUTER_GTAG_ID").filter(|v| valid_gtag_id(v)),
        meta_pixel_id: env_trimmed("RAPROUTER_META_PIXEL_ID").filter(|v| valid_pixel_id(v)),
        google_verification: env_trimmed("RAPROUTER_GOOGLE_SITE_VERIFICATION"),
        facebook_domain_verification: env_trimmed("RAPROUTER_FACEBOOK_DOMAIN_VERIFICATION"),
    }
}
fn html_attr_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
pub fn inject_into(html: &str, cfg: &AdsConfig) -> String {
    let mut block = String::new();
    if let Some(id) = &cfg.gtag_id {
        let id = html_attr_escape(id);
        block.push_str(&format!(
            "<script async src=\"https://www.googletagmanager.com/gtag/js?id={id}\"></script>\n"
        ));
        block.push_str(&format!(
            "<script>window.dataLayer=window.dataLayer||[];function gtag(){{dataLayer.push(arguments);}}gtag('js',new Date());gtag('config','{id}');</script>\n"
        ));
    }
    if let Some(id) = &cfg.meta_pixel_id {
        let id = html_attr_escape(id);
        block.push_str(&format!(
            "<script>!function(f,b,e,v,n,t,s){{if(f.fbq)return;n=f.fbq=function(){{n.callMethod?n.callMethod.apply(n,arguments):n.queue.push(arguments)}};if(!f._fbq)f._fbq=n;n.push=n;n.loaded=!0;n.version='2.0';n.queue=[];t=b.createElement(e);t.async=!0;t.src=v;s=b.getElementsByTagName(e)[0];s.parentNode.insertBefore(t,s)}}(window,document,'script','https://connect.facebook.net/en_US/fbevents.js');fbq('init','{id}');fbq('track','PageView');</script>\n"
        ));
        block.push_str(&format!(
            "<noscript><img height=\"1\" width=\"1\" style=\"display:none\" src=\"https://www.facebook.com/tr?id={id}&ev=PageView&noscript=1\"/></noscript>\n"
        ));
    }
    if let Some(v) = &cfg.google_verification {
        block.push_str(&format!(
            "<meta name=\"google-site-verification\" content=\"{}\">\n",
            html_attr_escape(v)
        ));
    }
    if let Some(v) = &cfg.facebook_domain_verification {
        block.push_str(&format!(
            "<meta name=\"facebook-domain-verification\" content=\"{}\">\n",
            html_attr_escape(v)
        ));
    }
    html.replace(SENTINEL, block.trim_end_matches('\n'))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn cfg(
        gtag_id: Option<&str>,
        meta_pixel_id: Option<&str>,
        google_verification: Option<&str>,
        facebook_domain_verification: Option<&str>,
    ) -> AdsConfig {
        AdsConfig {
            gtag_id: gtag_id.map(|s| s.to_string()),
            meta_pixel_id: meta_pixel_id.map(|s| s.to_string()),
            google_verification: google_verification.map(|s| s.to_string()),
            facebook_domain_verification: facebook_domain_verification.map(|s| s.to_string()),
        }
    }
    #[test]
    fn gtag_id_validation_accepts_known_prefixes() {
        assert!(valid_gtag_id("G-ABC1234"));
        assert!(valid_gtag_id("AW-123456789"));
        assert!(valid_gtag_id("GT-XYZ"));
        assert!(valid_gtag_id("DC-12345"));
    }
    #[test]
    fn gtag_id_validation_rejects_unknown_prefixes() {
        assert!(!valid_gtag_id("GA-123"));
        assert!(!valid_gtag_id("123456789"));
        assert!(!valid_gtag_id("AW"));
    }
    #[test]
    fn pixel_id_validation_is_numeric_only() {
        assert!(valid_pixel_id("123456789"));
        assert!(!valid_pixel_id("12abc"));
        assert!(!valid_pixel_id(""));
    }
    #[test]
    fn injection_replaces_sentinel_with_trackers() {
        let html = format!("<head>\n{SENTINEL}\n</head>");
        let out = inject_into(&html, &cfg(Some("G-ABC"), Some("123456789"), None, None));
        assert!(!out.contains(SENTINEL));
        assert!(out.contains("gtag/js?id=G-ABC"));
        assert!(out.contains("gtag('config','G-ABC')"));
        assert!(out.contains("gtag('js',new Date())"));
        assert!(out.contains("fbq('init','123456789')"));
        assert!(out.contains("fbq('track','PageView')"));
    }
    #[test]
    fn empty_config_replaces_sentinel_with_empty_string() {
        let html = format!("before\n{SENTINEL}\nafter");
        let out = inject_into(&html, &cfg(None, None, None, None));
        assert_eq!(out, "before\n\nafter");
    }
    #[test]
    fn verification_metas_are_injected() {
        let html = SENTINEL.to_string();
        let out = inject_into(&html, &cfg(None, None, Some("gog-token"), Some("fb-token")));
        assert!(out.contains("<meta name=\"google-site-verification\" content=\"gog-token\">"));
        assert!(out.contains("<meta name=\"facebook-domain-verification\" content=\"fb-token\">"));
        let v = cfg(None, None, Some("x"), None);
        assert!(!v.any_enabled());
    }
    #[test]
    fn html_breakout_is_escaped() {
        let html = SENTINEL.to_string();
        let out = inject_into(
            &html,
            &cfg(None, None, Some("x\"><script>bad</script>"), None),
        );
        assert!(!out.contains("<script>bad</script>"));
        assert!(out.contains("&lt;script&gt;"));
    }
    #[test]
    fn load_from_env_filters_invalid_values() {
        unsafe { std::env::set_var("RAPROUTER_GTAG_ID", "  G-REAL123 ") };
        unsafe { std::env::set_var("RAPROUTER_META_PIXEL_ID", "not-a-number") };
        unsafe { std::env::set_var("RAPROUTER_GOOGLE_SITE_VERIFICATION", " gog ") };
        unsafe { std::env::remove_var("RAPROUTER_FACEBOOK_DOMAIN_VERIFICATION") };
        let cfg = load_from_env();
        assert_eq!(cfg.gtag_id.as_deref(), Some("G-REAL123"));
        assert_eq!(cfg.meta_pixel_id, None);
        assert_eq!(cfg.google_verification.as_deref(), Some("gog"));
        assert_eq!(cfg.facebook_domain_verification, None);
        unsafe { std::env::set_var("RAPROUTER_GTAG_ID", "   ") };
        unsafe { std::env::remove_var("RAPROUTER_META_PIXEL_ID") };
        unsafe { std::env::remove_var("RAPROUTER_GOOGLE_SITE_VERIFICATION") };
        let cfg = load_from_env();
        assert_eq!(cfg.gtag_id, None);
        assert!(!cfg.any_enabled());
        unsafe { std::env::remove_var("RAPROUTER_GTAG_ID") };
    }
}
