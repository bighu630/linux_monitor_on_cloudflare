use std::env;
use std::fs;
use std::path::PathBuf;

pub const AGENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone)]
pub struct Config {
    pub server_url: String,
    pub token: String,
    pub host_id: String,
    pub host_name: String,
    pub report_interval_secs: u64,
    pub poll_interval_secs: u64,
    pub allow_log_sources: Vec<String>,
    pub allow_log_dirs: Vec<PathBuf>,
    pub log_max_bytes: usize,
    pub tags: Vec<String>,
    pub once: bool,
}

impl Config {
    pub fn load() -> Result<Self, String> {
        let args: Vec<String> = env::args().skip(1).collect();

        // First scan for --help, --version, or --config
        let mut config_file: Option<String> = env::var("MONITOR_CONFIG").ok();
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "-h" | "--help" => {
                    print_usage();
                    std::process::exit(0);
                }
                "-V" | "--version" => {
                    println!("linux-monitor-agent {}", AGENT_VERSION);
                    std::process::exit(0);
                }
                "-c" | "--config" => {
                    i += 1;
                    let path = args.get(i).ok_or("missing value for --config")?;
                    config_file = Some(path.clone());
                }
                _ => {}
            }
            i += 1;
        }

        // Load KEY=VALUE pairs from config file (lowest priority, overridden by env & CLI)
        let mut file_vars = std::collections::HashMap::new();
        if let Some(ref path) = config_file {
            let content = fs::read_to_string(path)
                .map_err(|e| format!("failed to read config file '{}': {}", path, e))?;
            parse_env_file(&content, &mut file_vars);
        }

        let get_val = |key: &str| -> Option<String> {
            env::var(key)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| file_vars.get(key).cloned().filter(|v| !v.trim().is_empty()))
        };

        let mut server_url = get_val("MONITOR_SERVER_URL").unwrap_or_default();
        let mut token = get_val("MONITOR_TOKEN").unwrap_or_default();
        let mut host_id = get_val("MONITOR_HOST_ID").unwrap_or_default();
        let mut host_name = get_val("MONITOR_HOST_NAME").unwrap_or_default();
        let mut report_interval_secs = get_val("MONITOR_REPORT_INTERVAL")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(30);
        let mut poll_interval_secs = get_val("MONITOR_POLL_INTERVAL")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(10);
        let mut log_max_bytes = get_val("MONITOR_LOG_MAX_BYTES")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(64 * 1024);
        let mut allow_log_sources: Vec<String> = get_val("MONITOR_LOG_SOURCES")
            .map(|v| parse_log_sources(&v))
            .unwrap_or_else(|| {
                vec![
                    "journalctl".to_string(),
                    "dmesg".to_string(),
                    "file".to_string(),
                ]
            });
        let mut allow_log_dirs: Vec<PathBuf> = get_val("MONITOR_LOG_ALLOW_DIRS")
            .map(|v| {
                if v.trim().eq_ignore_ascii_case("none") {
                    Vec::new()
                } else {
                    v.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from)
                        .collect()
                }
            })
            .unwrap_or_else(|| vec![PathBuf::from("/var/log")]);
        let mut tags: Vec<String> = get_val("MONITOR_TAGS")
            .map(|v| {
                v.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        let mut once = false;

        // Parse CLI overrides
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "-c" | "--config" => {
                    i += 1;
                }
                "-s" | "--server" => {
                    i += 1;
                    server_url = args.get(i).ok_or("missing value for --server")?.clone();
                }
                "-t" | "--token" => {
                    i += 1;
                    token = args.get(i).ok_or("missing value for --token")?.clone();
                }
                "--host-id" => {
                    i += 1;
                    host_id = args.get(i).ok_or("missing value for --host-id")?.clone();
                }
                "--host-name" => {
                    i += 1;
                    host_name = args.get(i).ok_or("missing value for --host-name")?.clone();
                }
                "--interval" => {
                    i += 1;
                    let raw = args.get(i).ok_or("missing value for --interval")?;
                    report_interval_secs = raw
                        .parse::<u64>()
                        .map_err(|_| format!("invalid --interval '{}'", raw))?;
                }
                "--poll-interval" => {
                    i += 1;
                    let raw = args.get(i).ok_or("missing value for --poll-interval")?;
                    poll_interval_secs = raw
                        .parse::<u64>()
                        .map_err(|_| format!("invalid --poll-interval '{}'", raw))?;
                }
                "--allow-log-sources" => {
                    i += 1;
                    let raw = args.get(i).ok_or("missing value for --allow-log-sources")?;
                    allow_log_sources = parse_log_sources(raw);
                }
                "--disable-logs" => {
                    allow_log_sources.clear();
                }
                "--allow-log-dir" => {
                    i += 1;
                    let raw = args.get(i).ok_or("missing value for --allow-log-dir")?;
                    allow_log_dirs.push(PathBuf::from(raw));
                }
                "--log-max-bytes" => {
                    i += 1;
                    let raw = args.get(i).ok_or("missing value for --log-max-bytes")?;
                    log_max_bytes = raw
                        .parse::<usize>()
                        .map_err(|_| format!("invalid --log-max-bytes '{}'", raw))?;
                }
                "--tags" => {
                    i += 1;
                    let raw = args.get(i).ok_or("missing value for --tags")?;
                    tags = raw
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect();
                }
                "--once" => {
                    once = true;
                }
                unknown => {
                    return Err(format!(
                        "unknown argument '{}' (use --help for usage)",
                        unknown
                    ));
                }
            }
            i += 1;
        }

        server_url = server_url.trim_end_matches('/').to_string();
        if server_url.is_empty() {
            return Err("server URL is required (--server or MONITOR_SERVER_URL)".to_string());
        }
        if !server_url.starts_with("http://") && !server_url.starts_with("https://") {
            return Err("server URL must start with http:// or https://".to_string());
        }
        if token.is_empty() {
            return Err("agent token is required (--token or MONITOR_TOKEN)".to_string());
        }

        if host_name.is_empty() {
            host_name = detect_hostname();
        }
        if host_id.is_empty() {
            host_id = derive_host_id(&host_name);
        } else {
            host_id = sanitize_id(&host_id);
        }

        if report_interval_secs < 5 {
            report_interval_secs = 5;
        }
        log_max_bytes = log_max_bytes.clamp(1024, 512 * 1024);

        Ok(Config {
            server_url,
            token,
            host_id,
            host_name,
            report_interval_secs,
            poll_interval_secs,
            allow_log_sources,
            allow_log_dirs,
            log_max_bytes,
            tags,
            once,
        })
    }
}

