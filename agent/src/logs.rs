use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const MAX_LINES: usize = 2000;
const DEFAULT_LINES: usize = 100;
const MAX_FILE_SCAN_BYTES: u64 = 4 * 1024 * 1024; // 4 MiB tail scan ceiling
const MAX_CMD_STDOUT_BYTES: usize = 4 * 1024 * 1024; // 4 MiB subprocess stdout ceiling
const MAX_CMD_STDERR_BYTES: usize = 8 * 1024; // 8 KiB subprocess stderr ceiling
const CMD_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Deserialize)]
pub struct LogQueryRequest {
    pub id: String,
    pub source: String,
    #[serde(default)]
    pub params: LogQueryParams,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct LogQueryParams {
    pub unit: Option<String>,
    pub path: Option<String>,
    pub lines: Option<usize>,
    pub since: Option<String>,
    pub grep: Option<String>,
    pub level: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogQueryResult {
    pub query_id: String,
    pub host_id: String,
    pub ok: bool,
    pub output: String,
    pub error: Option<String>,
    pub truncated: bool,
}

pub fn execute_query(
    host_id: &str,
    req: &LogQueryRequest,
    allow_sources: &[String],
    allow_dirs: &[PathBuf],
    max_bytes: usize,
) -> LogQueryResult {
    let lines = req
        .params
        .lines
        .unwrap_or(DEFAULT_LINES)
        .clamp(1, MAX_LINES);
    let grep = req
        .params
        .grep
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let source_allowed = allow_sources
        .iter()
        .any(|s| s.eq_ignore_ascii_case(&req.source));

    let res = if !source_allowed {
        Err(format!(
            "log source '{}' is disabled by agent configuration",
            req.source
        ))
    } else {
        match req.source.as_str() {
            "journalctl" => query_journalctl(&req.params, lines, grep),
            "dmesg" => query_dmesg(&req.params, lines, grep),
            "file" => query_file(&req.params, lines, grep, allow_dirs),
            other => Err(format!("unsupported log source '{}'", other)),
        }
    };

    match res {
        Ok((raw, cmd_truncated)) => {
            let (output, size_truncated) = truncate_utf8(&raw, max_bytes);
            LogQueryResult {
                query_id: req.id.clone(),
                host_id: host_id.to_string(),
                ok: true,
                output,
                error: None,
                truncated: cmd_truncated || size_truncated,
            }
        }
        Err(err) => LogQueryResult {
            query_id: req.id.clone(),
            host_id: host_id.to_string(),
            ok: false,
            output: String::new(),
            error: Some(err),
            truncated: false,
        },
    }
}

struct BoundedOutput {
    success: bool,
    status_desc: String,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    stdout_truncated: bool,
}

fn read_stream_tail_bounded<R: Read>(mut reader: R, max_bytes: usize) -> (Vec<u8>, bool) {
    let mut ring = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 8192];

    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let slice = &chunk[..n];
                if max_bytes == 0 {
                    truncated = true;
                    continue;
                }
                if ring.len() + n <= max_bytes {
                    ring.extend_from_slice(slice);
                } else {
                    truncated = true;
                    if n >= max_bytes {
                        ring.clear();
                        ring.extend_from_slice(&slice[n - max_bytes..]);
                    } else {
                        let drop_n = ring.len() + n - max_bytes;
                        ring.drain(..drop_n);
                        ring.extend_from_slice(slice);
                    }
                }
            }
            Err(_) => break,
        }
    }

    (ring, truncated)
}

fn run_command_bounded(
    program: &str,
    args: &[String],
    timeout: Duration,
    max_stdout: usize,
) -> Result<BoundedOutput, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to execute {}: {}", program, e))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = thread::spawn(move || match stdout_pipe {
        Some(r) => read_stream_tail_bounded(r, max_stdout),
        None => (Vec::new(), false),
    });
    let stderr_handle = thread::spawn(move || match stderr_pipe {
        Some(r) => read_stream_tail_bounded(r, MAX_CMD_STDERR_BYTES).0,
        None => Vec::new(),
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(format!(
                        "{} timed out after {}s",
                        program,
                        timeout.as_secs()
                    ));
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(format!("failed waiting for {}: {}", program, e));
            }
        }
    };

    let (stdout, stdout_truncated) = stdout_handle.join().unwrap_or_else(|_| (Vec::new(), false));
    let stderr = stderr_handle.join().unwrap_or_default();

    Ok(BoundedOutput {
        success: status.success(),
        status_desc: status.to_string(),
        stdout,
        stderr,
        stdout_truncated,
    })
}

