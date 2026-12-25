use serde::Serialize;
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;
#[cfg(not(target_os = "linux"))]
use std::process::Command;

pub const TOP_PROCESS_LIMIT: usize = 50;
const MAX_CMDLINE_CHARS: usize = 140;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProcessMetric {
    pub pid: u32,
    pub name: String,
    pub user: String,
    pub state: String,
    pub cpu_percent: f64,
    pub mem_bytes: u64,
    pub mem_percent: f64,
    pub cmdline: String,
}

#[derive(Debug, Clone)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct RawProcStat {
    pid: u32,
    name: String,
    state: String,
    cpu_ticks: u64,
    starttime: u64,
    rss_pages: u64,
}

pub struct ProcessCollector {
    #[cfg(target_os = "linux")]
    prev_ticks: HashMap<(u32, u64), u64>,
    #[cfg(target_os = "linux")]
    prev_total_cpu: Option<u64>,
    #[cfg(target_os = "linux")]
    page_size: u64,
    #[cfg(target_os = "linux")]
    uid_map: HashMap<u32, String>,
}

impl ProcessCollector {
    #[cfg(target_os = "linux")]
    pub fn new(initial_total_cpu: Option<u64>) -> Self {
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let page_size = if page_size > 0 {
            page_size as u64
        } else {
            4096
        };
        let uid_map = fs::read_to_string("/etc/passwd")
            .map(|c| parse_etc_passwd(&c))
            .unwrap_or_default();

        let mut collector = Self {
            prev_ticks: HashMap::new(),
            prev_total_cpu: initial_total_cpu,
            page_size,
            uid_map,
        };
        // Seed initial per-process CPU ticks so the first report has accurate CPU%.
        collector.seed_initial_ticks();
        collector
    }

    #[cfg(not(target_os = "linux"))]
    pub fn new(_initial_total_cpu: Option<u64>) -> Self {
        Self {}
    }

