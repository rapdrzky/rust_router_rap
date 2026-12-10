//! Server auto-sizing.
//!
//! Detects the memory and CPU envelope this process actually runs in (cgroup
//! limit when containerised, host total as a fallback, cgroup CPU quota or
//! affinity for cores) once at startup and derives the defaults that keep
//! Rap Router inside it: worker threads, SQLite pool size and page cache,
//! response-cache budget, backup generations and usage retention.
//!
//! Every derived value is only a *default*: `RAPROUTER_*` env vars, then values
//! stored from the dashboard, always win. `RAPROUTER_PROFILE=tiny|small|medium|
//! large` forces a tier when detection guesses wrong.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Tiny,
    Small,
    Medium,
    Large,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Tiny => "tiny",
            Tier::Small => "small",
            Tier::Medium => "medium",
            Tier::Large => "large",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "tiny" => Some(Tier::Tiny),
            "small" => Some(Tier::Small),
            "medium" => Some(Tier::Medium),
            "large" => Some(Tier::Large),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Profile {
    pub tier: Tier,
    pub mem_mb: u64,
    pub cpus: usize,
    pub tokio_workers: usize,
    pub tokio_blocking_threads: usize,
    pub db_pool_max: u32,
    pub db_pool_min: u32,
    pub db_cache_mb: u32,
    pub db_mmap_mb: u32,
    pub cache_max_mb: i64,
    pub cache_key_max_mb: i64,
    pub backup_keep: i64,
    pub backup_interval_hours: i64,
    pub usage_retention_days: i64,
}

/// Smallest tier the memory or the core count allows; either constraint wins.
pub fn tier_for(mem_mb: u64, cpus: usize) -> Tier {
    let by_mem = if mem_mb <= 1536 {
        Tier::Tiny
    } else if mem_mb <= 3072 {
        Tier::Small
    } else if mem_mb <= 6144 {
        Tier::Medium
    } else {
        Tier::Large
    };
    let by_cpu = if cpus <= 1 {
        Tier::Tiny
    } else if cpus <= 2 {
        Tier::Small
    } else if cpus <= 4 {
        Tier::Medium
    } else {
        Tier::Large
    };
    by_mem.min(by_cpu)
}

pub fn profile_for(tier: Tier, mem_mb: u64, cpus: usize) -> Profile {
    // (worker cap, blocking threads, pool max, pool min, SQLite page cache MiB,
    //  mmap MiB, response-cache MiB, per-key cache MiB, backup keep,
    //  backup interval hours, usage retention days)
    let (
        worker_cap,
        blocking,
        pool_max,
        pool_min,
        cache_mb,
        mmap_mb,
        cache_max_mb,
        key_max_mb,
        backup_keep,
        backup_interval_hours,
        usage_retention_days,
    ) = match tier {
        Tier::Tiny => (2, 8, 2, 1, 8, 32, 128, 8, 2, 12, 30),
        Tier::Small => (2, 16, 4, 2, 16, 64, 256, 16, 3, 12, 45),
        Tier::Medium => (4, 32, 8, 4, 32, 128, 512, 32, 4, 6, 60),
        Tier::Large => (usize::MAX, 64, 16, 4, 64, 256, 1024, 64, 6, 6, 90),
    };
    Profile {
        tier,
        mem_mb,
        cpus,
        tokio_workers: cpus.min(worker_cap).max(1),
        tokio_blocking_threads: blocking,
        db_pool_max: pool_max,
        db_pool_min: pool_min,
        db_cache_mb: cache_mb,
        db_mmap_mb: mmap_mb,
        cache_max_mb,
        cache_key_max_mb: key_max_mb,
        backup_keep,
        backup_interval_hours,
        usage_retention_days,
    }
}

/// One parsed `/proc/self/cgroup` line: controller list and cgroup path.
fn parse_self_cgroup(raw: &str) -> Vec<(String, String)> {
    raw.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, ':');
            let _id = parts.next()?;
            let controllers = parts.next()?.to_string();
            let path = parts.next()?.to_string();
            Some((controllers, path))
        })
        .collect()
}

fn self_cgroup() -> Vec<(String, String)> {
    std::fs::read_to_string("/proc/self/cgroup")
        .map(|raw| parse_self_cgroup(&raw))
        .unwrap_or_default()
}

