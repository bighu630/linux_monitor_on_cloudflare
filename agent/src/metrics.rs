use serde::Serialize;
#[cfg(target_os = "linux")]
use std::collections::HashSet;
use std::ffi::CString;
use std::fs;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::config::{Config, AGENT_VERSION};
use crate::procs::{ProcessCollector, ProcessMetric};

#[derive(Debug, Clone, Serialize)]
pub struct HostInfo {
    pub id: String,
    pub name: String,
    pub os: String,
    pub kernel: String,
    pub arch: String,
    pub cpu_cores: u32,
    pub mem_total_bytes: u64,
    pub agent_version: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskMetric {
    pub mount: String,
    pub fs_type: String,
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub percent: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MetricsSnapshot {
    pub ts: i64,
    pub cpu_percent: f64,
    pub load_1: f64,
    pub load_5: f64,
    pub load_15: f64,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub disk_used_bytes: u64,
    pub disk_total_bytes: u64,
    pub disks: Vec<DiskMetric>,
    pub net_rx_bps: f64,
    pub net_tx_bps: f64,
    pub net_rx_total: u64,
    pub net_tx_total: u64,
    pub uptime_secs: u64,
    pub procs_running: u32,
    pub procs_total: u32,
    pub top_cpu: Vec<ProcessMetric>,
    pub top_mem: Vec<ProcessMetric>,
}

#[derive(Debug, Clone, Copy)]
struct CpuSample {
    total: u64,
    idle: u64,
}

#[derive(Debug, Clone, Copy)]
struct NetSample {
    rx_bytes: u64,
    tx_bytes: u64,
    at: Instant,
}

pub struct MetricsCollector {
    prev_cpu: Option<CpuSample>,
    prev_net: Option<NetSample>,
    proc_collector: ProcessCollector,
    cpu_cores: u32,
}

impl MetricsCollector {
    pub fn new() -> Self {
        let prev_cpu = read_cpu_sample();
        let prev_net = read_net_totals().map(|(rx, tx)| NetSample {
            rx_bytes: rx,
            tx_bytes: tx,
            at: Instant::now(),
        });
        let proc_collector = ProcessCollector::new(prev_cpu.map(|c| c.total));
        let cpu_cores = detect_cpu_cores();
        Self {
            prev_cpu,
            prev_net,
            proc_collector,
            cpu_cores,
        }
    }

    pub fn host_info(&self, cfg: &Config) -> HostInfo {
        let cpu_cores = self.cpu_cores;
        let mem = read_memory_info();
        HostInfo {
            id: cfg.host_id.clone(),
            name: cfg.host_name.clone(),
            os: detect_os(),
            kernel: detect_kernel(),
            arch: std::env::consts::ARCH.to_string(),
            cpu_cores,
            mem_total_bytes: mem.mem_total,
            agent_version: AGENT_VERSION.to_string(),
            tags: cfg.tags.clone(),
        }
    }

    pub fn collect(&mut self) -> MetricsSnapshot {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let curr_cpu = read_cpu_sample();
        let cpu_percent = match curr_cpu {
            Some(curr) => {
                let pct = match self.prev_cpu {
                    Some(prev) => compute_cpu_percent(prev, curr),
                    None => 0.0,
                };
                self.prev_cpu = Some(curr);
                pct
            }
            None => 0.0,
        };

        let (load_1, load_5, load_15, procs_running, procs_total) = read_loadavg();
        let mem = read_memory_info();
        let disks = read_disks();
        let (disk_used_bytes, disk_total_bytes) = summarize_disks(&disks);

        let (net_rx_bps, net_tx_bps, net_rx_total, net_tx_total) = match read_net_totals() {
            Some((rx, tx)) => {
                let now = Instant::now();
                let (rx_bps, tx_bps) = match self.prev_net {
                    Some(prev) => {
                        let dt = now.duration_since(prev.at).as_secs_f64();
                        if dt > 0.05 {
                            let drx = rx.saturating_sub(prev.rx_bytes) as f64;
                            let dtx = tx.saturating_sub(prev.tx_bytes) as f64;
                            (round1(drx / dt), round1(dtx / dt))
                        } else {
                            (0.0, 0.0)
                        }
                    }
                    None => (0.0, 0.0),
                };
                self.prev_net = Some(NetSample {
                    rx_bytes: rx,
                    tx_bytes: tx,
                    at: now,
                });
                (rx_bps, tx_bps, rx, tx)
            }
            None => (0.0, 0.0, 0, 0),
        };

        let uptime_secs = read_uptime_secs();
        let (top_cpu, top_mem) =
            self.proc_collector
                .collect(curr_cpu.map(|c| c.total), self.cpu_cores, mem.mem_total);

        MetricsSnapshot {
            ts,
            cpu_percent: round2(cpu_percent),
            load_1: round2(load_1),
            load_5: round2(load_5),
            load_15: round2(load_15),
            mem_used_bytes: mem.mem_used,
            mem_total_bytes: mem.mem_total,
            swap_used_bytes: mem.swap_used,
            swap_total_bytes: mem.swap_total,
            disk_used_bytes,
            disk_total_bytes,
            disks,
            net_rx_bps,
            net_tx_bps,
            net_rx_total,
            net_tx_total,
            uptime_secs,
            procs_running,
            procs_total,
            top_cpu,
            top_mem,
        }
    }
}

#[derive(Debug, Default)]
struct MemInfo {
    mem_total: u64,
    mem_used: u64,
    swap_total: u64,
    swap_used: u64,
}

fn compute_cpu_percent(prev: CpuSample, curr: CpuSample) -> f64 {
    let dt = curr.total.saturating_sub(prev.total);
    if dt == 0 {
        return 0.0;
    }
    let di = curr.idle.saturating_sub(prev.idle);
    let busy = dt.saturating_sub(di);
    ((busy as f64) / (dt as f64) * 100.0).clamp(0.0, 100.0)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_stat(content: &str) -> Option<CpuSample> {
    let line = content.lines().find(|l| l.starts_with("cpu "))?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|v| v.parse::<u64>().ok())
        .collect();
    if fields.len() < 4 {
        return None;
    }
    let idle = fields[3].saturating_add(fields.get(4).copied().unwrap_or(0)); // idle + iowait
    let total: u64 = fields.iter().copied().sum();
    Some(CpuSample { total, idle })
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_meminfo(content: &str) -> MemInfo {
    let mut mem_total_kb = 0u64;
    let mut mem_avail_kb: Option<u64> = None;
    let mut mem_free_kb = 0u64;
    let mut buffers_kb = 0u64;
    let mut cached_kb = 0u64;
    let mut swap_total_kb = 0u64;
    let mut swap_free_kb = 0u64;

    for line in content.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let val = rest
            .split_whitespace()
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        match key {
            "MemTotal" => mem_total_kb = val,
            "MemAvailable" => mem_avail_kb = Some(val),
            "MemFree" => mem_free_kb = val,
            "Buffers" => buffers_kb = val,
            "Cached" => cached_kb = val,
            "SwapTotal" => swap_total_kb = val,
            "SwapFree" => swap_free_kb = val,
            _ => {}
        }
    }

    let avail_kb = mem_avail_kb.unwrap_or_else(|| mem_free_kb + buffers_kb + cached_kb);
    let mem_used_kb = mem_total_kb.saturating_sub(avail_kb);
    let swap_used_kb = swap_total_kb.saturating_sub(swap_free_kb);

    MemInfo {
        mem_total: mem_total_kb * 1024,
        mem_used: mem_used_kb * 1024,
        swap_total: swap_total_kb * 1024,
        swap_used: swap_used_kb * 1024,
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_loadavg(content: &str) -> (f64, f64, f64, u32, u32) {
    let parts: Vec<&str> = content.split_whitespace().collect();
    let l1 = parts.first().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let l5 = parts.get(1).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let l15 = parts.get(2).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let (running, total) = parts
        .get(3)
        .and_then(|s| s.split_once('/'))
        .map(|(r, t)| (r.parse().unwrap_or(0), t.parse().unwrap_or(0)))
        .unwrap_or((0, 0));
    (l1, l5, l15, running, total)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_net_dev(content: &str) -> (u64, u64) {
    let mut primary_rx = 0u64;
    let mut primary_tx = 0u64;
    let mut fallback_rx = 0u64;
    let mut fallback_tx = 0u64;
    let mut saw_primary = false;

    for line in content.lines().skip(2) {
        let Some((iface_raw, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface_raw.trim();
        if iface == "lo" {
            continue;
        }
        let cols: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|v| v.parse::<u64>().ok())
            .collect();
        if cols.len() < 9 {
            continue;
        }
        let rx = cols[0];
        let tx = cols[8];
        fallback_rx = fallback_rx.saturating_add(rx);
        fallback_tx = fallback_tx.saturating_add(tx);

        let is_virtual = iface.starts_with("veth")
            || iface.starts_with("docker")
            || iface.starts_with("br-")
            || iface.starts_with("virbr")
            || iface.starts_with("cni")
            || iface.starts_with("flannel");
        if !is_virtual {
            saw_primary = true;
            primary_rx = primary_rx.saturating_add(rx);
            primary_tx = primary_tx.saturating_add(tx);
        }
    }

    if saw_primary {
        (primary_rx, primary_tx)
    } else {
        (fallback_rx, fallback_tx)
    }
}

fn parse_os_release(content: &str) -> Option<String> {
    let mut pretty = None;
    let mut name = None;
    for line in content.lines() {
        if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
            pretty = Some(val.trim().trim_matches('"').to_string());
        } else if let Some(val) = line.strip_prefix("NAME=") {
            name = Some(val.trim().trim_matches('"').to_string());
        }
    }
    pretty.or(name).filter(|s| !s.is_empty())
}

fn statvfs_mount(mount: &str) -> Option<(u64, u64)> {
    let c_path = CString::new(mount).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    let frsize = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    let total = (stat.f_blocks as u64).saturating_mul(frsize);
    let free = (stat.f_bfree as u64).saturating_mul(frsize);
    let used = total.saturating_sub(free);
    Some((used, total))
}

fn summarize_disks(disks: &[DiskMetric]) -> (u64, u64) {
    if disks.is_empty() {
        return (0, 0);
    }
    let used: u64 = disks.iter().map(|d| d.used_bytes).sum();
    let total: u64 = disks.iter().map(|d| d.total_bytes).sum();
    (used, total)
}

#[cfg(target_os = "linux")]
fn read_cpu_sample() -> Option<CpuSample> {
    let content = fs::read_to_string("/proc/stat").ok()?;
    parse_proc_stat(&content)
}

#[cfg(not(target_os = "linux"))]
fn read_cpu_sample() -> Option<CpuSample> {
    None
}

#[cfg(target_os = "linux")]
fn read_memory_info() -> MemInfo {
    fs::read_to_string("/proc/meminfo")
        .map(|c| parse_proc_meminfo(&c))
        .unwrap_or_default()
}

#[cfg(not(target_os = "linux"))]
fn read_memory_info() -> MemInfo {
    MemInfo::default()
}

#[cfg(target_os = "linux")]
fn read_loadavg() -> (f64, f64, f64, u32, u32) {
    fs::read_to_string("/proc/loadavg")
        .map(|c| parse_proc_loadavg(&c))
        .unwrap_or((0.0, 0.0, 0.0, 0, 0))
}

#[cfg(not(target_os = "linux"))]
fn read_loadavg() -> (f64, f64, f64, u32, u32) {
    let mut avg = [0.0f64; 3];
    let n = unsafe { libc::getloadavg(avg.as_mut_ptr(), 3) };
    if n == 3 {
        (avg[0], avg[1], avg[2], 0, 0)
    } else {
        (0.0, 0.0, 0.0, 0, 0)
    }
}

#[cfg(target_os = "linux")]
fn read_net_totals() -> Option<(u64, u64)> {
    let content = fs::read_to_string("/proc/net/dev").ok()?;
    Some(parse_proc_net_dev(&content))
}

#[cfg(not(target_os = "linux"))]
fn read_net_totals() -> Option<(u64, u64)> {
    Some((0, 0))
}

#[cfg(target_os = "linux")]
fn read_uptime_secs() -> u64 {
    fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|c| {
            c.split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok())
        })
        .map(|v| v as u64)
        .unwrap_or(0)
}

#[cfg(not(target_os = "linux"))]
fn read_uptime_secs() -> u64 {
    0
}

#[cfg(target_os = "linux")]
fn read_disks() -> Vec<DiskMetric> {
    const ALLOWED_FS: &[&str] = &[
        "ext4", "ext3", "ext2", "xfs", "btrfs", "zfs", "f2fs", "vfat", "exfat", "ntfs", "fuseblk",
    ];
    let mut out = Vec::new();
    let mut seen_devices = HashSet::new();

    if let Ok(content) = fs::read_to_string("/proc/mounts") {
        for line in content.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 3 {
                continue;
            }
            let device = parts[0];
            let mount = parts[1].replace("\\040", " ");
            let fs_type = parts[2];

            if !ALLOWED_FS.contains(&fs_type) {
                continue;
            }
            if mount.starts_with("/snap")
                || mount.starts_with("/var/lib/docker")
                || mount.starts_with("/var/lib/containerd")
                || mount.starts_with("/run")
            {
                continue;
            }
            if !seen_devices.insert(device.to_string()) {
                continue;
            }
            if let Some((used, total)) = statvfs_mount(&mount) {
                if total == 0 {
                    continue;
                }
                let percent = round2((used as f64) / (total as f64) * 100.0);
                out.push(DiskMetric {
                    mount,
                    fs_type: fs_type.to_string(),
                    used_bytes: used,
                    total_bytes: total,
                    percent,
                });
            }
        }
    }

    // Fallback to root filesystem (e.g., overlayfs inside container)
    if out.is_empty() {
        if let Some((used, total)) = statvfs_mount("/") {
            if total > 0 {
                out.push(DiskMetric {
                    mount: "/".to_string(),
                    fs_type: "root".to_string(),
                    used_bytes: used,
                    total_bytes: total,
                    percent: round2((used as f64) / (total as f64) * 100.0),
                });
            }
        }
    }

    out.sort_by(|a, b| a.mount.cmp(&b.mount));
    out
}

#[cfg(not(target_os = "linux"))]
fn read_disks() -> Vec<DiskMetric> {
    let mut out = Vec::new();
    if let Some((used, total)) = statvfs_mount("/") {
        if total > 0 {
            out.push(DiskMetric {
                mount: "/".to_string(),
                fs_type: std::env::consts::OS.to_string(),
                used_bytes: used,
                total_bytes: total,
                percent: round2((used as f64) / (total as f64) * 100.0),
            });
        }
    }
    out
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_stat_cpu_cores(content: &str) -> Option<u32> {
    let count = content
        .lines()
        .filter(|line| {
            let Some(rest) = line.strip_prefix("cpu") else {
                return false;
            };
            let Some((digits, _)) = rest.split_once(char::is_whitespace) else {
                return false;
            };
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
        })
        .count();
    if count > 0 {
        Some(count as u32)
    } else {
        None
    }
}

fn detect_cpu_cores() -> u32 {
    #[cfg(target_os = "linux")]
    if let Ok(content) = fs::read_to_string("/proc/stat") {
        if let Some(cores) = parse_proc_stat_cpu_cores(&content) {
            return cores;
        }
    }
    let n = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    if n > 0 {
        return n as u32;
    }
    std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1)
}

fn detect_os() -> String {
    if let Ok(content) = fs::read_to_string("/etc/os-release") {
        if let Some(name) = parse_os_release(&content) {
            return name;
        }
    }
    std::env::consts::OS.to_string()
}

fn detect_kernel() -> String {
    if let Ok(rel) = fs::read_to_string("/proc/sys/kernel/osrelease") {
        let trimmed = rel.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let mut uts: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut uts) } == 0 {
        let bytes: Vec<u8> = uts
            .release
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8)
            .collect();
        if let Ok(s) = String::from_utf8(bytes) {
            if !s.is_empty() {
                return s;
            }
        }
    }
    "unknown".to_string()
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_proc_stat_and_cpu() {
        let s1 = parse_proc_stat("cpu  100 0 50 850 0 0 0 0\ncpu0 50 0 25 425 0 0 0 0\n").unwrap();
        let s2 = parse_proc_stat("cpu  130 0 70 900 0 0 0 0\n").unwrap();
        // dt = 100, idle delta = 50 -> 50% busy
        assert!((compute_cpu_percent(s1, s2) - 50.0).abs() < 0.01);
    }

