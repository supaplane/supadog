//! Install/uninstall the supadog daemon (launchd on macOS, systemd on Linux).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::config::cfg_i64;
use crate::util::{ensure_dir, home_dir, run};

pub const LABEL: &str = "io.supaplane.supadog";
pub const SERVER_LABEL: &str = "io.supaplane.supadog.server";

pub fn launch_agent_dir() -> PathBuf {
    home_dir().join("Library/LaunchAgents")
}
pub fn systemd_dir() -> PathBuf {
    home_dir().join(".config/systemd/user")
}
pub fn install_root() -> PathBuf {
    home_dir().join(".local/share/supadog")
}
pub fn launch_agent_path(label: &str) -> PathBuf {
    launch_agent_dir().join(format!("{label}.plist"))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn plist_xml(label: &str, args: &[String], cfg: &Value, keep_alive: bool) -> String {
    let state = home_dir().join(".local/state/supadog");
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n");
    out.push_str(&format!(
        "\t<key>Label</key>\n\t<string>{}</string>\n",
        xml_escape(label)
    ));
    out.push_str("\t<key>ProgramArguments</key>\n\t<array>\n");
    for a in args {
        out.push_str(&format!("\t\t<string>{}</string>\n", xml_escape(a)));
    }
    out.push_str("\t</array>\n");
    out.push_str("\t<key>RunAtLoad</key>\n\t<true/>\n");
    if keep_alive {
        out.push_str("\t<key>KeepAlive</key>\n\t<true/>\n");
    } else {
        out.push_str(&format!(
            "\t<key>StartInterval</key>\n\t<integer>{}</integer>\n",
            cfg_i64(&cfg["daemon"], &["start_interval_seconds"], 30)
        ));
    }
    out.push_str("\t<key>Nice</key>\n\t<integer>10</integer>\n");
    out.push_str("\t<key>ProcessType</key>\n\t<string>Background</string>\n");
    out.push_str("\t<key>LowPriorityIO</key>\n\t<true/>\n");
    out.push_str("\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>PATH</key>\n\t\t<string>/usr/bin:/bin:/usr/sbin:/sbin:/usr/local/bin:/opt/homebrew/bin</string>\n\t</dict>\n");
    out.push_str(&format!(
        "\t<key>StandardOutPath</key>\n\t<string>{}</string>\n",
        xml_escape(
            &state
                .join(format!("launchd-{label}.out.log"))
                .to_string_lossy()
        )
    ));
    out.push_str(&format!(
        "\t<key>StandardErrorPath</key>\n\t<string>{}</string>\n",
        xml_escape(
            &state
                .join(format!("launchd-{label}.err.log"))
                .to_string_lossy()
        )
    ));
    out.push_str("</dict>\n</plist>\n");
    out
}

pub fn systemd_service(binary: &Path) -> String {
    format!(
        "[Unit]\nDescription=supadog watchdog\n\n[Service]\nType=oneshot\nExecStart={} check\n",
        binary.display()
    )
}

pub fn systemd_timer(cfg: &Value) -> String {
    format!(
        "[Unit]\nDescription=supadog timer\n\n[Timer]\nOnBootSec=20s\nOnUnitActiveSec={}s\n\n[Install]\nWantedBy=timers.target\n",
        cfg_i64(&cfg["daemon"], &["start_interval_seconds"], 30)
    )
}

fn launchctl_cmd(args: &[String]) -> Vec<String> {
    let mut owned = Vec::with_capacity(args.len() + 1);
    owned.push("launchctl".to_string());
    owned.extend(args.iter().cloned());
    owned
}

fn launchctl(args: &[String]) -> (i32, String) {
    let owned = launchctl_cmd(args);
    let refs: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
    let out = crate::util::run(&refs, 15);
    (
        out.code,
        if out.stderr.is_empty() {
            out.stdout
        } else {
            out.stderr
        },
    )
}

fn gui_domain() -> String {
    #[cfg(unix)]
    unsafe {
        unsafe extern "C" {
            fn getuid() -> u32;
        }
        format!("gui/{}", getuid())
    }
    #[cfg(not(unix))]
    "gui/0".to_string()
}

/// Binary the agents run. Install copies the current executable when available.
pub fn installed_binary() -> PathBuf {
    install_root().join("supadog")
}

pub fn install_service(cfg: &Value, with_server: bool) -> Value {
    let dest = install_root();
    ensure_dir(&dest);
    let binary = installed_binary();
    if let Ok(exe) = std::env::current_exe() {
        let same = exe == binary
            || match (std::fs::canonicalize(&exe), std::fs::canonicalize(&binary)) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            };
        if !same {
            let _ = std::fs::copy(&exe, &binary);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755));
    }
    let bin_dir = home_dir().join(".local/bin");
    ensure_dir(&bin_dir);
    let link = bin_dir.join("supadog");
    let _ = std::fs::remove_file(&link);
    #[cfg(unix)]
    {
        let _ = std::os::unix::fs::symlink(&binary, &link);
    }
    let mut results: Vec<Value> = Vec::new();
    if cfg!(target_os = "macos") {
        let domain = gui_domain();
        for (label, args, keep_alive) in [
            (
                LABEL,
                vec![binary.to_string_lossy().into_owned(), "check".to_string()],
                false,
            ),
            (
                SERVER_LABEL,
                vec![binary.to_string_lossy().into_owned(), "serve".to_string()],
                true,
            ),
        ] {
            let path = launch_agent_path(label);
            if label == SERVER_LABEL && !with_server {
                let _ = launchctl(&["bootout".into(), format!("{domain}/{label}")]);
                let _ = std::fs::remove_file(&path);
                continue;
            }
            ensure_dir(&launch_agent_dir());
            let _ = std::fs::write(&path, plist_xml(label, &args, cfg, keep_alive));
            let _ = launchctl(&["bootout".into(), format!("{domain}/{label}")]);
            let (rc, msg) = launchctl(&[
                "bootstrap".into(),
                domain.clone(),
                path.to_string_lossy().into_owned(),
            ]);
            results.push(
                json!({"label": label, "code": rc, "detail": crate::util::truncate(&msg, 160)}),
            );
            let _ = launchctl(&["enable".into(), format!("{domain}/{label}")]);
            let _ = launchctl(&[
                "kickstart".into(),
                "-k".to_string(),
                format!("{domain}/{label}"),
            ]);
        }
    } else {
        ensure_dir(&systemd_dir());
        let _ = std::fs::write(
            systemd_dir().join("supadog.service"),
            systemd_service(&binary),
        );
        let _ = std::fs::write(systemd_dir().join("supadog.timer"), systemd_timer(cfg));
        if with_server {
            let server_unit = format!(
                "[Unit]\nDescription=supadog read-only API\n\n[Service]\nExecStart={} serve\nRestart=on-failure\n\n[Install]\nWantedBy=default.target\n",
                binary.display()
            );
            let _ = std::fs::write(systemd_dir().join("supadog-server.service"), server_unit);
        } else {
            let _ = std::fs::remove_file(systemd_dir().join("supadog-server.service"));
        }
        let _ = run(&["systemctl", "--user", "daemon-reload"], 10);
        let out = run(
            &["systemctl", "--user", "enable", "--now", "supadog.timer"],
            10,
        );
        results.push(json!({"label": "supadog.timer", "code": out.code, "detail": crate::util::truncate(&out.stderr, 160)}));
    }
    json!({"installed_at": dest.to_string_lossy(), "launcher": binary.to_string_lossy(), "link": link.to_string_lossy(), "results": results, "with_server": with_server})
}

