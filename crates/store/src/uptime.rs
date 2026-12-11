//! Server uptime: one row per gateway process run.
//!
//! A run opens when the gateway finishes booting and closes on a graceful
//! shutdown. A run that was killed instead stays open until the next boot
//! closes it at its last heartbeat, so a crash still shows up as downtime.

use engine::domain::time::now_wib;
use serde::Serialize;
use sqlx::SqlitePool;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UptimeRun {
    pub id: String,
    pub started_at: String,
    /// Last heartbeat, or the end time of a cleanly stopped run.
    pub last_seen_at: String,
    pub stopped_at: Option<String>,
}

/// How long after its last heartbeat a run may still be treated as alive.
pub const STALE_AFTER_SECS: i64 = 120;

#[derive(Debug, Clone, PartialEq)]
pub struct UptimeSample {
    /// `up` for a live run, `down` for a gap between runs, `unknown` before
    /// the first recorded run.
    pub state: &'static str,
    pub from: String,
    pub to: String,
}

/// One WIB calendar day of uptime, in seconds. The three parts add up to the
/// elapsed part of the day.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UptimeDay {
    pub day: String,
    pub up_secs: i64,
    pub down_secs: i64,
    pub unknown_secs: i64,
}

/// One WIB clock hour of uptime, in seconds. The current hour holds only the
/// part that has already elapsed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UptimeHour {
    pub hour: String,
    pub up_secs: i64,
    pub down_secs: i64,
    pub unknown_secs: i64,
}

/// One contiguous downtime gap between runs, ready to be listed on the page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UptimeIncident {
    pub from: String,
    pub to: String,
    pub secs: i64,
}

