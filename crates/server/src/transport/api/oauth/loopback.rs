use super::connect::complete_exchange;
use super::registry::{OAuthProvider, provider_registry};
use providers::proxy::AppState;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
pub static ACTIVE_LISTENERS: LazyLock<Mutex<HashMap<String, JoinHandle<()>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
fn loopback_config(id: &str) -> (u16, String) {
    match id {
        "codex" => (1455, "/auth/callback".to_string()),
        _ => (8208, "/oauth2callback".to_string()),
    }
}
pub(super) struct ListenInfo {
    port: u16,
    path: String,
    host: String,
}
impl ListenInfo {
    pub(super) fn redirect_uri(&self) -> String {
        format!("http://{}:{}{}", self.host, self.port, self.path)
    }
}
pub(super) async fn spawn_loopback_listener(
    state: &AppState,
    p: &OAuthProvider,
) -> anyhow::Result<ListenInfo> {
    let (port, path) = loopback_config(p.id);
    let path_for_listener = path.clone();
    let addr = format!("127.0.0.1:{port}");
    let listener = {
        let mut attempts = 0u32;
        loop {
            match TcpListener::bind(&addr).await {
                Ok(l) => break l,
                Err(e) => {
                    attempts += 1;
                    if attempts >= 10 {
                        return Err(anyhow::anyhow!("cannot bind loopback {addr}: {e}"));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                }
            }
        }
    };
    let pid = p.id.to_string();
    let pid_key = pid.clone();
    let pool = state.pool.clone();
    let engine = state.engine.clone();
    let handle = tokio::spawn(async move {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
        while std::time::Instant::now() < deadline {
            let accept = listener.accept();
            let Ok(Ok((mut sock, _))) =
                tokio::time::timeout(std::time::Duration::from_secs(5), accept).await
            else {
                continue;
            };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 1024];
            for _ in 0..64 {
                match sock.read(&mut tmp).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                }
            }
            let head = String::from_utf8_lossy(&buf);
            let target = head
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            let (req_path, qs) = match target.split_once('?') {
                Some((a, b)) => (a.to_string(), b.to_string()),
                None => (target, String::new()),
            };
            let callback_session_hash = head
                .lines()
                .find_map(|l| {
                    l.strip_prefix("Cookie:")
                        .or_else(|| l.strip_prefix("cookie:"))
                })
                .and_then(|cookie_header| {
                    cookie_header.split(';').find_map(|cookie| {
                        let parts: Vec<&str> = cookie.trim().split('=').collect();
                        if parts.len() == 2 && parts[0] == "rap_dash" {
                            Some(parts[1].to_string())
                        } else {
                            None
                        }
                    })
                })
                .unwrap_or_default();
            let params: HashMap<String, String> = qs
                .split('&')
                .filter_map(|kv| {
                    let (k, v) = kv.split_once('=')?;
                    Some((
                        urlencoding::decode(k).ok()?.into_owned(),
                        urlencoding::decode(v).ok()?.into_owned(),
                    ))
                })
                .collect();
            let body = "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"></head>\
                <body style=\"font-family:system-ui;background:#161311;color:#eee;display:flex;align-items:center;justify-content:center;height:100vh;margin:0\">\
                <div style=\"text-align:center\"><p style=\"font-size:15px\">Authentication finished - you can close this tab.</p></div></body></html>";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
            let host_ok = head
                .lines()
                .find_map(|l| l.strip_prefix("Host:").or_else(|| l.strip_prefix("host:")))
                .and_then(|h| h.split(':').next())
                .map(|h| {
                    let h = h.trim();
                    h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1" || h == "[::1]"
                })
                .unwrap_or(false);
            if req_path == path_for_listener && host_ok {
                if let Some(err) = params.get("error") {
                    tracing::warn!("oauth {pid} callback error: {err}");
                } else if let (Some(code), Some(st)) = (params.get("code"), params.get("state"))
                    && let Some(p) = provider_registry(&pid)
                {
                    let redirect_uri = format!("http://localhost:{port}{path_for_listener}");
                    match complete_exchange(
                        &pool,
                        &p,
                        code.clone(),
                        st.clone(),
                        &redirect_uri,
                        &callback_session_hash,
                    )
                    .await
                    {
                        Ok(msg) => {
                            let _ = engine.refresh_cache().await;
                            tracing::info!("oauth {pid}: {msg}");
                        }
                        Err(e) => tracing::warn!("oauth {pid} exchange failed: {e}"),
                    }
                }
                break;
            }
        }
    });
    if let Ok(mut active) = ACTIVE_LISTENERS.lock() {
        active.insert(pid_key, handle);
    }
    Ok(ListenInfo {
        port,
        path,
        host: "localhost".to_string(),
    })
}