    #[test]
    fn test_parse_proc_meminfo() {
        let raw = "\
MemTotal:       16384000 kB
MemFree:         2000000 kB
MemAvailable:    8192000 kB
SwapTotal:       2097152 kB
SwapFree:        1048576 kB
";
        let m = parse_proc_meminfo(raw);
        assert_eq!(m.mem_total, 16384000 * 1024);
        assert_eq!(m.mem_used, 8192000 * 1024);
        assert_eq!(m.swap_total, 2097152 * 1024);
        assert_eq!(m.swap_used, 1048576 * 1024);
    }

    #[test]
    fn test_parse_proc_loadavg() {
        let (l1, l5, l15, r, t) = parse_proc_loadavg("0.42 0.85 1.12 2/314 12345\n");
        assert!((l1 - 0.42).abs() < 1e-6);
        assert!((l5 - 0.85).abs() < 1e-6);
        assert!((l15 - 1.12).abs() < 1e-6);
        assert_eq!(r, 2);
        assert_eq!(t, 314);
    }

    #[test]
    fn test_parse_proc_net_dev() {
        let raw = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 1000 10 0 0 0 0 0 0 1000 10 0 0 0 0 0 0
  eth0: 5000 50 0 0 0 0 0 0 3000 30 0 0 0 0 0 0
docker0: 9999 99 0 0 0 0 0 0 8888 88 0 0 0 0 0 0
";
        let (rx, tx) = parse_proc_net_dev(raw);
        assert_eq!(rx, 5000);
        assert_eq!(tx, 3000);
    }

    #[test]
    fn test_parse_os_release() {
        let raw = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n";
        assert_eq!(parse_os_release(raw).as_deref(), Some("Ubuntu 24.04.1 LTS"));
    }

    #[test]
    fn test_parse_proc_stat_cpu_cores() {
        let raw = "cpu  100 0 50 850
cpu0 50 0 25 425
cpu1 50 0 25 425
intr 123
";
        assert_eq!(parse_proc_stat_cpu_cores(raw), Some(2));
        assert_eq!(
            parse_proc_stat_cpu_cores(
                "cpu  100 0 50 850
"
            ),
            None
        );
    }
}
