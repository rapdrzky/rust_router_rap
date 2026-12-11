use axum::Router;
use axum::middleware;
use axum::routing::get;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::format::FmtSpan;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crypto::secrets;
use engine::auth;
use providers::{proxy, router};
use server::infra::{config, paths, security, sysinfo};
use server::transport::{api, http};
use store::db;

pub const DEFAULT_PORT: u16 = 20128;

fn is_dashboard_bind(ip: std::net::IpAddr) -> bool {
    ip.is_loopback() || ip.is_unspecified()
}

type LogSink = (
    std::sync::mpsc::SyncSender<Vec<u8>>,
    std::sync::Arc<std::sync::Mutex<Option<Vec<u8>>>>,
);

struct LogWriter {
    sink: std::sync::mpsc::SyncSender<Vec<u8>>,
    partial: std::sync::Arc<std::sync::Mutex<Option<Vec<u8>>>>,
}

const LOG_MAX_BYTES: u64 = 10 * 1024 * 1024;
const LOG_KEEP_ROTATED: usize = 5;

fn prune_rotated_logs(path: &std::path::Path) {
    let Some(dir) = path.parent() else {
        return;
    };
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut rotated: Vec<std::path::PathBuf> = read
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("raprouter-") && n.ends_with(".log"))
        })
        .collect();
    rotated.sort();
    while rotated.len() > LOG_KEEP_ROTATED {
        let oldest = rotated.remove(0);
        let _ = std::fs::remove_file(oldest);
    }
}

impl LogWriter {
    fn spawn(file: std::fs::File, path: std::path::PathBuf) -> LogSink {
        Self::spawn_with_limit(file, path, LOG_MAX_BYTES)
    }

    fn spawn_with_limit(file: std::fs::File, path: std::path::PathBuf, max_bytes: u64) -> LogSink {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1024);
        let partial = std::sync::Arc::new(std::sync::Mutex::new(None));
        let partial_clone = partial.clone();
        std::thread::spawn(move || {
            let mut file = file;
            let mut size = file.metadata().map(|m| m.len()).unwrap_or(0);
            for chunk in rx {
                let mut buf = chunk;
                if let Some(p) = partial_clone.lock().unwrap().take() {
                    buf = [p, buf].concat();
                }
                if buf.last() != Some(&b'\n') {
                    *partial_clone.lock().unwrap() = Some(buf);
                    continue;
                }
                if size > 0 && size + buf.len() as u64 > max_bytes {
                    let _ = std::io::Write::flush(&mut file);
                    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
                    let rotated = path.with_file_name(format!("raprouter-{stamp}.log"));
                    if std::fs::rename(&path, &rotated).is_ok()
                        && let Ok(next) = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&path)
                    {
                        file = next;
                        size = 0;
                        prune_rotated_logs(&path);
                    }
                }
                let _ = std::io::Write::write_all(&mut file, &buf);
                size += buf.len() as u64;
            }
        });
        (tx, partial)
    }
}

impl std::io::Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.sink
            .send(buf.to_vec())
            .map_err(|_| std::io::Error::other("log thread died"))?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogWriter {
    type Writer = Self;
    fn make_writer(&'a self) -> Self::Writer {
        LogWriter {
            sink: self.sink.clone(),
            partial: self.partial.clone(),
        }
    }
}

fn main() {
    if std::env::args().any(|a| a == "--health-check") {
        std::process::exit(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to build Tokio runtime for health check")
                .block_on(health_check()),
        );
    }
    if std::env::args().any(|a| a == "--print-dashboard-token") {
        std::process::exit(print_dashboard_token());
    }
    if std::env::args().any(|a| a == "--hash-dashboard-password") {
        std::process::exit(hash_dashboard_password());
    }
    paths::warm_root();
    if let Err(e) = paths::install() {
        eprintln!(
            "fatal: cannot use the state directory {} ({e}); \
             set RAPROUTER_STATE_DIR (state) or RAPROUTER_HOME (folder holding static/)",
            paths::state().display()
        );
        std::process::exit(1);
    }
    let config = config::Config::load().unwrap_or_else(|e| {
        eprintln!("fatal: failed to load configuration: {e}");
        std::process::exit(1);
    });
    let workers = config.tokio_workers.max(1);
    let max_blocking = config.tokio_max_blocking_threads.max(1);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .max_blocking_threads(max_blocking)
        .enable_all()
        .build()
        .expect("failed to build Tokio runtime");
    let exit_code = rt.block_on(async_main(config));
    if exit_code != 0 {
        std::process::exit(exit_code);
    }
}