fn cgroup_v2_path() -> Option<String> {
    self_cgroup()
        .into_iter()
        .find_map(|(controllers, path)| controllers.is_empty().then_some(path))
}

fn cgroup_v1_path(controller: &str) -> Option<String> {
    self_cgroup().into_iter().find_map(|(controllers, path)| {
        controllers
            .split(',')
            .any(|c| c == controller)
            .then_some(path)
    })
}

fn cgroup_dir(root: &str, path: &str) -> PathBuf {
    Path::new(root).join(path.trim_start_matches('/'))
}

fn read_limit_mb(path: &Path) -> Option<u64> {
    let bytes = std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    (64 * 1024 * 1024..(1u64 << 60))
        .contains(&bytes)
        .then_some(bytes / (1024 * 1024))
}

fn cgroup_mem_mb() -> Option<u64> {
    // The limit lives on this process's own cgroup, not the hierarchy root:
    // read /proc/self/cgroup first, then fall back to the root files that a
    // cgroup namespace makes answer for the container itself.
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(path) = cgroup_v2_path() {
        candidates.push(cgroup_dir("/sys/fs/cgroup", &path).join("memory.max"));
    }
    if let Some(path) = cgroup_v1_path("memory") {
        candidates.push(cgroup_dir("/sys/fs/cgroup/memory", &path).join("memory.limit_in_bytes"));
    }
    candidates.push(PathBuf::from("/sys/fs/cgroup/memory.max"));
    candidates.push(PathBuf::from("/sys/fs/cgroup/memory/memory.limit_in_bytes"));
    candidates.iter().find_map(|path| read_limit_mb(path))
}

fn host_mem_mb() -> Option<u64> {
    let raw = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = raw.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kb = line.split_whitespace().nth(1)?.parse::<u64>().ok()?;
    (kb > 0).then_some(kb / 1024)
}

/// `cpu.max` is "<quota> <period>", quota often "max" for no limit.
fn parse_cpu_max(raw: &str) -> Option<usize> {
    let mut parts = raw.split_whitespace();
    let quota = parts.next()?.parse::<u64>().ok()?;
    let period = parts.next()?.parse::<u64>().ok()?;
    (quota > 0 && period > 0).then_some(quota.div_ceil(period) as usize)
}

fn parse_cfs_quota(quota: &str, period: &str) -> Option<usize> {
    let quota = quota.trim().parse::<i64>().ok()?;
    let period = period.trim().parse::<i64>().ok()?;
    (quota > 0 && period > 0).then_some(((quota + period - 1) / period) as usize)
}

fn cgroup_cpus() -> Option<usize> {
    let mut v2: Vec<PathBuf> = Vec::new();
    if let Some(path) = cgroup_v2_path() {
        v2.push(cgroup_dir("/sys/fs/cgroup", &path).join("cpu.max"));
    }
    v2.push(PathBuf::from("/sys/fs/cgroup/cpu.max"));
    for path in v2 {
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Some(cpus) = parse_cpu_max(&raw)
        {
            return Some(cpus);
        }
    }
    let v1_path = cgroup_v1_path("cpu");
    for root in ["/sys/fs/cgroup/cpu", "/sys/fs/cgroup/cpu,cpuacct"] {
        let base = match &v1_path {
            Some(path) => cgroup_dir(root, path),
            None => PathBuf::from(root),
        };
        let Ok(quota) = std::fs::read_to_string(base.join("cpu.cfs_quota_us")) else {
            continue;
        };
        let Ok(period) = std::fs::read_to_string(base.join("cpu.cfs_period_us")) else {
            continue;
        };
        if let Some(cpus) = parse_cfs_quota(&quota, &period) {
            return Some(cpus);
        }
    }
    None
}

fn detected_cpus() -> usize {
    let affinity = num_cpus::get().max(1);
    cgroup_cpus()
        .map(|quota| quota.min(affinity))
        .unwrap_or(affinity)
        .max(1)
}

pub fn detect() -> Profile {
    let mem_mb = match (cgroup_mem_mb(), host_mem_mb()) {
        (Some(limit), Some(host)) => limit.min(host),
        (Some(limit), None) => limit,
        (None, Some(host)) => host,
        (None, None) => 4096,
    };
    let cpus = detected_cpus();
    let tier = std::env::var("RAPROUTER_PROFILE")
        .ok()
        .and_then(|raw| Tier::parse(&raw))
        .unwrap_or_else(|| tier_for(mem_mb, cpus));
    profile_for(tier, mem_mb, cpus)
}

