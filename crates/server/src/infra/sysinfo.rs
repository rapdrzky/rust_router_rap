//! Live CPU and RAM readings for the public status page.
//!
//! Linux-only: the numbers come from `/proc`, sampled every few seconds so a
//! request never pays for two CPU reads. Elsewhere the snapshot stays empty
//! and the status page simply omits the resource tiles.

use std::sync::{LazyLock, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Copy)]
pub struct Resources {
    pub cpu_percent: f64,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub cpu_cores: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuTimes {
    pub total: u64,
    pub idle: u64,
}

static LATEST: LazyLock<Mutex<Option<Resources>>> = LazyLock::new(|| Mutex::new(None));

pub fn snapshot() -> Option<Resources> {
    LATEST.lock().ok().and_then(|slot| *slot)
}

fn store(resources: Resources) {
    if let Ok(mut slot) = LATEST.lock() {
        *slot = Some(resources);
    }
}

/// Samples `/proc/stat` and `/proc/meminfo` while the process runs. CPU is a
/// delta between two samples, so the first reading only becomes available
/// after one interval.
pub fn spawn_sampler() {
    #[cfg(target_os = "linux")]
    tokio::spawn(async move {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(0);
        let interval = Duration::from_secs(5);
        let mut prev = read_cpu();
        loop {
            tokio::time::sleep(interval).await;
            let current = read_cpu();
            if let (Some(before), Some(after), Some((used, total))) = (prev, current, read_memory())
            {
                store(Resources {
                    cpu_percent: cpu_percent(before, after),
                    mem_used_bytes: used,
                    mem_total_bytes: total,
                    cpu_cores: cores,
                });
            }
            prev = current;
        }
    });
}

/// `user nice system idle iowait irq softirq steal`; guest time is already
/// counted inside user/nice, so it is left out to avoid double counting.
pub fn parse_cpu(stat: &str) -> Option<CpuTimes> {
    let line = stat.lines().find(|line| line.starts_with("cpu "))?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .filter_map(|value| value.parse().ok())
        .collect();
    if fields.len() < 8 {
        return None;
    }
    let idle = fields[3] + fields[4];
    Some(CpuTimes {
        total: fields.iter().sum(),
        idle,
    })
}

pub fn cpu_percent(prev: CpuTimes, current: CpuTimes) -> f64 {
    let total = current.total.saturating_sub(prev.total) as f64;
    if total <= 0.0 {
        return 0.0;
    }
    let idle = current.idle.saturating_sub(prev.idle) as f64;
    ((1.0 - idle / total) * 1000.0).round().clamp(0.0, 1000.0) / 10.0
}

/// Returns `(used_bytes, total_bytes)`. `MemAvailable` already accounts for
/// reclaimable cache, so used = total - available.
pub fn parse_meminfo(meminfo: &str) -> Option<(u64, u64)> {
    let field = |name: &str| -> Option<u64> {
        meminfo
            .lines()
            .find(|line| line.starts_with(name))
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|kb| kb.parse::<u64>().ok())
    };
    let total = field("MemTotal:").map(|kb| kb * 1024)?;
    let available = field("MemAvailable:").map(|kb| kb * 1024)?;
    Some((total.saturating_sub(available), total))
}

#[cfg(target_os = "linux")]
fn read_cpu() -> Option<CpuTimes> {
    parse_cpu(&std::fs::read_to_string("/proc/stat").ok()?)
}

#[cfg(target_os = "linux")]
fn read_memory() -> Option<(u64, u64)> {
    parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cpu_skips_guest_time_and_sums_the_first_eight_fields() {
        let stat = "cpu  10 20 30 40 50 60 70 80 90 100\ncpu0 1 2 3 4 5 6 7 8 9 10\n";
        let times = parse_cpu(stat).unwrap();
        assert_eq!(times.total, 10 + 20 + 30 + 40 + 50 + 60 + 70 + 80);
        assert_eq!(times.idle, 40 + 50);
    }

    #[test]
    fn cpu_percent_ignores_idle_jiffies() {
        let prev = CpuTimes {
            total: 100,
            idle: 80,
        };
        let current = CpuTimes {
            total: 300,
            idle: 230,
        };
        // 200 jiffies passed, 150 of them idle: 25% busy.
        assert_eq!(cpu_percent(prev, current), 25.0);
        assert_eq!(cpu_percent(current, current), 0.0);
    }

    #[test]
    fn parse_meminfo_reports_used_as_total_minus_available() {
        let info = "MemTotal:       16296688 kB\nMemFree:          900000 kB\nMemAvailable:    8369504 kB\n";
        let (used, total) = parse_meminfo(info).unwrap();
        assert_eq!(total, 16_296_688 * 1024);
        assert_eq!(used, (16_296_688 - 8_369_504) * 1024);
    }
}