async fn async_main(config: std::sync::Arc<config::Config>) -> i32 {
    api::public_site::mark_started();
    let json_logs = config.json_logs;

    let log_dir = std::path::Path::new("logs");
    if std::fs::create_dir_all(log_dir).is_err() {
        eprintln!("warning: could not create logs/ directory; continuing with stderr only");
    }
    let log_path = log_dir.join("raprouter.log");
    let log_sink = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok()
        .map(|file| LogWriter::spawn(file, log_path))
        .unwrap_or_else(|| {
            let (tx, _) = std::sync::mpsc::sync_channel(1);
            (tx, std::sync::Arc::new(std::sync::Mutex::new(None)))
        });
    let (log_sink, log_partial) = log_sink;
    let writer = LogWriter {
        sink: log_sink,
        partial: log_partial,
    };

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("raprouter=info,tower_http=info,warn"));
    let registry = tracing_subscriber::registry().with(filter);
    if json_logs {
        registry
            .with(
                tracing_subscriber::fmt::layer()
                    .with_writer(writer)
                    .with_ansi(false)
                    .json()
                    .with_current_span(true)
                    .with_span_events(FmtSpan::CLOSE),
            )
            .init();
    } else {
        registry
            .with(
                tracing_subscriber::fmt::layer()
                    .with_writer(writer)
                    .with_ansi(false),
            )
            .init();
    }
    tracing::info!(
        "App root: {}; state directory: {}",
        paths::root().display(),
        paths::state().display()
    );
    tracing::info!("{}", store::profile::summary(store::profile::get()));
    api::apply_pending_restore();
    let db_path = paths::database();
    tracing::info!("Database: {}", db_path.display());
    let db_path_str = db_path.to_string_lossy();
    let pool = match db::init_db(&db_path_str).await {
        Ok(pool) => pool,
        Err(e) => {
            tracing::error!(error = %e, "Failed to initialize database");
            return 1;
        }
    };
    let shared_pool: engine::SharedState = Arc::new(pool.clone());
    store::logs::init_audit_writer(pool.clone());
    db::spawn_wal_checkpoint(pool.clone());
    db::spawn_cache_cleanup(pool.clone());
    db::spawn_usage_retention(pool.clone());
    db::spawn_sqlite_maintenance(pool.clone());
    db::spawn_backups(
        pool.clone(),
        paths::state().to_path_buf(),
        db_path.to_path_buf(),
    );
    api::spawn_attachment_sweep(pool.clone());
    api::spawn_oauth_sweep(pool.clone());
    auth::spawn_session_sweep(pool.clone());
    sysinfo::spawn_sampler();
    // The run is recorded before the listener binds so a boot that fails on
    // bind still leaves a trace.
    let run_id = engine::domain::ids::new_id();
    if let Err(e) = store::uptime::begin_run(&pool, &run_id).await {
        tracing::warn!("uptime: could not record server start: {e}");
    }
    db::spawn_run_heartbeat(pool.clone(), run_id.clone());
    if let Err(e) = secrets::init_master_key(std::path::Path::new(".")) {
        eprintln!(
            "warning: secret encryption unavailable ({}); existing plaintext keys stay readable",
            e
        );
    }
    match secrets::init_dashboard_token(std::path::Path::new(".")) {
        Ok(Some(_token)) if secrets::dashboard_token_source() == Some("generated") => {
            tracing::info!(
                "Generated dashboard token; run `raprouter --print-dashboard-token` to read it"
            );
        }
        Ok(Some(_token)) => {}
        Ok(None) => {}
        Err(e) => {
            tracing::error!("Failed to init dashboard token: {}", e);
        }
    }
    if auth::dashboard_password().is_some_and(|stored| !stored.starts_with("pbkdf2-sha256:")) {
        tracing::warn!(
            "RR_DASHBOARD_PASSWORD holds the password itself; run `raprouter --hash-dashboard-password` and store its output there instead"
        );
    }
    let engine = Arc::new(router::RoutingEngine::new(shared_pool.clone()));
    engine.load_breaker_state().await;
    if let Err(e) = engine.refresh_cache().await {
        tracing::error!("Fatal: routing cache could not be loaded at startup: {e}");
        std::process::exit(1);
    }
    let app_state = proxy::AppState {
        pool: shared_pool.clone(),
        engine: engine.clone(),
        active_requests: std::sync::Arc::new(tokio::sync::RwLock::new(Vec::new())),
        cache_flights: std::sync::Arc::new(tokio::sync::Mutex::new(
            std::collections::HashMap::new(),
        )),
    };
    api::spawn_auto_sync(shared_pool.clone());
    let gateway = http::gateway_router(shared_pool.clone());
    let ops = http::ops_router(app_state.clone());
    let dashboard = http::dashboard_router(shared_pool.clone(), app_state.clone());
    let host = config.host.clone();
    let port: u16 = config.port;
    let addr: SocketAddr = format!("{}:{}", host, port)
        .parse()
        .unwrap_or_else(|_| SocketAddr::from((Ipv4Addr::LOCALHOST, DEFAULT_PORT)));
    let mut app: Router<()> = Router::new()
        .merge(gateway.with_state(app_state.clone()))
        .merge(ops);
    let cache = middleware::from_fn(http::no_cache_mw);
    let mut dash_pages = Router::new();
    for slug in http::DASHBOARD_SLUGS {
        dash_pages = dash_pages.route(&format!("/{slug}"), get(http::serve_dashboard));
    }
    app = app.merge(
        dash_pages
            .with_state(shared_pool.clone())
            .layer(cache.clone()),
    );
    for (old, new) in http::RETIRED_DASHBOARD_SLUGS {
        app = app.route(
            &format!("/{old}"),
            get(http::redirect_retired_slug)
                .with_state(*new)
                .layer(cache.clone()),
        );
    }
    app = app.route(
        "/user",
        get(http::serve_user_dashboard).layer(cache.clone()),
    );
    app = app.merge(http::landing_router(shared_pool.clone()).layer(cache));
    app = app.merge(
        Router::new()
            .route("/api/public/usages/stream", get(api::stream_public_usages))
            .route("/api/public/status", get(api::public_site::status))
            .route("/api/public/logs", get(api::public_site::logs))
            .route("/api/public/bansos", get(api::public_site::bansos))
            .with_state(app_state.clone()),
    );
    if is_dashboard_bind(addr.ip()) {
        app = app.merge(Router::new().nest("/api", dashboard));
        if !addr.ip().is_loopback() {
            tracing::warn!(
                "Dashboard served on {} with no authentication: every peer that can reach this \
                 port can read it, and can write to it only from loopback unless \
                 RAPROUTER_DASHBOARD_ALLOW_REMOTE=1",
                addr
            );
        }
    } else {
        tracing::warn!(
            "Dashboard disabled on bind {}: pinned to a single non-local address, so no \
             on-box client can reach it. Set RAPROUTER_HOST=0.0.0.0 to serve it.",
            addr
        );
    }
    // Every unmatched request ends here: static files are served as-is, a miss
    // becomes a 404 page or the API JSON envelope. Set last so a later merge
    // cannot replace it.
    app = app.fallback(http::serve_static_or_404);
    let startup = store::notifications::NewNotification::new(
        "system",
        store::notifications::SEV_INFO,
        "Gateway online",
        format!("Rap Router is ready to accept requests at {addr}."),
    )
    .link("overview")
    .meta(serde_json::json!({ "host": host, "port": port }));
    match store::notifications::localize_legacy_titles(&pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!("localized {n} legacy notification titles"),
        Err(e) => tracing::warn!("notification title backfill failed: {e}"),
    }
    if let Err(e) = store::notifications::create(&pool, &startup).await {
        tracing::warn!("startup notification failed: {e}");
    }
    println!("Rap Router listening on {}", addr);
    app = app.layer(middleware::from_fn(security::https_redirect));
    app = app.layer(middleware::from_fn(security::security_headers));
    app = app.layer(middleware::from_fn(security::metrics));
    app = app.layer(middleware::from_fn(security::request_id));
    app = app.layer(tower_http::compression::CompressionLayer::new());
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(e) => {
            tracing::error!("Cannot bind {addr}: {e}");
            eprintln!("fatal: cannot bind {addr} ({e}); set RAPROUTER_HOST/RAPROUTER_PORT");
            std::process::exit(1);
        }
    };
    let shutdown = async {
        #[cfg(unix)]
        {
            let mut sigterm =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("failed to install SIGTERM handler");
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = sigterm.recv() => {}
            }
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("Shutdown signal received; draining connections");
    };
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
    .unwrap();
    if let Err(e) = store::uptime::end_run(&shared_pool, &run_id).await {
        tracing::warn!("uptime: could not record server stop: {e}");
    }
    // Connections are drained; the runtime and pool would drop the writers'
    // buffered rows with them. Flush and stop them first.
    tracing::info!("Flushing buffered audit rows");
    store::logs::audit_close().await;
    tracing::info!("Flushing buffered usage rows");
    db::usage::usage_close(&shared_pool).await;
    tracing::info!("Checkpointing SQLite WAL");
    db::shutdown_checkpoint(&shared_pool).await;
    0
}