static PROFILE: LazyLock<Profile> = LazyLock::new(detect);

pub fn get() -> &'static Profile {
    &PROFILE
}

pub fn summary(profile: &Profile) -> String {
    format!(
        "auto-sizing: tier={} ram={}MiB cpus={} workers={} db_pool={}..{} page_cache={}MiB \
         mmap={}MiB cache={}MiB cache_key={}MiB backups={}x/{}h usage_retention={}d",
        profile.tier.as_str(),
        profile.mem_mb,
        profile.cpus,
        profile.tokio_workers,
        profile.db_pool_min,
        profile.db_pool_max,
        profile.db_cache_mb,
        profile.db_mmap_mb,
        profile.cache_max_mb,
        profile.cache_key_max_mb,
        profile.backup_keep,
        profile.backup_interval_hours,
        profile.usage_retention_days,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_gig_one_core_is_tiny() {
        let profile = profile_for(tier_for(1024, 1), 1024, 1);
        assert_eq!(profile.tier, Tier::Tiny);
        assert_eq!(profile.tokio_workers, 1);
        assert_eq!(profile.db_pool_max, 2);
        assert_eq!(profile.db_pool_min, 1);
        assert_eq!(profile.db_cache_mb, 8);
        assert_eq!(profile.cache_max_mb, 128);
        assert_eq!(profile.backup_keep, 2);
        assert_eq!(profile.usage_retention_days, 30);
    }

    #[test]
    fn two_gig_two_core_is_small() {
        let profile = profile_for(tier_for(2048, 2), 2048, 2);
        assert_eq!(profile.tier, Tier::Small);
        assert_eq!(profile.tokio_workers, 2);
        assert_eq!(profile.db_pool_max, 4);
        assert_eq!(profile.db_cache_mb, 16);
        assert_eq!(profile.cache_max_mb, 256);
    }

    #[test]
    fn big_ram_small_core_count_still_limits_workers() {
        let profile = profile_for(tier_for(65536, 1), 65536, 1);
        assert_eq!(profile.tier, Tier::Tiny, "a single core caps the tier");
        assert_eq!(profile.tokio_workers, 1);
    }

    #[test]
    fn eight_core_eight_gig_is_large() {
        let profile = profile_for(tier_for(8192, 8), 8192, 8);
        assert_eq!(profile.tier, Tier::Large);
        assert_eq!(profile.tokio_workers, 8);
        assert_eq!(profile.db_pool_max, 16);
        assert_eq!(profile.cache_max_mb, 1024);
    }

    #[test]
    fn tier_names_parse() {
        assert_eq!(Tier::parse("Tiny"), Some(Tier::Tiny));
        assert_eq!(Tier::parse(" small "), Some(Tier::Small));
        assert_eq!(Tier::parse("huge"), None);
    }

    #[test]
    fn self_cgroup_lines_parse() {
        let entries = parse_self_cgroup("0::/rrsmoke\n4:memory:/docker/abc\n5:cpu,cpuacct:/svc\n");
        assert_eq!(entries[0], (String::new(), "/rrsmoke".to_string()));
        assert_eq!(
            entries[1],
            ("memory".to_string(), "/docker/abc".to_string())
        );
        assert_eq!(entries[2], ("cpu,cpuacct".to_string(), "/svc".to_string()));
    }

    #[test]
    fn cpu_limits_parse() {
        assert_eq!(parse_cpu_max("200000 100000\n"), Some(2));
        assert_eq!(
            parse_cpu_max("150000 100000"),
            Some(2),
            "partial core rounds up"
        );
        assert_eq!(
            parse_cpu_max("max 100000"),
            None,
            "unlimited means no quota"
        );
        assert_eq!(parse_cfs_quota("250000", "100000"), Some(3));
        assert_eq!(parse_cfs_quota("-1", "100000"), None);
    }

    #[test]
    fn detect_yields_usable_numbers() {
        let profile = detect();
        assert!(profile.mem_mb > 0);
        assert!(profile.cpus >= 1);
        assert!(profile.tokio_workers >= 1 && profile.tokio_workers <= profile.cpus);
        assert!(profile.db_pool_min >= 1 && profile.db_pool_max >= profile.db_pool_min);
        assert!(!summary(&profile).is_empty());
    }
}