fn query_journalctl(
    params: &LogQueryParams,
    lines: usize,
    grep: Option<&str>,
) -> Result<(String, bool), String> {
    let mut args = vec![
        "--no-pager".to_string(),
        "-o".to_string(),
        "short-iso".to_string(),
    ];

    if let Some(unit) = params
        .unit
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_unit(unit)?;
        args.push("-u".to_string());
        args.push(unit.to_string());
    }

    if let Some(level) = params
        .level
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_level(level)?;
        args.push("-p".to_string());
        args.push(level.to_string());
    }

    if let Some(since) = params
        .since
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_since(since)?;
        args.push("--since".to_string());
        args.push(since.to_string());
    }

    let fetch_n = if grep.is_some() {
        (lines.saturating_mul(20)).min(10_000)
    } else {
        lines
    };
    args.push("-n".to_string());
    args.push(fetch_n.to_string());

    let out = run_command_bounded("journalctl", &args, CMD_TIMEOUT, MAX_CMD_STDOUT_BYTES)?;
    if !out.success {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("journalctl exited with status {}", out.status_desc)
        } else {
            stderr
        });
    }

    let text = drop_partial_first_line(&String::from_utf8_lossy(&out.stdout), out.stdout_truncated);
    Ok((filter_and_tail(&text, grep, lines), out.stdout_truncated))
}

fn query_dmesg(
    params: &LogQueryParams,
    lines: usize,
    grep: Option<&str>,
) -> Result<(String, bool), String> {
    let mut args = vec!["-T".to_string()];
    let mut has_level = false;
    if let Some(level) = params
        .level
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_level(level)?;
        args.push(format!("--level={}", level));
        has_level = true;
    }

    let mut out = run_command_bounded("dmesg", &args, CMD_TIMEOUT, MAX_CMD_STDOUT_BYTES)?;
    // Fallback for minimal/BusyBox dmesg that does not support -T
    if !out.success && !has_level {
        if let Ok(fallback) = run_command_bounded("dmesg", &[], CMD_TIMEOUT, MAX_CMD_STDOUT_BYTES) {
            if fallback.success {
                out = fallback;
            }
        }
    }

    if !out.success {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("dmesg exited with status {}", out.status_desc)
        } else {
            stderr
        });
    }

    let text = drop_partial_first_line(&String::from_utf8_lossy(&out.stdout), out.stdout_truncated);
    Ok((filter_and_tail(&text, grep, lines), out.stdout_truncated))
}

fn query_file(
    params: &LogQueryParams,
    lines: usize,
    grep: Option<&str>,
    allow_dirs: &[PathBuf],
) -> Result<(String, bool), String> {
    let raw_path = params
        .path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("file path is required for source='file'")?;

    if allow_dirs.is_empty() {
        return Err("file log queries are disabled (no allowed log directories configured)".into());
    }

    let canonical = fs::canonicalize(Path::new(raw_path))
        .map_err(|e| format!("cannot access '{}': {}", raw_path, e))?;

    let allowed = allow_dirs.iter().any(|dir| {
        fs::canonicalize(dir)
            .map(|cdir| canonical.starts_with(&cdir))
            .unwrap_or(false)
    });
    if !allowed {
        return Err(format!(
            "access denied: '{}' is outside allowlisted directories",
            raw_path
        ));
    }

    let mut file =
        File::open(&canonical).map_err(|e| format!("failed to open '{}': {}", raw_path, e))?;
    // fstat on the open descriptor to avoid path-swap TOCTOU.
    let meta = file
        .metadata()
        .map_err(|e| format!("failed to stat '{}': {}", raw_path, e))?;
    if !meta.is_file() {
        return Err(format!("'{}' is not a regular file", raw_path));
    }

    let file_len = meta.len();
    let start_pos = file_len.saturating_sub(MAX_FILE_SCAN_BYTES);
    file.seek(SeekFrom::Start(start_pos))
        .map_err(|e| format!("failed to seek '{}': {}", raw_path, e))?;

    let mut buf = Vec::new();
    // Hard read cap even if the log file grows concurrently during read.
    file.take(MAX_FILE_SCAN_BYTES)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read '{}': {}", raw_path, e))?;

    let scan_truncated = start_pos > 0;
    let text = drop_partial_first_line(&String::from_utf8_lossy(&buf), scan_truncated);

    Ok((filter_and_tail(&text, grep, lines), false))
}

fn drop_partial_first_line(raw: &str, drop_first: bool) -> String {
    if drop_first {
        if let Some(pos) = raw.find('\n') {
            return raw[pos + 1..].to_string();
        }
    }
    raw.to_string()
}

fn filter_and_tail(text: &str, grep: Option<&str>, max_lines: usize) -> String {
    let needle = grep.map(|g| g.to_ascii_lowercase());
    let matched: Vec<&str> = text
        .lines()
        .filter(|line| match &needle {
            Some(n) => line.to_ascii_lowercase().contains(n),
            None => true,
        })
        .collect();

    let start = matched.len().saturating_sub(max_lines);
    matched[start..].join("\n")
}

fn validate_unit(unit: &str) -> Result<(), String> {
    if unit.len() > 128 || unit.starts_with('-') {
        return Err(format!("invalid systemd unit '{}'", unit));
    }
    if !unit
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | ':'))
    {
        return Err(format!("invalid characters in unit '{}'", unit));
    }
    Ok(())
}

