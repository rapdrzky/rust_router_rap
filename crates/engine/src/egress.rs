#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    Forward,
    Vercel,
    Cloudflare,
    Deno,
}
impl ProxyKind {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "vercel" => Self::Vercel,
            "cloudflare" => Self::Cloudflare,
            "deno" => Self::Deno,
            _ => Self::Forward,
        }
    }
    pub fn is_relay(self) -> bool {
        !matches!(self, Self::Forward)
    }
}
#[derive(Clone)]
pub struct EgressProxy {
    pub id: String,
    pub name: String,
    pub url: String,
    pub kind: ProxyKind,
    pub relay_token: Option<String>,
}
impl std::fmt::Debug for EgressProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EgressProxy")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("url", &self.url)
            .field("kind", &self.kind)
            .field(
                "relay_token",
                &self.relay_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}
impl EgressProxy {
    pub fn connection_label(egress: Option<&EgressProxy>) -> Option<String> {
        egress.map(|e| {
            let kind = if e.kind.is_relay() { "relay" } else { "proxy" };
            format!("{kind}:{}", e.name)
        })
    }
}
