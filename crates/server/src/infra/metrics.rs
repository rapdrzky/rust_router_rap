use std::sync::atomic::{AtomicU64, Ordering};

pub const TOKEN_ENV: &str = "RAPROUTER_METRICS_TOKEN";

/// Bearer token required for `/metrics` when configured; unset leaves the
/// endpoint open to loopback peers only.
pub fn configured_token() -> Option<String> {
    std::env::var(TOKEN_ENV)
        .ok()
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty())
}

pub static REQUESTS_TOTAL: AtomicU64 = AtomicU64::new(0);
pub static REQUESTS_IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
pub static REQUEST_DURATION_MS_TOTAL: AtomicU64 = AtomicU64::new(0);
pub static RESPONSES_2XX: AtomicU64 = AtomicU64::new(0);
pub static RESPONSES_3XX: AtomicU64 = AtomicU64::new(0);
pub static RESPONSES_4XX: AtomicU64 = AtomicU64::new(0);
pub static RESPONSES_5XX: AtomicU64 = AtomicU64::new(0);

pub fn record(status: u16, elapsed_ms: u64) {
    REQUESTS_TOTAL.fetch_add(1, Ordering::Relaxed);
    REQUEST_DURATION_MS_TOTAL.fetch_add(elapsed_ms, Ordering::Relaxed);
    match status {
        200..=299 => RESPONSES_2XX.fetch_add(1, Ordering::Relaxed),
        300..=399 => RESPONSES_3XX.fetch_add(1, Ordering::Relaxed),
        400..=499 => RESPONSES_4XX.fetch_add(1, Ordering::Relaxed),
        _ => RESPONSES_5XX.fetch_add(1, Ordering::Relaxed),
    };
}

pub fn render() -> String {
    let requests = REQUESTS_TOTAL.load(Ordering::Relaxed);
    let duration = REQUEST_DURATION_MS_TOTAL.load(Ordering::Relaxed);
    let accounting_dropped = store::db::accounting_dropped_total();
    format!(
        "# HELP raprouter_requests_total Total HTTP requests served.\n\
         # TYPE raprouter_requests_total counter\n\
         raprouter_requests_total {requests}\n\
         # HELP raprouter_requests_in_flight HTTP requests currently being served.\n\
         # TYPE raprouter_requests_in_flight gauge\n\
         raprouter_requests_in_flight {}\n\
         # HELP raprouter_request_duration_seconds_sum Cumulative request duration.\n\
         # TYPE raprouter_request_duration_seconds_sum counter\n\
         raprouter_request_duration_seconds_sum {:.3}\n\
         # HELP raprouter_responses_total Responses by status class.\n\
         # TYPE raprouter_responses_total counter\n\
         raprouter_responses_total{{class=\"2xx\"}} {}\n\
         raprouter_responses_total{{class=\"3xx\"}} {}\n\
         raprouter_responses_total{{class=\"4xx\"}} {}\n\
         raprouter_responses_total{{class=\"5xx\"}} {}\n\
         # HELP accounting_dropped_total Usage rows dropped because the accounting channel was full.\n\
         # TYPE accounting_dropped_total counter\n\
         accounting_dropped_total {accounting_dropped}\n",
        REQUESTS_IN_FLIGHT.load(Ordering::Relaxed),
        duration as f64 / 1000.0,
        RESPONSES_2XX.load(Ordering::Relaxed),
        RESPONSES_3XX.load(Ordering::Relaxed),
        RESPONSES_4XX.load(Ordering::Relaxed),
        RESPONSES_5XX.load(Ordering::Relaxed),
    )
}