fn validate_since(since: &str) -> Result<(), String> {
    if since.len() > 32 || since.starts_with('-') {
        return Err(format!("invalid since value '{}'", since));
    }
    if !since
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | ':' | '.' | '+' | '_'))
    {
        return Err(format!("invalid characters in since '{}'", since));
    }
    Ok(())
}

fn validate_level(level: &str) -> Result<(), String> {
    const ALLOWED: &[&str] = &[
        "0", "1", "2", "3", "4", "5", "6", "7", "emerg", "alert", "crit", "err", "warn", "warning",
        "notice", "info", "debug",
    ];
    if ALLOWED.contains(&level) {
        Ok(())
    } else {
        Err(format!("invalid log level '{}'", level))
    }
}

fn truncate_utf8(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_string(), false);
    }
    // Keep the tail (most recent log lines) when truncating.
    let mut start = input.len() - max_bytes;
    while start < input.len() && !input.is_char_boundary(start) {
        start += 1;
    }
    let slice = &input[start..];
    let clean = match slice.find('\n') {
        Some(pos) if pos + 1 < slice.len() => &slice[pos + 1..],
        _ => slice,
    };
    (clean.to_string(), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn all_sources() -> Vec<String> {
        vec!["journalctl".into(), "dmesg".into(), "file".into()]
    }

    #[test]
    fn test_validate_unit_blocks_flag_injection() {
        assert!(validate_unit("nginx.service").is_ok());
        assert!(validate_unit("ssh@22").is_ok());
        assert!(validate_unit("--exec=evil").is_err());
        assert!(validate_unit("nginx; rm -rf /").is_err());
    }

    #[test]
    fn test_filter_and_tail() {
        let log = "INFO start\nERROR db timeout\nINFO ok\nERROR disk full\nERROR net reset";
        let res = filter_and_tail(log, Some("error"), 2);
        assert_eq!(res, "ERROR disk full\nERROR net reset");
    }

    #[test]
    fn test_disabled_log_source_rejected() {
        let req = LogQueryRequest {
            id: "q-disabled".into(),
            source: "dmesg".into(),
            params: LogQueryParams::default(),
        };
        let res = execute_query("host1", &req, &["journalctl".into()], &[], 4096);
        assert!(!res.ok);
        assert!(res.error.unwrap_or_default().contains("disabled"));
    }

    #[test]
    fn test_file_allowlist_and_traversal() {
        let tmp = std::env::temp_dir().join(format!("linux-monitor-test-{}", std::process::id()));
        let allowed_dir = tmp.join("allowed");
        let secret_dir = tmp.join("secret");
        let _ = fs::create_dir_all(&allowed_dir);
        let _ = fs::create_dir_all(&secret_dir);

        let ok_file = allowed_dir.join("app.log");
        let mut f = File::create(&ok_file).unwrap();
        writeln!(f, "line1\nline2 warn\nline3 error").unwrap();

        let bad_file = secret_dir.join("shadow.log");
        let mut f2 = File::create(&bad_file).unwrap();
        writeln!(f2, "top secret").unwrap();

        let allow = vec![allowed_dir.clone()];

        let ok_req = LogQueryRequest {
            id: "q1".into(),
            source: "file".into(),
            params: LogQueryParams {
                path: Some(ok_file.to_string_lossy().into_owned()),
                lines: Some(2),
                grep: None,
                ..Default::default()
            },
        };
        let res = execute_query("host1", &ok_req, &all_sources(), &allow, 4096);
        assert!(res.ok);
        assert_eq!(res.output, "line2 warn\nline3 error");

        let traversal_path = allowed_dir.join("../secret/shadow.log");
        let bad_req = LogQueryRequest {
            id: "q2".into(),
            source: "file".into(),
            params: LogQueryParams {
                path: Some(traversal_path.to_string_lossy().into_owned()),
                ..Default::default()
            },
        };
        let res2 = execute_query("host1", &bad_req, &all_sources(), &allow, 4096);
        assert!(!res2.ok);
        assert!(res2.error.unwrap_or_default().contains("access denied"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_run_command_bounded_timeout_kills_process() {
        let err = run_command_bounded(
            "sleep",
            &["5".to_string()],
            Duration::from_millis(200),
            1024,
        )
        .err()
        .expect("sleep should time out");
        assert!(err.contains("timed out"));
    }

    #[test]
    fn test_read_stream_tail_bounded_caps_memory() {
        let input = b"0123456789abcdefghij";
        let (out, truncated) = read_stream_tail_bounded(&input[..], 8);
        assert!(truncated);
        assert_eq!(out, b"cdefghij");
    }

    #[test]
    fn test_truncate_utf8_keeps_tail() {
        let s = "第一行日志\n第二行日志\n第三行日志";
        let (out, truncated) = truncate_utf8(s, 20);
        assert!(truncated);
        assert!(out.contains("第三行日志"));
    }
}