fn print_dashboard_token() -> i32 {
    paths::warm_root();
    if let Err(e) = paths::install() {
        eprintln!("fatal: cannot use the state directory: {e}");
        return 1;
    }
    if let Err(e) = secrets::init_master_key(std::path::Path::new(".")) {
        eprintln!("fatal: cannot initialize the master key: {e}");
        return 1;
    }
    match secrets::init_dashboard_token(std::path::Path::new(".")) {
        Ok(Some(token)) => {
            println!("{token}");
            0
        }
        Ok(None) => {
            eprintln!("fatal: no dashboard token is configured");
            1
        }
        Err(e) => {
            eprintln!("fatal: cannot read the dashboard token: {e}");
            1
        }
    }
}

/// `--hash-dashboard-password`: read the password from stdin and print the
/// verifier to store in `RR_DASHBOARD_PASSWORD`, so the password itself never
/// lands in argv, a shell history entry, or a plain-text config file.
fn hash_dashboard_password() -> i32 {
    let mut password = String::new();
    if std::io::stdin().read_line(&mut password).is_err() {
        eprintln!("fatal: cannot read the password from stdin");
        return 1;
    }
    let password = password.trim_end_matches(['\r', '\n']);
    if password.is_empty() {
        eprintln!("fatal: the password must not be empty");
        return 1;
    }
    println!("{}", auth::hash_password(password));
    0
}

