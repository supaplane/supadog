//! Shared helpers: time, subprocess, atomic JSON, tokens, logging.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

/// Seconds since the Unix epoch of an RFC3339/ISO timestamp in UTC, or `None` when unparsable.
pub fn parse_iso(value: &str) -> Option<f64> {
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
    Some(days_from_civil(y, mo, d) as f64 * 86_400.0 + (h * 3600 + mi * 60) as f64 + s)
}

/// Seconds elapsed since an RFC3339/ISO timestamp, or `None` when unparsable.
pub fn parse_iso_age_seconds(value: &str) -> Option<f64> {
    let epoch = parse_iso(value)?;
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

pub fn run_owned(args: Vec<String>, timeout_s: u64) -> CmdOut {
    run_with_input(args, None, Duration::from_secs(timeout_s.max(1)))
}

fn failed(message: impl Into<String>) -> CmdOut {
    CmdOut {
        code: 1,
        stdout: String::new(),
        stderr: message.into(),
    }
}

/// Run a command to completion, optionally writing `input` to its stdin.
///
/// The child gets its own process group. When `timeout` passes, the whole group is killed and the
/// call returns `code = 1`, so a hung helper (for example a wedged Docker daemon) can never block
/// a pass.
pub fn run_with_input(args: Vec<String>, input: Option<String>, timeout: Duration) -> CmdOut {
    let Some(program) = args.first() else {
        return failed("empty command");
    };
    let mut command = Command::new(program);
    command
        .args(&args[1..])
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return failed(e.to_string()),
    };
    if let Some(text) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());

    let deadline = Instant::now() + timeout;
    let mut nap = Duration::from_millis(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => break None,
            Ok(None) => {
                std::thread::sleep(nap);
                nap = (nap * 2).min(Duration::from_millis(25));
            }
            Err(e) => return failed(e.to_string()),
        }
    };
    let Some(status) = status else {
        #[cfg(unix)]
        crate::actions::send_signal(-(child.id() as i32), 9);
        let _ = child.kill();
        let _ = child.wait();
        return failed(format!(
            "{program} timed out after {}s",
            timeout.as_secs().max(1)
        ));
    };
    // A background grandchild can keep the pipes open after the command itself has exited, so
    // reading is bounded too.
    let grace = Duration::from_secs(2);
    CmdOut {
        code: status.code().unwrap_or(1),
        stdout: stdout.recv_timeout(grace).unwrap_or_default(),
        stderr: stderr.recv_timeout(grace).unwrap_or_default(),
    }
}

fn drain<R: std::io::Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    rx
}

/// Find a command-line tool by name.
///
/// Apps opened from Finder or launchd get a minimal `PATH`, so the usual install folders are
/// searched after `PATH`.
pub fn find_tool(name: &str) -> Option<PathBuf> {
    let home = home_dir();
    let path_dirs = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default();
    let usual = [
        home.join(".local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        home.join(".bun/bin"),
        home.join(".cargo/bin"),
        home.join(".npm-global/bin"),
        home.join(".opencode/bin"),
        home.join(".grok/bin"),
        home.join(".docker/bin"),
        home.join(".orbstack/bin"),
        PathBuf::from("/Applications/Docker.app/Contents/Resources/bin"),
        PathBuf::from("/usr/bin"),
    ];
    path_dirs
        .into_iter()
        .chain(usual)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Create one of supadog's own directories and keep it private (`0700`).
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

pub(crate) fn set_file_mode(path: &Path, _mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(_mode));
    }
}

/// Create a missing parent directory privately. An existing directory is left exactly as it is:
/// it may be the user's home folder or another tool's config folder.
fn ensure_parent(path: &Path) -> std::io::Result<()> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() && !parent.exists() => {
            set_dir_mode(parent, 0o700)
        }
        _ => Ok(()),
    }
}

