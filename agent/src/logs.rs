use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_LINES: usize = 2000;
const DEFAULT_LINES: usize = 100;
const MAX_FILE_SCAN_BYTES: u64 = 4 * 1024 * 1024; // 4 MiB tail scan ceiling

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

    let res = match req.source.as_str() {
        "journalctl" => query_journalctl(&req.params, lines, grep),
        "dmesg" => query_dmesg(&req.params, lines, grep),
        "file" => query_file(&req.params, lines, grep, allow_dirs),
        other => Err(format!("unsupported log source '{}'", other)),
    };

    match res {
        Ok(raw) => {
            let (output, truncated) = truncate_utf8(&raw, max_bytes);
            LogQueryResult {
                query_id: req.id.clone(),
                host_id: host_id.to_string(),
                ok: true,
                output,
                error: None,
                truncated,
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

fn query_journalctl(
    params: &LogQueryParams,
    lines: usize,
    grep: Option<&str>,
) -> Result<String, String> {
    let mut cmd = Command::new("journalctl");
    cmd.args(["--no-pager", "-o", "short-iso"]);

    if let Some(unit) = params
        .unit
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_unit(unit)?;
        cmd.arg("-u").arg(unit);
    }

    if let Some(level) = params
        .level
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_level(level)?;
        cmd.arg("-p").arg(level);
    }

    if let Some(since) = params
        .since
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_since(since)?;
        cmd.arg("--since").arg(since);
    }

    let fetch_n = if grep.is_some() {
        (lines.saturating_mul(20)).min(10_000)
    } else {
        lines
    };
    cmd.arg("-n").arg(fetch_n.to_string());

    let out = cmd
        .output()
        .map_err(|e| format!("failed to execute journalctl: {}", e))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("journalctl exited with status {}", out.status)
        } else {
            stderr
        });
    }

    let text = String::from_utf8_lossy(&out.stdout);
    Ok(filter_and_tail(&text, grep, lines))
}

fn query_dmesg(
    params: &LogQueryParams,
    lines: usize,
    grep: Option<&str>,
) -> Result<String, String> {
    let mut args = vec!["-T".to_string()];
    if let Some(level) = params
        .level
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_level(level)?;
        args.push(format!("--level={}", level));
    }

    let out = Command::new("dmesg")
        .args(&args)
        .output()
        .or_else(|_| Command::new("dmesg").output())
        .map_err(|e| format!("failed to execute dmesg: {}", e))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("dmesg exited with status {}", out.status)
        } else {
            stderr
        });
    }

    let text = String::from_utf8_lossy(&out.stdout);
    Ok(filter_and_tail(&text, grep, lines))
}

fn query_file(
    params: &LogQueryParams,
    lines: usize,
    grep: Option<&str>,
    allow_dirs: &[PathBuf],
) -> Result<String, String> {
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

    let meta =
        fs::metadata(&canonical).map_err(|e| format!("failed to stat '{}': {}", raw_path, e))?;
    if !meta.is_file() {
        return Err(format!("'{}' is not a regular file", raw_path));
    }

    let mut file =
        File::open(&canonical).map_err(|e| format!("failed to open '{}': {}", raw_path, e))?;
    let file_len = meta.len();
    let start_pos = file_len.saturating_sub(MAX_FILE_SCAN_BYTES);
    file.seek(SeekFrom::Start(start_pos))
        .map_err(|e| format!("failed to seek '{}': {}", raw_path, e))?;

    let mut buf = Vec::new();
    file.read_to_end(&mut buf)
        .map_err(|e| format!("failed to read '{}': {}", raw_path, e))?;

    let mut text = String::from_utf8_lossy(&buf).into_owned();
    // If we seeked into the middle of a file, drop the likely partial first line.
    if start_pos > 0 {
        if let Some(pos) = text.find('\n') {
            text = text[pos + 1..].to_string();
        }
    }

    Ok(filter_and_tail(&text, grep, lines))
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
        let res = execute_query("host1", &ok_req, &allow, 4096);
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
        let res2 = execute_query("host1", &bad_req, &allow, 4096);
        assert!(!res2.ok);
        assert!(res2.error.unwrap_or_default().contains("access denied"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_truncate_utf8_keeps_tail() {
        let s = "第一行日志\n第二行日志\n第三行日志";
        let (out, truncated) = truncate_utf8(s, 20);
        assert!(truncated);
        assert!(out.contains("第三行日志"));
    }
}