pub fn uninstall_service() -> Vec<Value> {
    let mut results = Vec::new();
    if cfg!(target_os = "macos") {
        let domain = gui_domain();
        for label in [LABEL, SERVER_LABEL] {
            let (rc, _) = launchctl(&["bootout".into(), format!("{domain}/{label}")]);
            let _ = std::fs::remove_file(launch_agent_path(label));
            results.push(json!({"label": label, "code": rc}));
        }
    } else {
        let out = run(
            &["systemctl", "--user", "disable", "--now", "supadog.timer"],
            10,
        );
        results.push(json!({"label": "supadog.timer", "code": out.code}));
    }
    results
}

pub fn service_status() -> Vec<Value> {
    if cfg!(target_os = "macos") {
        let domain = gui_domain();
        [LABEL, SERVER_LABEL].iter().map(|label| {
            let (rc, msg) = launchctl(&["print".into(), format!("{domain}/{label}")]);
            json!({"label": label, "loaded": rc == 0, "detail": if rc == 0 { String::new() } else { crate::util::truncate(&msg, 120) }})
        }).collect()
    } else {
        let out = run(&["systemctl", "--user", "is-active", "supadog.timer"], 10);
        vec![
            json!({"label": "supadog.timer", "loaded": out.code == 0 && out.stdout.trim() == "active", "detail": out.stdout.trim()}),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_config;

    #[test]
    fn launchctl_command_is_prefixed() {
        let cmd = launchctl_cmd(&["bootstrap".into(), "gui/501".into(), "x.plist".into()]);
        assert_eq!(cmd, vec!["launchctl", "bootstrap", "gui/501", "x.plist"]);
    }

    #[test]
    fn plist_labels_and_intervals() {
        let cfg = default_config();
        let watchdog = plist_xml(LABEL, &["/bin/supadog".into(), "check".into()], &cfg, false);
        assert!(watchdog.contains("<string>io.supaplane.supadog</string>"));
        assert!(watchdog.contains("<key>StartInterval</key>"));
        assert!(watchdog.contains("<integer>30</integer>"));
        assert!(!watchdog.contains("KeepAlive"));
        let server = plist_xml(
            SERVER_LABEL,
            &["/bin/supadog".into(), "serve".into()],
            &cfg,
            true,
        );
        assert!(server.contains("<string>io.supaplane.supadog.server</string>"));
        assert!(server.contains("<key>KeepAlive</key>"));
        let timer = systemd_timer(&cfg);
        assert!(timer.contains("OnUnitActiveSec=30s"));
    }
}
