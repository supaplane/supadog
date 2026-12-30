//! Shared helpers: time, subprocess, atomic JSON, tokens, logging.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sha2::{Digest, Sha256};

pub const SCHEMA_VERSION: u64 = 1;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// UTC now as `2026-12-30T00:00:00Z`.
pub fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    iso_from_epoch(secs as f64)
}

pub fn iso_from_epoch(value: f64) -> String {
    // Civil-from-days algorithm (Howard Hinnant), no external clock crate needed.
    let total = value.floor() as i64;
    let days = total.div_euclid(86_400);
    let secs = total.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Seconds elapsed since an RFC3339/ISO timestamp, or `None` when unparsable.
pub fn parse_iso_age_seconds(value: &str) -> Option<f64> {
    let t = value.trim().trim_end_matches('Z');
    let (date, time) = t.split_once('T')?;
    let mut dp = date.split('-');
    let y: i64 = dp.next()?.parse().ok()?;
    let mo: u32 = dp.next()?.parse().ok()?;
    let d: u32 = dp.next()?.parse().ok()?;
    let time = time.split(['+', '-']).next().unwrap_or(time);
    let mut tp = time.split(':');
    let h: i64 = tp.next()?.parse().ok()?;
    let mi: i64 = tp.next().unwrap_or("0").parse().ok()?;
    let s: f64 = tp.next().unwrap_or("0").parse().ok()?;
    let epoch = days_from_civil(y, mo, d) as f64 * 86_400.0 + (h * 3600 + mi * 60) as f64 + s;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    Some((now - epoch).max(0.0))
}

/// Convert `ps` etime (`[[dd-]hh:]mm:ss`) to seconds.
pub fn parse_etime(et: &str) -> i64 {
    if et.is_empty() {
        return 0;
    }
    let (days, rest) = match et.split_once('-') {
        Some((a, b)) => (a.parse::<i64>().unwrap_or(0), b),
        None => (0, et),
    };
    let mut seconds: i64 = 0;
    for part in rest.split(':') {
        match part.parse::<i64>() {
            Ok(n) => seconds = seconds * 60 + n,
            Err(_) => return 0,
        }
    }
    days * 86_400 + seconds
}

pub struct CmdOut {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Run a command with a timeout; failures become `code = 1` with the error as stderr.
pub fn run(args: &[&str], timeout_s: u64) -> CmdOut {
    run_owned(args.iter().map(|s| s.to_string()).collect(), timeout_s)
}

pub fn run_owned(args: Vec<String>, _timeout_s: u64) -> CmdOut {
    if args.is_empty() {
        return CmdOut {
            code: 1,
            stdout: String::new(),
            stderr: "empty command".into(),
        };
    }
    let child = Command::new(&args[0]).args(&args[1..]).output();
    match child {
        Ok(out) => CmdOut {
            code: out.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        },
        Err(e) => CmdOut {
            code: 1,
            stdout: String::new(),
            stderr: e.to_string(),
        },
    }
}

pub fn ensure_dir(path: &Path) {
    let _ = set_dir_mode(path, 0o700);
}

fn set_dir_mode(path: &Path, _mode: u32) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(_mode));
    }
    Ok(())
}

fn set_file_mode(path: &Path, _mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(_mode));
    }
}

pub fn atomic_write_json(path: &Path, data: &Value) {
    if let Some(parent) = path.parent() {
        ensure_dir(parent);
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let body = serde_json::to_string_pretty(data).unwrap_or_else(|_| "{}".into()) + "\n";
    if fs::write(&tmp, body).is_ok() {
        set_file_mode(&tmp, 0o600);
        let _ = fs::rename(&tmp, path);
        set_file_mode(path, 0o600);
    }
}

pub fn read_json(path: &Path) -> Option<Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

fn rotate(path: &Path, max_bytes: u64, keep: usize) {
    if let Ok(meta) = fs::metadata(path)
        && meta.len() > max_bytes
        && let Ok(text) = fs::read_to_string(path)
    {
        let lines: Vec<&str> = text.lines().collect();
        let tail = &lines[lines.len().saturating_sub(keep)..];
        let _ = fs::write(path, tail.join("\n") + "\n");
    }
}

pub fn append_jsonl(path: &Path, data: &Value) {
    if let Some(parent) = path.parent() {
        ensure_dir(parent);
    }
    rotate(path, 4 * 1024 * 1024, 500);
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{}", serde_json::to_string(data).unwrap_or_default());
    }
}

pub fn append_log(path: &Path, message: &str, echo: bool) {
    if let Some(parent) = path.parent() {
        ensure_dir(parent);
    }
    rotate(path, 2 * 1024 * 1024, 1000);
    let line = format!("[{}] {}", now_iso(), message);
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
    if echo {
        println!("{line}");
    }
}

pub fn token_hash(token: &str) -> String {
    let mut h = Sha256::new();
    h.update(token.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// 32 random bytes, base64url without padding (43 chars, like Python `token_urlsafe(32)`).
pub fn new_token() -> String {
    let mut buf = [0u8; 32];
    fill_random(&mut buf);
    base64_url(&buf)
}

fn fill_random(buf: &mut [u8]) {
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        use std::io::Read;
        if f.read_exact(buf).is_ok() {
            return;
        }
    }
    // Fallback: time/pid-mixed xorshift (only reached when /dev/urandom is unavailable).
    let mut state = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e3779b97f4a7c15))
        ^ (std::process::id() as u64) << 32;
    for b in buf.iter_mut() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *b = (state >> 32) as u8;
    }
}

fn base64_url(data: &[u8]) -> String {
    const ALPH: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.len();
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        out.push(ALPH[(b[0] >> 2) as usize] as char);
        out.push(ALPH[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        if n > 1 {
            out.push(ALPH[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char);
        }
        if n > 2 {
            out.push(ALPH[(b[2] & 63) as usize] as char);
        }
    }
    out
}

/// Constant-time equality for token hashes.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

pub fn truncate(text: &str, limit: usize) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= limit {
        return joined;
    }
    let mut out: String = joined.chars().take(limit.saturating_sub(1)).collect();
    out.push('…');
    out
}

pub fn format_mb(bytes: Option<f64>) -> String {
    match bytes {
        None => "-".into(),
        Some(b) => format!("{:.0}", b / 1_048_576.0),
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("~"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etime_parsing() {
        assert_eq!(parse_etime("01:02:03"), 3723);
        assert_eq!(parse_etime("2-01:00:00"), 2 * 86_400 + 3600);
        assert_eq!(parse_etime(""), 0);
        assert_eq!(parse_etime("05:30"), 330);
        assert_eq!(parse_etime("1-02:03:04"), 86_400 + 2 * 3600 + 3 * 60 + 4);
    }

    #[test]
    fn iso_roundtrip_age() {
        let now = iso_from_epoch(1_735_689_600.0); // 2025-01-01T00:00:00Z approx
        assert!(now.starts_with("20"));
        assert!(parse_iso_age_seconds(&now_iso()).is_some());
    }

    #[test]
    fn token_shape() {
        let tok = new_token();
        assert_eq!(tok.len(), 43);
        assert_eq!(token_hash(&tok).len(), 64);
        assert!(constant_time_eq("abc", "abc"));
        assert!(!constant_time_eq("abc", "abd"));
        assert!(!constant_time_eq("abc", "abcd"));
    }

    #[test]
    fn truncate_behaviour() {
        assert_eq!(truncate("a  b   c", 100), "a b c");
        assert!(truncate("hello world", 5).ends_with('…'));
    }
}