/// Opens a new run and closes whatever was left open. The timestamps are
/// wall-clock because they have to survive restarts; `Instant` cannot.
pub async fn begin_run(pool: &SqlitePool, id: &str) -> Result<(), sqlx::Error> {
    let now = now_wib();
    let mut tx = crate::db::begin_write(pool).await?;
    sqlx::query("UPDATE server_runs SET stopped_at = last_seen_at WHERE stopped_at IS NULL")
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO server_runs (id, started_at, last_seen_at) VALUES (?, ?, ?)")
        .bind(id)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn heartbeat(pool: &SqlitePool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE server_runs SET last_seen_at = ? WHERE id = ? AND stopped_at IS NULL")
        .bind(now_wib())
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn end_run(pool: &SqlitePool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE server_runs SET last_seen_at = ?, stopped_at = ? WHERE id = ? AND stopped_at IS NULL",
    )
    .bind(now_wib())
    .bind(now_wib())
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// `now_wib` and the stored timestamps are WIB wall-clock text, so they are
/// compared as the same clock instead of being shifted into UTC on one side.
fn epoch(ts: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(ts, "%Y-%m-%d %H:%M:%S")
        .map(|t| t.and_utc().timestamp())
        .unwrap_or(0)
}

fn fmt(epoch_secs: i64) -> String {
    chrono::DateTime::from_timestamp(epoch_secs, 0)
        .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

/// Splits the last `days` days into up and down spans. Time before the first
/// run is `unknown`, not downtime.
pub fn collapse(runs: &[UptimeRun], now_wib: &str, days: i64) -> Vec<UptimeSample> {
    let now = epoch(now_wib);
    let start = now - days * 86_400;
    let mut out: Vec<UptimeSample> = Vec::new();
    let mut cursor = start;
    let mut seen_up = false;
    for run in runs {
        // An open run is this process, alive until `now` while its heartbeat
        // is fresh; an abandoned open row ends at its last heartbeat.
        let end: String = match run.stopped_at.as_deref() {
            Some(s) => s.to_string(),
            None if epoch(&run.last_seen_at) + STALE_AFTER_SECS >= now => now_wib.to_string(),
            None => run.last_seen_at.clone(),
        };
        let from = epoch(&run.started_at).max(start);
        let to = epoch(&end).min(now);
        if from >= to {
            continue;
        }
        if from > cursor {
            out.push(UptimeSample {
                state: if seen_up { "down" } else { "unknown" },
                from: fmt(cursor),
                to: fmt(from),
            });
        }
        out.push(UptimeSample {
            state: "up",
            from: fmt(from),
            to: fmt(to),
        });
        cursor = to;
        seen_up = true;
    }
    if cursor < now {
        out.push(UptimeSample {
            state: if seen_up { "down" } else { "unknown" },
            from: fmt(cursor),
            to: fmt(now),
        });
    }
    out
}

/// Sums each span's overlap with `[start, end)` into up/down/unknown seconds.
fn bucket_totals(spans: &[UptimeSample], start: i64, end: i64) -> (i64, i64, i64) {
    let (mut up, mut down, mut unknown) = (0, 0, 0);
    for span in spans {
        let from = epoch(&span.from).max(start);
        let to = epoch(&span.to).min(end);
        if to <= from {
            continue;
        }
        match span.state {
            "up" => up += to - from,
            "down" => down += to - from,
            _ => unknown += to - from,
        }
    }
    (up, down, unknown)
}

/// Splits the collapsed spans into the last `days` WIB calendar days. Today
/// contributes only the part that has already elapsed.
pub fn day_buckets(spans: &[UptimeSample], now_wib: &str, days: i64) -> Vec<UptimeDay> {
    let now = epoch(now_wib);
    let today_start = now - now.rem_euclid(86_400);
    let mut out = Vec::with_capacity(days.max(0) as usize);
    for i in 0..days {
        let day_start = today_start - (days - 1 - i) * 86_400;
        let day_end = (day_start + 86_400).min(now);
        let (up, down, unknown) = bucket_totals(spans, day_start, day_end);
        out.push(UptimeDay {
            day: fmt(day_start).get(..10).unwrap_or_default().to_string(),
            up_secs: up,
            down_secs: down,
            unknown_secs: unknown,
        });
    }
    out
}

/// Splits the collapsed spans into the last `hours` WIB clock hours. The
/// current hour contributes only the part that has already elapsed.
pub fn hour_buckets(spans: &[UptimeSample], now_wib: &str, hours: i64) -> Vec<UptimeHour> {
    let now = epoch(now_wib);
    let current_hour = now - now.rem_euclid(3_600);
    let mut out = Vec::with_capacity(hours.max(0) as usize);
    for i in 0..hours {
        let hour_start = current_hour - (hours - 1 - i) * 3_600;
        let hour_end = (hour_start + 3_600).min(now);
        let (up, down, unknown) = bucket_totals(spans, hour_start, hour_end);
        out.push(UptimeHour {
            hour: format!("{}:00", fmt(hour_start).get(..13).unwrap_or_default()),
            up_secs: up,
            down_secs: down,
            unknown_secs: unknown,
        });
    }
    out
}

/// Downtime spans as incidents, newest first, capped at `limit`.
pub fn downtime_incidents(spans: &[UptimeSample], limit: usize) -> Vec<UptimeIncident> {
    let mut out: Vec<UptimeIncident> = spans
        .iter()
        .filter(|span| span.state == "down")
        .filter_map(|span| {
            let secs = epoch(&span.to) - epoch(&span.from);
            (secs > 0).then(|| UptimeIncident {
                from: span.from.clone(),
                to: span.to.clone(),
                secs,
            })
        })
        .collect();
    out.reverse();
    out.truncate(limit);
    out
}

/// Runs that overlap the last `days` days, oldest first. A run still open
/// is counted alive up to `now`, which is the caller's live heartbeat.
pub async fn runs_since(pool: &SqlitePool, days: i64) -> Result<Vec<UptimeRun>, sqlx::Error> {
    sqlx::query_as::<_, UptimeRun>(
        "SELECT id, started_at, last_seen_at, stopped_at FROM server_runs \
         WHERE stopped_at IS NULL OR stopped_at >= datetime('now', '+7 hours', ?) \
         ORDER BY started_at",
    )
    .bind(format!("-{days} days"))
    .fetch_all(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(started: &str, stopped: Option<&str>) -> UptimeRun {
        UptimeRun {
            id: started.into(),
            started_at: started.into(),
            last_seen_at: stopped.unwrap_or(started).into(),
            stopped_at: stopped.map(str::to_string),
        }
    }

    #[test]
    fn collapse_marks_gap_between_runs_as_down_and_history_before_first_run_as_unknown() {
        let runs = vec![
            run("2026-12-09 10:00:00", Some("2026-12-09 10:10:00")),
            run("2026-12-09 10:20:00", Some("2026-12-09 10:40:00")),
        ];
        let out = collapse(&runs, "2026-12-09 11:00:00", 1);
        let shape: Vec<(&str, &str, &str)> = out
            .iter()
            .map(|s| (s.state, s.from.as_str(), s.to.as_str()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("unknown", "2026-12-08 11:00:00", "2026-12-09 10:00:00"),
                ("up", "2026-12-09 10:00:00", "2026-12-09 10:10:00"),
                ("down", "2026-12-09 10:10:00", "2026-12-09 10:20:00"),
                ("up", "2026-12-09 10:20:00", "2026-12-09 10:40:00"),
                ("down", "2026-12-09 10:40:00", "2026-12-09 11:00:00"),
            ]
        );
    }

    #[test]
    fn collapse_counts_the_live_run_as_up_until_now() {
        let runs = vec![UptimeRun {
            id: "live".into(),
            started_at: "2026-12-09 10:00:00".into(),
            last_seen_at: "2026-12-09 10:59:00".into(),
            stopped_at: None,
        }];
        let out = collapse(&runs, "2026-12-09 11:00:00", 1);
        let shape: Vec<(&str, &str, &str)> = out
            .iter()
            .map(|s| (s.state, s.from.as_str(), s.to.as_str()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("unknown", "2026-12-08 11:00:00", "2026-12-09 10:00:00"),
                ("up", "2026-12-09 10:00:00", "2026-12-09 11:00:00"),
            ]
        );
    }

    #[test]
    fn collapse_ends_an_abandoned_open_run_at_its_last_heartbeat() {
        let runs = vec![UptimeRun {
            id: "dead".into(),
            started_at: "2026-12-09 10:00:00".into(),
            last_seen_at: "2026-12-09 10:30:00".into(),
            stopped_at: None,
        }];
        let out = collapse(&runs, "2026-12-09 11:00:00", 1);
        let shape: Vec<(&str, &str, &str)> = out
            .iter()
            .map(|s| (s.state, s.from.as_str(), s.to.as_str()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("unknown", "2026-12-08 11:00:00", "2026-12-09 10:00:00"),
                ("up", "2026-12-09 10:00:00", "2026-12-09 10:30:00"),
                ("down", "2026-12-09 10:30:00", "2026-12-09 11:00:00"),
            ]
        );
    }

    #[test]
    fn day_buckets_split_spans_at_midnight_and_leave_unknown_before_the_first_run() {
        let runs = vec![
            run("2026-12-09 23:00:00", Some("2026-12-10 01:00:00")),
            run("2026-12-10 03:00:00", Some("2026-12-10 04:00:00")),
        ];
        let spans = collapse(&runs, "2026-12-10 05:00:00", 2);
        let days = day_buckets(&spans, "2026-12-10 05:00:00", 2);
        assert_eq!(
            days,
            vec![
                UptimeDay {
                    day: "2026-12-09".into(),
                    up_secs: 3_600,
                    down_secs: 0,
                    unknown_secs: 82_800,
                },
                UptimeDay {
                    day: "2026-12-10".into(),
                    up_secs: 7_200,
                    down_secs: 10_800,
                    unknown_secs: 0,
                },
            ]
        );
    }

    #[test]
    fn hour_buckets_split_spans_at_the_hour_and_leave_unknown_before_the_first_run() {
        let runs = vec![run("2026-12-10 03:30:00", Some("2026-12-10 05:15:00"))];
        let spans = collapse(&runs, "2026-12-10 06:20:00", 1);
        let hours = hour_buckets(&spans, "2026-12-10 06:20:00", 4);
        assert_eq!(
            hours,
            vec![
                UptimeHour {
                    hour: "2026-12-10 03:00".into(),
                    up_secs: 1_800,
                    down_secs: 0,
                    unknown_secs: 1_800,
                },
                UptimeHour {
                    hour: "2026-12-10 04:00".into(),
                    up_secs: 3_600,
                    down_secs: 0,
                    unknown_secs: 0,
                },
                UptimeHour {
                    hour: "2026-12-10 05:00".into(),
                    up_secs: 900,
                    down_secs: 2_700,
                    unknown_secs: 0,
                },
                UptimeHour {
                    hour: "2026-12-10 06:00".into(),
                    up_secs: 0,
                    down_secs: 1_200,
                    unknown_secs: 0,
                },
            ]
        );
    }

    #[test]
    fn downtime_incidents_list_the_newest_gaps_first() {
        let runs = vec![
            run("2026-12-09 10:00:00", Some("2026-12-09 10:10:00")),
            run("2026-12-09 10:20:00", Some("2026-12-09 10:40:00")),
        ];
        let spans = collapse(&runs, "2026-12-09 11:00:00", 1);
        let incidents = downtime_incidents(&spans, 5);
        assert_eq!(
            incidents,
            vec![
                UptimeIncident {
                    from: "2026-12-09 10:40:00".into(),
                    to: "2026-12-09 11:00:00".into(),
                    secs: 1_200,
                },
                UptimeIncident {
                    from: "2026-12-09 10:10:00".into(),
                    to: "2026-12-09 10:20:00".into(),
                    secs: 600,
                },
            ]
        );
        assert_eq!(downtime_incidents(&spans, 1).len(), 1);
    }

    #[tokio::test]
    async fn begin_run_closes_the_previous_run_and_end_run_closes_the_current_one() {
        let pool = crate::db::init_db(&temp_db_path("uptime")).await.unwrap();
        begin_run(&pool, "a").await.unwrap();
        begin_run(&pool, "b").await.unwrap();
        let rows = runs_since(&pool, 30).await.unwrap();
        let open: Vec<&str> = rows
            .iter()
            .filter(|r| r.stopped_at.is_none())
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(
            open,
            vec!["b"],
            "the run left open by a killed process is closed at boot"
        );
        end_run(&pool, "b").await.unwrap();
        assert!(
            runs_since(&pool, 30)
                .await
                .unwrap()
                .iter()
                .all(|r| r.stopped_at.is_some())
        );
    }

    fn temp_db_path(tag: &str) -> String {
        let dir = std::env::temp_dir().join(format!(
            "raprouter-uptime-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("test.db").to_string_lossy().to_string()
    }
}