    #[cfg(target_os = "linux")]
    fn seed_initial_ticks(&mut self) {
        let Ok(entries) = fs::read_dir("/proc") else {
            return;
        };
        for entry in entries.flatten() {
            let fname = entry.file_name();
            let Some(pid_str) = fname.to_str() else {
                continue;
            };
            if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let stat_path = entry.path().join("stat");
            if let Ok(raw) = fs::read_to_string(stat_path) {
                if let Some(p) = parse_pid_stat(&raw) {
                    self.prev_ticks.insert((p.pid, p.starttime), p.cpu_ticks);
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub fn collect(
        &mut self,
        curr_total_cpu: Option<u64>,
        cpu_cores: u32,
        mem_total_bytes: u64,
    ) -> (Vec<ProcessMetric>, Vec<ProcessMetric>) {
        let delta_total = match (self.prev_total_cpu, curr_total_cpu) {
            (Some(prev), Some(curr)) => curr.saturating_sub(prev),
            _ => 0,
        };
        if curr_total_cpu.is_some() {
            self.prev_total_cpu = curr_total_cpu;
        }

        let Ok(entries) = fs::read_dir("/proc") else {
            return (Vec::new(), Vec::new());
        };

        let mut next_ticks = HashMap::with_capacity(self.prev_ticks.len().max(128));
        let mut procs = Vec::with_capacity(256);
        let cores_f = cpu_cores.max(1) as f64;

        for entry in entries.flatten() {
            let fname = entry.file_name();
            let Some(pid_str) = fname.to_str() else {
                continue;
            };
            if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }

            let proc_dir = entry.path();
            let Ok(stat_raw) = fs::read_to_string(proc_dir.join("stat")) else {
                continue;
            };
            let Some(parsed) = parse_pid_stat(&stat_raw) else {
                continue;
            };

            let key = (parsed.pid, parsed.starttime);
            let cpu_percent = if delta_total > 0 {
                if let Some(&prev) = self.prev_ticks.get(&key) {
                    let dp = parsed.cpu_ticks.saturating_sub(prev) as f64;
                    round1((dp / (delta_total as f64)) * 100.0 * cores_f)
                } else {
                    0.0
                }
            } else {
                0.0
            };
            next_ticks.insert(key, parsed.cpu_ticks);

            let mem_bytes = parsed.rss_pages.saturating_mul(self.page_size);
            let mem_percent = if mem_total_bytes > 0 {
                round2((mem_bytes as f64) / (mem_total_bytes as f64) * 100.0)
            } else {
                0.0
            };

            let user = fs::metadata(&proc_dir)
                .map(|m| {
                    let uid = m.uid();
                    self.uid_map
                        .get(&uid)
                        .cloned()
                        .unwrap_or_else(|| uid.to_string())
                })
                .unwrap_or_default();

            let cmdline = fs::read(proc_dir.join("cmdline"))
                .ok()
                .map(|bytes| format_cmdline(&bytes))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| parsed.name.clone());

            procs.push(ProcessMetric {
                pid: parsed.pid,
                name: parsed.name,
                user,
                state: parsed.state,
                cpu_percent,
                mem_bytes,
                mem_percent,
                cmdline,
            });
        }

        self.prev_ticks = next_ticks;
        split_top_processes(procs, TOP_PROCESS_LIMIT)
    }

    #[cfg(not(target_os = "linux"))]
    pub fn collect(
        &mut self,
        _curr_total_cpu: Option<u64>,
        _cpu_cores: u32,
        _mem_total_bytes: u64,
    ) -> (Vec<ProcessMetric>, Vec<ProcessMetric>) {
        let Ok(out) = Command::new("ps")
            .args(["-axo", "pid=,user=,state=,pcpu=,pmem=,rss=,comm="])
            .output()
        else {
            return (Vec::new(), Vec::new());
        };
        if !out.status.success() {
            return (Vec::new(), Vec::new());
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let mut procs = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let parts: Vec<&str> = trimmed.splitn(7, char::is_whitespace).collect();
            // Handle variable whitespace cleanly by splitting whitespace for the first 6 fields.
            let _ = parts;
            let mut it = trimmed.split_whitespace();
            let Some(pid) = it.next().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Some(user) = it.next() else { continue };
            let Some(state) = it.next() else { continue };
            let Some(cpu) = it.next().and_then(|s| s.parse::<f64>().ok()) else {
                continue;
            };
            let Some(mem_pct) = it.next().and_then(|s| s.parse::<f64>().ok()) else {
                continue;
            };
            let Some(rss_kb) = it.next().and_then(|s| s.parse::<u64>().ok()) else {
                continue;
            };
            let cmd = it.collect::<Vec<&str>>().join(" ");
            let name = cmd
                .rsplit('/')
                .next()
                .unwrap_or(&cmd)
                .chars()
                .take(48)
                .collect();
            procs.push(ProcessMetric {
                pid,
                name,
                user: user.to_string(),
                state: state.chars().take(2).collect(),
                cpu_percent: round1(cpu),
                mem_bytes: rss_kb.saturating_mul(1024),
                mem_percent: round2(mem_pct),
                cmdline: truncate_chars(&cmd, MAX_CMDLINE_CHARS),
            });
        }
        split_top_processes(procs, TOP_PROCESS_LIMIT)
    }
}

pub fn split_top_processes(
    procs: Vec<ProcessMetric>,
    limit: usize,
) -> (Vec<ProcessMetric>, Vec<ProcessMetric>) {
    let mut top_cpu = procs.clone();
    top_cpu.sort_by(|a, b| {
        b.cpu_percent
            .total_cmp(&a.cpu_percent)
            .then_with(|| b.mem_bytes.cmp(&a.mem_bytes))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    top_cpu.truncate(limit);

    let mut top_mem = procs;
    top_mem.sort_by(|a, b| {
        b.mem_bytes
            .cmp(&a.mem_bytes)
            .then_with(|| b.cpu_percent.total_cmp(&a.cpu_percent))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    top_mem.truncate(limit);

    (top_cpu, top_mem)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_pid_stat(content: &str) -> Option<RawProcStat> {
    let lparen = content.find('(')?;
    let rparen = content.rfind(')')?;
    if rparen <= lparen {
        return None;
    }

    let pid = content[..lparen].trim().parse::<u32>().ok()?;
    let name = content[lparen + 1..rparen].to_string();
    let rest: Vec<&str> = content[rparen + 1..].split_whitespace().collect();
    if rest.len() < 22 {
        return None;
    }

    let state = rest[0].to_string();
    let utime = rest[11].parse::<u64>().ok()?;
    let stime = rest[12].parse::<u64>().ok()?;
    let starttime = rest[19].parse::<u64>().ok()?;
    let rss_pages = rest[21].parse::<i64>().ok()?.max(0) as u64;

    Some(RawProcStat {
        pid,
        name,
        state,
        cpu_ticks: utime.saturating_add(stime),
        starttime,
        rss_pages,
    })
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_etc_passwd(content: &str) -> HashMap<u32, String> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let mut parts = line.split(':');
        let Some(name) = parts.next() else { continue };
        let _pw = parts.next();
        let Some(uid) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        map.entry(uid).or_insert_with(|| name.to_string());
    }
    map
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn format_cmdline(bytes: &[u8]) -> String {
    let replaced: String = String::from_utf8_lossy(bytes)
        .replace('\0', " ")
        .split_whitespace()
        .collect::<Vec<&str>>()
        .join(" ");
    truncate_chars(&replaced, MAX_CMDLINE_CHARS)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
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
    fn test_parse_pid_stat_with_spaces_and_parens() {
        // 22 fields after closing ')'
        let raw = "4210 (Web Content (1)) S 1 4210 4210 0 -1 4194304 100 0 0 0 150 45 0 0 20 0 4 0 987654 10485760 2500 18446744073709551615\n";
        let p = parse_pid_stat(raw).unwrap();
        assert_eq!(p.pid, 4210);
        assert_eq!(p.name, "Web Content (1)");
        assert_eq!(p.state, "S");
        assert_eq!(p.cpu_ticks, 195);
        assert_eq!(p.starttime, 987654);
        assert_eq!(p.rss_pages, 2500);
    }

    #[test]
    fn test_parse_etc_passwd() {
        let raw = "root:x:0:0:root:/root:/bin/bash\nwww-data:x:33:33:www-data:/var/www:/usr/sbin/nologin\n";
        let map = parse_etc_passwd(raw);
        assert_eq!(map.get(&0).map(String::as_str), Some("root"));
        assert_eq!(map.get(&33).map(String::as_str), Some("www-data"));
    }

    #[test]
    fn test_format_cmdline_and_truncate() {
        let raw = b"/usr/bin/nginx\0-g\0daemon off;\0";
        assert_eq!(format_cmdline(raw), "/usr/bin/nginx -g daemon off;");
    }

    #[test]
    fn test_split_top_processes_caps_at_limit() {
        let mut procs = Vec::new();
        for i in 1..=80u32 {
            procs.push(ProcessMetric {
                pid: i,
                name: format!("p{}", i),
                user: "root".into(),
                state: "S".into(),
                cpu_percent: (i % 40) as f64,
                mem_bytes: (100 - i as u64) * 1024 * 1024,
                mem_percent: 1.0,
                cmdline: format!("cmd {}", i),
            });
        }
        let (top_cpu, top_mem) = split_top_processes(procs, TOP_PROCESS_LIMIT);
        assert_eq!(top_cpu.len(), 50);
        assert_eq!(top_mem.len(), 50);
        assert_eq!(top_cpu[0].cpu_percent, 39.0);
        assert_eq!(top_mem[0].pid, 1);
        assert_eq!(top_mem[0].mem_bytes, 99 * 1024 * 1024);
    }
}
