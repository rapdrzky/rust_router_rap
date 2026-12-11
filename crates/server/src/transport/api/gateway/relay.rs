#![allow(clippy::items_after_test_module)]

use axum::{
    extract::{Json, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use providers::proxy::AppState;
use serde::Deserialize;
use serde_json::json;
const DEPLOY_TIMEOUT_SECS: u64 = 120;
const POLL_INTERVAL_MS: u64 = 2000;
#[derive(Debug, Deserialize)]
pub struct DeployInput {
    pub kind: String,
    #[serde(default)]
    pub project_name: String,
    pub token: String,
    #[serde(default)]
    pub relay_token: String,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub org_domain: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct RelayCodeQuery {
    pub kind: String,
}
pub fn relay_code(kind: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match kind {
        "vercel" => Some((
            "api/relay.js",
            r#"export const config = { runtime: "edge" };
function ipv4Blocked(h) {
  const m = h.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (!m) return false;
  const o = m.slice(1).map(Number);
  return o.some((n) => n > 255) ||
    o[0] === 0 || o[0] === 10 || o[0] === 127 ||
    (o[0] === 169 && o[1] === 254) ||
    (o[0] === 172 && o[1] >= 16 && o[1] <= 31) ||
    (o[0] === 192 && o[1] === 168);
}
function blockedTarget(target) {
  let url;
  try {
    url = new URL(target);
  } catch {
    return true;
  }
  if (url.protocol !== "https:") return true;
  const host = url.hostname.replace(/^\[|\]$/g, "").toLowerCase();
  if (host === "localhost") return true;
  if (ipv4Blocked(host)) return true;
  const mapped = host.match(/^::ffff:(\d+\.\d+\.\d+\.\d+)$/);
  if (mapped) return ipv4Blocked(mapped[1]);
  if (host === "::1" || host === "0:0:0:0:0:0:0:1") return true;
  if (/^fe80/i.test(host) || /^f[cd]/i.test(host)) return true;
  return false;
}
export default async function handler(req) {
  const token = process.env.RAPROUTER_RELAY_TOKEN;
  if (!token || req.headers.get("x-relay-token") !== token) {
    return new Response(JSON.stringify({ error: "forbidden" }), {
      status: 403,
      headers: { "content-type": "application/json" },
    });
  }
  const target = req.headers.get("x-relay-target");
  const relayPath = req.headers.get("x-relay-path") || "/";
  if (!target) {
    return new Response(JSON.stringify({ error: "Missing x-relay-target header" }), {
      status: 400,
      headers: { "content-type": "application/json" },
    });
  }
  const targetUrl = target.replace(/\/$/, "") + relayPath;
  // x-relay-path can move the host ("@127.0.0.1/"), so the URL actually fetched is checked too.
  if (blockedTarget(target) || blockedTarget(targetUrl)) {
    return new Response(JSON.stringify({ error: "blocked" }), {
      status: 400,
      headers: { "content-type": "application/json" },
    });
  }
  const headers = new Headers(req.headers);
  headers.delete("x-relay-target");
  headers.delete("x-relay-path");
  headers.delete("host");
  headers.delete("cookie");
  headers.delete("x-relay-token");
  const init = { method: req.method, headers };
  if (req.method !== "GET" && req.method !== "HEAD") {
    init.body = req.body;
    init.duplex = "half";
  }
  try {
    const response = await fetch(targetUrl, init);
    return new Response(response.body, { status: response.status, headers: response.headers });
  } catch (error) {
    return new Response(JSON.stringify({ error: error.message }), {
      status: 502,
      headers: { "content-type": "application/json" },
    });
  }
}
"#,
            "Deploy this as a Vercel project (file api/relay.js, rewrite /(.*) to /api/relay). Set RAPROUTER_RELAY_TOKEN in the Vercel project's environment to the relay shared token entered here, then paste the project URL here.",
        )),
        "cloudflare" => Some((
            "index.js",
            r#"function ipv4Blocked(h) {
  const m = h.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (!m) return false;
  const o = m.slice(1).map(Number);
  return o.some((n) => n > 255) ||
    o[0] === 0 || o[0] === 10 || o[0] === 127 ||
    (o[0] === 169 && o[1] === 254) ||
    (o[0] === 172 && o[1] >= 16 && o[1] <= 31) ||
    (o[0] === 192 && o[1] === 168);
}
function blockedTarget(target) {
  let url;
  try {
    url = new URL(target);
  } catch {
    return true;
  }
  if (url.protocol !== "https:") return true;
  const host = url.hostname.replace(/^\[|\]$/g, "").toLowerCase();
  if (host === "localhost") return true;
  if (ipv4Blocked(host)) return true;
  const mapped = host.match(/^::ffff:(\d+\.\d+\.\d+\.\d+)$/);
  if (mapped) return ipv4Blocked(mapped[1]);
  if (host === "::1" || host === "0:0:0:0:0:0:0:1") return true;
  if (/^fe80/i.test(host) || /^f[cd]/i.test(host)) return true;
  return false;
}
export default {
  async fetch(request) {
    const token = process.env.RAPROUTER_RELAY_TOKEN;
    if (!token || request.headers.get("x-relay-token") !== token) {
      return new Response(JSON.stringify({ error: "forbidden" }), {
        status: 403,
        headers: { "content-type": "application/json" },
      });
    }
    const target = request.headers.get("x-relay-target");
    const relayPath = request.headers.get("x-relay-path") || "/";
    if (!target) {
      return new Response(JSON.stringify({ error: "Missing x-relay-target header" }), {
        status: 400,
        headers: { "content-type": "application/json" },
      });
    }
    const targetUrl = target.replace(/\/$/, "") + relayPath;
    // x-relay-path can move the host ("@127.0.0.1/"), so the URL actually fetched is checked too.
    if (blockedTarget(target) || blockedTarget(targetUrl)) {
      return new Response(JSON.stringify({ error: "blocked" }), {
        status: 400,
        headers: { "content-type": "application/json" },
      });
    }
    const headers = new Headers(request.headers);
    headers.delete("x-relay-target");
    headers.delete("x-relay-path");
    headers.delete("host");
    headers.delete("cookie");
    headers.delete("x-relay-token");
    const init = { method: request.method, headers };
    if (request.method !== "GET" && request.method !== "HEAD") {
      init.body = request.body;
      init.duplex = "half";
    }
    try {
      const response = await fetch(targetUrl, init);
      return new Response(response.body, { status: response.status, headers: response.headers });
    } catch (error) {
      return new Response(JSON.stringify({ error: error.message }), {
        status: 502,
        headers: { "content-type": "application/json" },
      });
    }
  },
};
"#,
            "Create a Worker, set RAPROUTER_RELAY_TOKEN in its environment to the relay shared token entered here, paste this as index.js, deploy, enable the workers.dev route, then paste that URL here.",
        )),
        "deno" => Some((
            "main.ts",
            r#"function ipv4Blocked(h) {
  const m = h.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (!m) return false;
  const o = m.slice(1).map(Number);
  return o.some((n) => n > 255) ||
    o[0] === 0 || o[0] === 10 || o[0] === 127 ||
    (o[0] === 169 && o[1] === 254) ||
    (o[0] === 172 && o[1] >= 16 && o[1] <= 31) ||
    (o[0] === 192 && o[1] === 168);
}
function blockedTarget(target) {
  let url;
  try {
    url = new URL(target);
  } catch {
    return true;
  }
  if (url.protocol !== "https:") return true;
  const host = url.hostname.replace(/^\[|\]$/g, "").toLowerCase();
  if (host === "localhost") return true;
  if (ipv4Blocked(host)) return true;
  const mapped = host.match(/^::ffff:(\d+\.\d+\.\d+\.\d+)$/);
  if (mapped) return ipv4Blocked(mapped[1]);
  if (host === "::1" || host === "0:0:0:0:0:0:0:1") return true;
  if (/^fe80/i.test(host) || /^f[cd]/i.test(host)) return true;
  return false;
}
Deno.serve(async (request) => {
  const token = Deno.env.get("RAPROUTER_RELAY_TOKEN");
  if (!token || request.headers.get("x-relay-token") !== token) {
    return new Response(JSON.stringify({ error: "forbidden" }), {
      status: 403,
      headers: { "content-type": "application/json" },
    });
  }
  const target = request.headers.get("x-relay-target");
  const relayPath = request.headers.get("x-relay-path") || "/";
  if (!target) {
    return new Response(JSON.stringify({ error: "Missing x-relay-target header" }), {
      status: 400,
      headers: { "content-type": "application/json" },
    });
  }
  const targetUrl = target.replace(/\/$/, "") + relayPath;
  // x-relay-path can move the host ("@127.0.0.1/"), so the URL actually fetched is checked too.
  if (blockedTarget(target) || blockedTarget(targetUrl)) {
    return new Response(JSON.stringify({ error: "blocked" }), {
      status: 400,
      headers: { "content-type": "application/json" },
    });
  }
  const headers = new Headers(request.headers);
  headers.delete("x-relay-target");
  headers.delete("x-relay-path");
  headers.delete("host");
  headers.delete("cookie");
  headers.delete("x-relay-token");
  const init = { method: request.method, headers };
  if (request.method !== "GET" && request.method !== "HEAD") {
    init.body = request.body;
    init.duplex = "half";
  }
  try {
    const response = await fetch(targetUrl, init);
    return new Response(response.body, { status: response.status, headers: response.headers });
  } catch (error) {
    return new Response(JSON.stringify({ error: error.message }), {
      status: 502,
      headers: { "content-type": "application/json" },
    });
  }
});
"#,
            "Create a Deno Deploy app, set RAPROUTER_RELAY_TOKEN in its environment to the relay shared token entered here, paste this as main.ts, deploy, then paste the project URL here.",
        )),
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::relay_code;
    use std::process::Command;

    #[test]
    fn generated_relays_fail_closed_and_strip_relay_token_before_forwarding() {
        let snippets = ["vercel", "cloudflare", "deno"]
            .into_iter()
            .map(|kind| relay_code(kind).unwrap().1)
            .collect::<Vec<_>>();
        let snippets_json = serde_json::to_string(&snippets).unwrap();
        let script = r#"
const snippets = __SNIPPETS__;
const expectedToken = "relay+/=secret";
const assert = (ok, message) => { if (!ok) throw new Error(message); };
let fetchCalls = [];
globalThis.fetch = async (url, init) => {
  fetchCalls.push({ url, headers: new Headers(init.headers) });
  return new Response("ok", { status: 200 });
};

for (const [index, source] of snippets.entries()) {
  let denoHandler;
  globalThis.Deno = {
    env: { get: (name) => process.env[name] },
    serve: (handler) => { denoHandler = handler; },
  };
  const encoded = Buffer.from(source, "utf8").toString("base64");
  const module = await import(`data:text/javascript;base64,${encoded}`);
  const handler = index === 0 ? module.default
    : index === 1 ? module.default.fetch
    : denoHandler;
  assert(typeof handler === "function", `handler missing for snippet ${index}`);
  fetchCalls = [];

  const invoke = async (configuredToken, suppliedToken, target = "https://target.example", relayPath = "/resource") => {
    if (configuredToken === null) delete process.env.RAPROUTER_RELAY_TOKEN;
    else process.env.RAPROUTER_RELAY_TOKEN = configuredToken;
    const headers = new Headers({
      "x-relay-target": target,
      "x-relay-path": relayPath,
      authorization: "Bearer user-credential",
    });
    if (suppliedToken !== null) headers.set("x-relay-token", suppliedToken);
    return handler(new Request("https://relay.example/", { headers }));
  };
  const denied = async (configuredToken, suppliedToken, label) => {
    const response = await invoke(configuredToken, suppliedToken);
    assert(response.status === 403, `${label}: expected 403, got ${response.status}`);
    assert(fetchCalls.length === 0, `${label}: forwarded despite denied token`);
  };

  await denied(null, expectedToken, `snippet ${index}, unset token`);
  await denied("", expectedToken, `snippet ${index}, empty token`);
  await denied(expectedToken, null, `snippet ${index}, missing presented token`);
  await denied(expectedToken, "wrong-token", `snippet ${index}, wrong token`);
  for (const relayPath of ["@127.0.0.1/", "@"]) {
    const blocked = await invoke(expectedToken, expectedToken, "https://example.com", relayPath);
    assert(blocked.status === 400, `snippet ${index}: relay path ${relayPath} was not blocked`);
    assert(fetchCalls.length === 0, `snippet ${index}: relay path ${relayPath} reached fetch`);
  }
  const response = await invoke(expectedToken, expectedToken);
  assert(response.status === 200, `snippet ${index}: valid token was rejected`);
  assert(fetchCalls.length === 1, `snippet ${index}: valid token was not forwarded`);
  const forwarded = fetchCalls[0].headers;
  for (const name of ["x-relay-token", "x-relay-target", "x-relay-path"]) {
    assert(!forwarded.has(name), `snippet ${index}: leaked ${name} to target`);
  }
  assert(
    forwarded.get("authorization") === "Bearer user-credential",
    `snippet ${index}: upstream Authorization was not preserved after valid relay auth`,
  );
}
"#
        .replace("__SNIPPETS__", &snippets_json);
        let output = Command::new("node")
            .args(["--input-type=module", "-e", &script])
            .output()
            .expect("Node.js is required to execute generated relay regression cases");
        assert!(
            output.status.success(),
            "generated relay regression failed:\n{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
pub async fn relay_code_handler(Query(q): Query<RelayCodeQuery>) -> impl IntoResponse {
    match relay_code(q.kind.trim()) {
        Some((filename, code, hint)) => (
            StatusCode::OK,
            Json(
                json!({ "kind": q.kind.trim(), "filename": filename, "code": code, "hint": hint }),
            ),
        )
            .into_response(),
        None => (
            StatusCode::BAD_REQUEST,
            engine::errors::body(
                "relay_unknown_kind",
                format!("unknown relay kind '{}'", q.kind),
            ),
        )
            .into_response(),
    }
}
pub async fn deploy_relay(
    State(state): State<AppState>,
    Json(input): Json<DeployInput>,
) -> impl IntoResponse {
    let kind = input.kind.trim().to_string();
    if relay_code(&kind).is_none() {
        return bad(format!(
            "unknown relay kind '{kind}' (expected vercel, cloudflare or deno)"
        ));
    }
    let token = input.token.trim().to_string();
    if token.is_empty() {
        return bad("an API token is required".into());
    }
    let relay_token = input.relay_token.trim().to_string();
    if relay_token.is_empty() {
        return bad("a relay shared token is required".into());
    }
    let project = {
        let p = input.project_name.trim();
        if p.is_empty() {
            format!("rap-relay-{}", chrono::Utc::now().format("%H%M%S"))
        } else {
            sanitize_project_name(p)
        }
    };
    let deployed = match kind.as_str() {
        "vercel" => deploy_vercel(&token, &project).await,
        "cloudflare" => {
            let Some(account) = input
                .account_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return bad("a Cloudflare account id is required".into());
            };
            if account.len() != 32 || !account.chars().all(|c| c.is_ascii_hexdigit()) {
                return bad("a Cloudflare account id must be 32 hex characters".into());
            }
            deploy_cloudflare(&token, account, &project).await
        }
        "deno" => {
            let Some(org) = input
                .org_domain
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return bad("a Deno organization domain is required".into());
            };
            if !org
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
                || !org.contains('.')
            {
                return bad("a Deno organization domain must be a bare hostname".into());
            }
            deploy_deno(&token, org, &project).await
        }
        _ => unreachable!("kind was validated above"),
    };
    let url = match deployed {
        Ok(u) => u,
        Err(e) => {
            tracing::warn!("relay deploy failed: {e}");
            return (
                StatusCode::BAD_GATEWAY,
                engine::errors::body("relay_deploy_failed", "relay deploy failed"),
            )
                .into_response();
        }
    };
    match crate::transport::api::create_proxy_row(&state, &project, &url, &kind, &relay_token).await
    {
        Ok(id) => (
            StatusCode::CREATED,
            Json(json!({ "id": id, "name": project, "url": url, "kind": kind })),
        )
            .into_response(),
        Err(e) => {
            tracing::error!("relay registered at {url} but could not be registered: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                engine::errors::body(
                    "relay_registration_failed",
                    "relay deployed but could not be registered",
                ),
            )
                .into_response()
        }
    }
}
fn bad(msg: String) -> axum::response::Response {
    (
        StatusCode::BAD_REQUEST,
        engine::errors::body("relay_invalid", msg),
    )
        .into_response()
}
fn sanitize_project_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("rap-relay-{}", chrono::Utc::now().format("%H%M%S"))
    } else {
        trimmed
    }
}
const VERCEL_API: &str = "https://api.vercel.com";
async fn deploy_vercel(token: &str, project: &str) -> anyhow::Result<String> {
    let (filename, code, _) =
        relay_code("vercel").ok_or_else(|| anyhow::anyhow!("vercel relay code not found"))?;
    let client = engine::http::http_client();
    let body = json!({
        "name": project,
        "files": [
            { "file": filename, "data": code },
            { "file": "package.json", "data": json!({ "name": project, "version": "1.0.0" }).to_string() },
            { "file": "vercel.json", "data": json!({
                "rewrites": [{ "source": "/(.*)", "destination": "/api/relay" }]
            }).to_string() },
        ],
        "projectSettings": { "framework": null },
        "target": "production",
    });
    let resp = client
        .post(format!("{VERCEL_API}/v13/deployments"))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        anyhow::bail!(
            "Vercel rejected the deployment (HTTP {}): {}",
            status.as_u16(),
            brief(&text)
        );
    }
    let v: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| anyhow::anyhow!("Vercel returned an unreadable response: {e}"))?;
    let deployment_id = v["id"]
        .as_str()
        .or_else(|| v["uid"].as_str())
        .ok_or_else(|| anyhow::anyhow!("Vercel did not return a deployment id"))?
        .to_string();
    let project_ref = v["projectId"].as_str().unwrap_or(project).to_string();
    let _ = client
        .patch(format!("{VERCEL_API}/v9/projects/{project_ref}"))
        .bearer_auth(token)
        .json(&json!({ "ssoProtection": null }))
        .send()
        .await;
    let url = poll_vercel(client, token, &deployment_id).await?;
    Ok(format!("https://{url}"))
}
async fn poll_vercel(
    client: &reqwest::Client,
    token: &str,
    deployment_id: &str,
) -> anyhow::Result<String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(DEPLOY_TIMEOUT_SECS);
    loop {
        let resp = client
            .get(format!("{VERCEL_API}/v13/deployments/{deployment_id}"))
            .bearer_auth(token)
            .send()
            .await?;
        let v: serde_json::Value = resp.json().await.unwrap_or_default();
        match v["readyState"].as_str() {
            Some("READY") => {
                return v["url"].as_str().map(str::to_string).ok_or_else(|| {
                    anyhow::anyhow!("Vercel deployment is ready but reported no url")
                });
            }
            Some("ERROR") | Some("CANCELED") => {
                anyhow::bail!(
                    "Vercel deployment failed (readyState {})",
                    v["readyState"].as_str().unwrap_or("?")
                );
            }
            _ => {}
        }
        if std::time::Instant::now() >= deadline {
            anyhow::bail!("Vercel deployment did not become ready within {DEPLOY_TIMEOUT_SECS}s");
        }
        tokio::time::sleep(std::time::Duration::from_millis(POLL_INTERVAL_MS)).await;
    }
}
const CLOUDFLARE_API: &str = "https://api.cloudflare.com/client/v4";
async fn deploy_cloudflare(token: &str, account_id: &str, project: &str) -> anyhow::Result<String> {
    let (filename, code, _) = relay_code("cloudflare")
        .ok_or_else(|| anyhow::anyhow!("cloudflare relay code not found"))?;
    let client = engine::http::http_client();
    let metadata = json!({
        "main_module": filename,
        "compatibility_date": "2024-03-20",
    });
    let form = reqwest::multipart::Form::new()
        .part(
            filename,
            reqwest::multipart::Part::text(code.to_string())
                .file_name(filename.to_string())
                .mime_str("application/javascript+module")?,
        )
        .part(
            "metadata",
            reqwest::multipart::Part::text(metadata.to_string())
                .file_name("metadata.json")
                .mime_str("application/json")?,
        );
    let script_url = format!("{CLOUDFLARE_API}/accounts/{account_id}/workers/scripts/{project}");
    let resp = client
        .put(&script_url)
        .bearer_auth(token)
        .multipart(form)
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        anyhow::bail!(
            "Cloudflare rejected the worker upload (HTTP {}): {}",
            status.as_u16(),
            cf_error(&text)
        );
    }
    let _ = client
        .post(format!("{script_url}/subdomain"))
        .bearer_auth(token)
        .json(&json!({ "enabled": true }))
        .send()
        .await;
    let sub_resp = client
        .get(format!(
            "{CLOUDFLARE_API}/accounts/{account_id}/workers/subdomain"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    let sub_text = sub_resp.text().await.unwrap_or_default();
    let sub: serde_json::Value = serde_json::from_str(&sub_text).unwrap_or_default();
    let subdomain = sub["result"]["subdomain"].as_str().unwrap_or("");
    if subdomain.is_empty() {
        anyhow::bail!(
            "worker deployed, but this account has no workers.dev subdomain; enable one in the Cloudflare dashboard, then add the URL manually"
        );
    }
    Ok(format!("https://{project}.{subdomain}.workers.dev"))
}
fn cf_error(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v["errors"][0]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| brief(text))
}
const DENO_API: &str = "https://api.deno.com/v2";
async fn deploy_deno(token: &str, org_domain: &str, project: &str) -> anyhow::Result<String> {
    let (filename, code, _) =
        relay_code("deno").ok_or_else(|| anyhow::anyhow!("deno relay code not found"))?;
    let client = engine::http::http_client();
    let create = client
        .post(format!("{DENO_API}/apps"))
        .bearer_auth(token)
        .json(&json!({
            "slug": project,
            "labels": { "custom.kind": "raprouter-relay" },
            "config": {
                "install": "deno install",
                "runtime": { "type": "dynamic", "entrypoint": filename },
            },
        }))
        .send()
        .await?;
    let status = create.status();
    let text = create.text().await.unwrap_or_default();
    if !status.is_success() {
        if status.as_u16() == 409 {
            anyhow::bail!("a Deno app named '{project}' already exists; choose another name");
        }
        anyhow::bail!(
            "Deno rejected the app (HTTP {}): {}",
            status.as_u16(),
            brief(&text)
        );
    }
    let app: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| anyhow::anyhow!("Deno returned an unreadable response: {e}"))?;
    let app_id = app["id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Deno did not return an app id"))?
        .to_string();
    let deploy = client
        .post(format!("{DENO_API}/apps/{app_id}/deploy"))
        .bearer_auth(token)
        .json(&json!({
            "assets": { filename: { "kind": "file", "content": code, "encoding": "utf-8" } },
        }))
        .send()
        .await?;
    let status = deploy.status();
    let text = deploy.text().await.unwrap_or_default();
    if !status.is_success() {
        let _ = client
            .delete(format!("{DENO_API}/apps/{app_id}"))
            .bearer_auth(token)
            .send()
            .await;
        anyhow::bail!(
            "Deno rejected the deployment (HTTP {}): {}",
            status.as_u16(),
            brief(&text)
        );
    }
    let revision: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let revision_id = revision["id"].as_str().unwrap_or("").to_string();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(DEPLOY_TIMEOUT_SECS);
    let mut state = revision["status"].as_str().unwrap_or("queued").to_string();
    while state == "queued" || state == "building" {
        if std::time::Instant::now() >= deadline {
            anyhow::bail!("Deno deployment did not finish within {DEPLOY_TIMEOUT_SECS}s");
        }
        tokio::time::sleep(std::time::Duration::from_millis(POLL_INTERVAL_MS)).await;
        let resp = client
            .get(format!("{DENO_API}/revisions/{revision_id}"))
            .bearer_auth(token)
            .send()
            .await?;
        let v: serde_json::Value = resp.json().await.unwrap_or_default();
        state = v["status"].as_str().unwrap_or(&state).to_string();
    }
    if state != "succeeded" {
        let _ = client
            .delete(format!("{DENO_API}/apps/{app_id}"))
            .bearer_auth(token)
            .send()
            .await;
        anyhow::bail!("Deno deployment ended in state '{state}'");
    }
    let org_slug = org_domain
        .trim()
        .trim_end_matches('/')
        .split('.')
        .next()
        .unwrap_or("");
    if org_slug.is_empty() {
        anyhow::bail!("the Deno organization domain '{org_domain}' has no org slug");
    }
    Ok(format!("https://{project}.{org_slug}.deno.net"))
}
fn brief(text: &str) -> String {
    let t = text.trim();
    if t.is_empty() {
        return "no response body".into();
    }
    t.chars().take(300).collect()
}