async fn health_check() -> i32 {
    paths::warm_root();
    let _ = paths::install();
    let config =
        config::Config::load().unwrap_or_else(|_| std::sync::Arc::new(config::Config::default()));
    let host = config.host.clone();
    let port: u16 = config.port;
    let client_host = if host == "0.0.0.0" || host == "::" {
        "127.0.0.1"
    } else {
        host.as_str()
    };
    // `/ready` reports an unavailable database or missing routing configuration
    // as a non-2xx status; `/health` only proves the process can answer.
    let url = format!("http://{}:{}/ready", client_host, port);
    match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()
    {
        Ok(client) => match client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => 0,
            Ok(resp) => {
                let status = resp.status();
                let snippet = match resp.bytes().await {
                    Ok(body) if !body.is_empty() => {
                        let head = &body[..body.len().min(300)];
                        Some(String::from_utf8_lossy(head).trim().to_string())
                    }
                    _ => None,
                };
                match snippet {
                    Some(body) if !body.is_empty() => {
                        eprintln!("health-check: {url} returned {status}: {body}")
                    }
                    _ => eprintln!("health-check: {url} returned {status}"),
                }
                1
            }
            Err(e) => {
                eprintln!("health-check: {url} unreachable: {e}");
                1
            }
        },
        Err(e) => {
            eprintln!("health-check: could not build client: {e}");
            1
        }
    }
}

#[cfg(test)]
mod log_tests {
    use super::LogWriter;
    use std::io::Write;
    fn writer_for(tag: &str) -> (std::path::PathBuf, LogWriter) {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-log-{tag}-{}",
            engine::domain::ids::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("raprouter.log");
        let file = std::fs::File::create(&path).unwrap();
        let (tx, partial) = LogWriter::spawn_with_limit(file, path.clone(), 32);
        (dir, LogWriter { sink: tx, partial })
    }
    #[test]
    fn writes_lines() {
        let (dir, mut w) = writer_for("lines");
        writeln!(w, "hello").unwrap();
        drop(w);
        std::thread::sleep(std::time::Duration::from_millis(50));
        let text = std::fs::read_to_string(dir.join("raprouter.log")).unwrap();
        assert_eq!(text, "hello\n");
    }
    #[test]
    fn rotates_when_the_file_limit_is_reached() {
        let (dir, mut w) = writer_for("rotate");
        writeln!(w, "12345678901234567890").unwrap();
        writeln!(w, "abcdefghijabcdefghij").unwrap();
        drop(w);
        std::thread::sleep(std::time::Duration::from_millis(50));
        let rotated = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().starts_with("raprouter-"));
        assert!(rotated, "expected a rotated log file");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn buffers_partial_lines() {
        let (dir, mut w) = writer_for("partial");
        write!(w, "hel").unwrap();
        writeln!(w, "lo").unwrap();
        drop(w);
        std::thread::sleep(std::time::Duration::from_millis(50));
        let text = std::fs::read_to_string(dir.join("raprouter.log")).unwrap();
        assert_eq!(text, "hello\n");
    }
}
