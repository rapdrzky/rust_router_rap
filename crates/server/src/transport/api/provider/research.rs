use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Debug, Deserialize, Clone)]
pub struct ResearchQuery {
    pub query: String,
    #[serde(default)]
    pub max_results: Option<u32>,
}
const LITE_URL: &str = "https://lite.duckduckgo.com/lite/?q=";
const MAX_ROWS: u32 = 10;
pub async fn playground_research(
    State(state): State<providers::proxy::AppState>,
    headers: axum::http::HeaderMap,
    Json(body): Json<ResearchQuery>,
) -> Response {
    if let Err(resp) =
        crate::transport::api::playground::key_policy_for(&state.pool, &headers).await
    {
        return resp;
    }
    let query = body.query.trim().to_string();
    if query.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("research_query_required", "query must not be empty"),
        )
            .into_response();
    }
    if query.len() > 512 {
        return (
            StatusCode::BAD_REQUEST,
            engine::errors::body("research_query_too_long", "query is longer than 512 bytes"),
        )
            .into_response();
    }
    let limit = body.max_results.unwrap_or(5).clamp(1, MAX_ROWS);
    let url = format!("{LITE_URL}{}", urlencoding::encode(&query));
    let resp = match engine::http::http_client()
        .get(&url)
        .header(
            "user-agent",
            "Mozilla/5.0 (compatible; raprouter-playground)",
        )
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("research: search upstream unreachable: {e}");
            return (
                StatusCode::BAD_GATEWAY,
                engine::errors::body(
                    "research_upstream_unreachable",
                    "search upstream unreachable",
                ),
            )
                .into_response();
        }
    };
    let status = resp.status();
    let html = match resp.text().await {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!("research: {status}: {e}");
            return (
                StatusCode::BAD_GATEWAY,
                engine::errors::body(
                    "research_upstream_unreachable",
                    "search upstream unreachable",
                ),
            )
                .into_response();
        }
    };
    let data: Vec<Value> = parse_lite(&html, limit)
        .into_iter()
        .map(|r| json!({ "title": r.title, "url": r.url, "snippet": r.snippet }))
        .collect();
    Json(json!({ "data": data })).into_response()
}
struct LiteResult {
    title: String,
    url: String,
    snippet: String,
}
fn parse_lite(html: &str, limit: u32) -> Vec<LiteResult> {
    let mut out: Vec<LiteResult> = Vec::new();
    let mut rest = html;
    while out.len() < limit as usize {
        let Some(uddg_at) = find_marker(rest, "uddg=") else {
            break;
        };
        let after_uddg = &rest[uddg_at + "uddg=".len()..];
        let href_end = match (after_uddg.find('&'), after_uddg.find('"')) {
            (Some(a), Some(q)) => a.min(q),
            (Some(a), None) => a,
            (None, Some(q)) => q,
            (None, None) => break,
        };
        let encoded_url = urlencoding::decode(&after_uddg[..href_end])
            .map(|c| c.into_owned())
            .unwrap_or_default();
        let rest_after_url = &after_uddg[href_end..];
        let Some(title_start) = find_marker(rest_after_url, ">") else {
            break;
        };
        let after_gt = &rest_after_url[title_start + 1..];
        let Some(title_end) = after_gt.find("</a>") else {
            break;
        };
        let title = strip_tags(&after_gt[..title_end]);
        rest = &after_gt[title_end..];
        let snippet = match find_marker(rest, "result-snippet")
            .and_then(|at| find_marker(&rest[at..], ">").map(|gt| at + gt + 1))
        {
            Some(start) => match rest[start..].find("</td>") {
                Some(end) => strip_tags(&rest[start..start + end]),
                None => String::new(),
            },
            None => String::new(),
        };
        if encoded_url.is_empty() {
            continue;
        }
        out.push(LiteResult {
            title,
            url: encoded_url,
            snippet,
        });
    }
    out
}
fn find_marker(hay: &str, marker: &str) -> Option<usize> {
    hay.find(marker)
}
fn strip_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    loop {
        match rest.find('<') {
            Some(at) => {
                out.push_str(&rest[..at]);
                let after = &rest[at..];
                match after.find('>') {
                    Some(gt) => {
                        rest = &after[gt + 1..];
                        continue;
                    }
                    None => break,
                }
            }
            None => {
                out.push_str(rest);
                break;
            }
        }
    }
    html_entity_decode(&out)
}
fn html_entity_decode(text: &str) -> String {
    let plain = text
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
    plain.trim().to_string()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_organic_rows() {
        let html = r#"<table><tr><td>1.</td><td><a rel="nofollow" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa&amp;rut=abc">Example &amp; Co</a></td></tr><tr><td class='result-snippet'>Rust &<b>html</b> intro</td></tr>"#;
        let rows = parse_lite(html, 5);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].url, "https://example.com/a");
        assert_eq!(rows[0].title, "Example & Co");
        assert_eq!(rows[0].snippet, "Rust &html intro");
    }
    #[test]
    fn honours_limit() {
        let row = r#"<a rel="nofollow" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fx">t</a>"#;
        let html = row.repeat(20);
        assert_eq!(parse_lite(&html, 3).len(), 3);
    }
    #[test]
    fn skips_rows_without_a_url() {
        let html = r#"<a rel="nofollow" href="//duckduckgo.com/l">ad</a>"#;
        assert!(parse_lite(html, 5).is_empty());
    }
}