fn parse_log_sources(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    trimmed
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "journalctl" | "dmesg" | "file"))
        .collect()
}

fn parse_env_file(content: &str, out: &mut std::collections::HashMap<String, String>) {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let stripped = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        if let Some((k, v)) = stripped.split_once('=') {
            let key = k.trim().to_string();
            let mut val = v.trim().to_string();
            if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
                || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
            {
                val = val[1..val.len() - 1].to_string();
            }
            if !key.is_empty() {
                out.insert(key, val);
            }
        }
    }
}

pub fn detect_hostname() -> String {
    if let Ok(name) = fs::read_to_string("/etc/hostname") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let mut buf = [0u8; 256];
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc == 0 {
        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        if let Ok(s) = std::str::from_utf8(&buf[..len]) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    "linux-host".to_string()
}

fn derive_host_id(hostname: &str) -> String {
    let base = sanitize_id(hostname);
    for path in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Ok(raw) = fs::read_to_string(path) {
            let id: String = raw
                .trim()
                .chars()
                .filter(|c| c.is_ascii_hexdigit())
                .take(8)
                .collect();
            if !id.is_empty() {
                return format!("{}-{}", base, id);
            }
        }
    }
    base
}

pub fn sanitize_id(raw: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = s.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "host".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

fn print_usage() {
    println!(
        "linux-monitor-agent {} — Lightweight Linux monitor for Cloudflare Workers

USAGE:
    linux-monitor-agent [OPTIONS]

OPTIONS:
    -c, --config <PATH>        Load KEY=VALUE config file (or MONITOR_CONFIG)
    -s, --server <URL>         Cloudflare Worker base URL (MONITOR_SERVER_URL)
    -t, --token <TOKEN>        Agent bearer token (MONITOR_TOKEN)
        --host-id <ID>         Stable host identifier (MONITOR_HOST_ID)
        --host-name <NAME>     Display hostname (MONITOR_HOST_NAME)
        --interval <SECS>      Metrics report interval, min 5s (default: 30)
        --poll-interval <SECS> Log query poll interval, 0=report-only (default: 10)
        --allow-log-sources <S> Enabled log sources: journalctl,dmesg,file or none (MONITOR_LOG_SOURCES)
        --disable-logs         Disable all remote log queries
        --allow-log-dir <DIR>  Allowlisted directory for file log queries (default: /var/log)
        --log-max-bytes <N>    Max log output bytes per query (default: 65536)
        --tags <A,B>           Comma-separated host tags (MONITOR_TAGS)
        --once                 Send one report, process pending queries, and exit
    -V, --version              Print version
    -h, --help                 Print help",
        AGENT_VERSION
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_env_file() {
        let mut map = std::collections::HashMap::new();
        parse_env_file(
            "# comment\nMONITOR_SERVER_URL=\"https://mon.example.workers.dev\"\nexport MONITOR_TOKEN='secret-123'\nMONITOR_REPORT_INTERVAL=15\n",
            &mut map,
        );
        assert_eq!(
            map.get("MONITOR_SERVER_URL").map(String::as_str),
            Some("https://mon.example.workers.dev")
        );
        assert_eq!(
            map.get("MONITOR_TOKEN").map(String::as_str),
            Some("secret-123")
        );
        assert_eq!(
            map.get("MONITOR_REPORT_INTERVAL").map(String::as_str),
            Some("15")
        );
    }

    #[test]
    fn test_sanitize_id() {
        assert_eq!(sanitize_id("Prod Web #01"), "prod-web--01");
        assert_eq!(sanitize_id("node_1.internal"), "node_1.internal");
        assert_eq!(sanitize_id("///"), "host");
    }
}