/// Replace `path` atomically with `body`, created with `mode` from the first byte.
fn atomic_write(path: &Path, body: &str, mode: u32) -> std::io::Result<()> {
    ensure_parent(path)?;
    // Write through a symlink (common for dotfiles) instead of replacing the link itself.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".supadog-tmp.{}", std::process::id()));
    let tmp = target.with_file_name(name);
    let _ = fs::remove_file(&tmp);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }
    let written = options.open(&tmp).and_then(|mut file| {
        file.write_all(body.as_bytes())?;
        file.sync_all()
    });
    set_file_mode(&tmp, mode);
    let result = written.and_then(|_| fs::rename(&tmp, &target));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Atomically write private (`0600`) JSON, reporting failures to the caller.
pub fn try_atomic_write_json(path: &Path, data: &Value) -> std::io::Result<()> {
    let body = serde_json::to_string_pretty(data)? + "\n";
    atomic_write(path, &body, 0o600)
}

/// Best-effort form of [`try_atomic_write_json`] for snapshots that are rewritten every pass.
pub fn atomic_write_json(path: &Path, data: &Value) {
    let _ = try_atomic_write_json(path, data);
}

/// Atomically rewrite a config file that belongs to another tool, keeping its permissions.
pub fn rewrite_foreign_file(path: &Path, body: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or(0o600)
    };
    #[cfg(not(unix))]
    let mode = 0o600;
    atomic_write(path, body, mode)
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
    // The graphs and the recommended limits read this, so keep days of it: a line is about 120
    // bytes, twice a minute.
    rotate(path, 2 * 1024 * 1024, 10_000);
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
    fn commands_time_out_instead_of_blocking() {
        let started = Instant::now();
        // The background child inherits the pipes, which used to keep the reader alive.
        let out = run(&["/bin/sh", "-c", "sleep 30 & sleep 30"], 1);
        assert_eq!(out.code, 1);
        assert!(out.stderr.contains("timed out"), "{}", out.stderr);
        assert!(started.elapsed() < Duration::from_secs(8));
    }

    #[test]
    fn commands_receive_stdin_and_return_output() {
        let out = run_with_input(
            vec!["/bin/cat".into()],
            Some("hello".into()),
            Duration::from_secs(5),
        );
        assert_eq!((out.code, out.stdout.as_str()), (0, "hello"));
        assert_eq!(run(&["/bin/sh", "-c", "exit 3"], 5).code, 3);
    }

    #[cfg(unix)]
    #[test]
    fn writes_never_change_permissions_of_existing_folders() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = crate::config::tempfile_dir::TempDir::new();
        fs::set_permissions(&dir.path, fs::Permissions::from_mode(0o750)).unwrap();

        let file = dir.path.join("state.json");
        try_atomic_write_json(&file, &serde_json::json!({"a": 1})).unwrap();
        assert_eq!(
            mode(&dir.path),
            0o750,
            "an existing folder is not ours to chmod"
        );
        assert_eq!(mode(&file), 0o600);

        let foreign = dir.path.join("other-tool.json");
        fs::write(&foreign, "{}").unwrap();
        fs::set_permissions(&foreign, fs::Permissions::from_mode(0o644)).unwrap();
        rewrite_foreign_file(&foreign, "{\"b\":2}").unwrap();
        assert_eq!(mode(&foreign), 0o644);

        let nested = dir.path.join("new/inner.json");
        try_atomic_write_json(&nested, &serde_json::json!({})).unwrap();
        assert_eq!(mode(nested.parent().unwrap()), 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn writes_go_through_symlinks() {
        let dir = crate::config::tempfile_dir::TempDir::new();
        let real = dir.path.join("real.json");
        let link = dir.path.join("link.json");
        fs::write(&real, "{}").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        rewrite_foreign_file(&link, "{\"c\":3}").unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(read_json(&real).unwrap()["c"], 3);
    }

    #[test]
    fn write_failures_are_reported() {
        let dir = crate::config::tempfile_dir::TempDir::new();
        let blocker = dir.path.join("file");
        fs::write(&blocker, "x").unwrap();
        assert!(
            try_atomic_write_json(&blocker.join("child.json"), &serde_json::json!({})).is_err()
        );
    }

    #[test]
    fn truncate_behaviour() {
        assert_eq!(truncate("a  b   c", 100), "a b c");
        assert!(truncate("hello world", 5).ends_with('…'));
    }
}
