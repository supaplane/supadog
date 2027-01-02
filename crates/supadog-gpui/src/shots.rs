//! Draws every page off screen from made-up data, in both themes, and fails when one is blank. It
//! leaves the pictures and the data in the folder, so the real app can open the same machine:
//!
//! ```sh
//! cargo run -p supadog-gpui --features shots -- --shots /tmp/shots
//! SUPADOG_SNAPSHOT_ONLY=1 SUPADOG_CONFIG_DIR=/tmp/shots/data SUPADOG_STATE_DIR=/tmp/shots/data \
//!     cargo run -p supadog-gpui
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::*;
use serde_json::{Value, json};
use supadog_core::util::iso_from_epoch;

use crate::model::Look;
use crate::shell::Shell;
use crate::{Commands, Tray, platform, ui};

fn workload(harness: &str, title: &str, rss_mb: f64, cpu: f64, processes: u32) -> Value {
    let shared = title.contains("shared");
    json!({
        "kind": if harness.is_empty() { "app" } else { "chat" },
        "harness": if harness.is_empty() { "app" } else { harness },
        "id": format!("{harness}-{title}"), "title": title,
        "shared": shared, "state": if cpu > 3. { "busy" } else { "idle" },
        "worktree": "/Users/sam/code/storefront", "attribution": if shared { "shared-pool" } else { "process-tree" },
        "rss_mb": rss_mb, "rss_bytes": rss_mb * 1048576., "cpu": cpu,
        "process_count": processes, "stuck": 0, "zombie": 0,
    })
}

fn chat(harness: &str, title: &str, folder: &str, rss_mb: Option<f64>, age: i64) -> Value {
    json!({
        "harness": harness, "id": format!("{harness}-{title}"), "title": title,
        "state": if age < 300 { "busy" } else { "idle" },
        "worktree": format!("/Users/sam/code/{folder}"),
        "rss_mb": rss_mb, "rss_bytes": rss_mb.map(|v| v * 1048576.),
        "shared_pool": rss_mb.is_none(),
        "updated_at": iso_from_epoch((platform::now() - age) as f64),
    })
}

/// A smooth, repeatable stand-in for a reading that moves.
fn wave(i: usize, base: f64, swing: f64) -> f64 {
    let t = i as f64;
    base + swing * ((t / 17.).sin() * 0.6 + (t / 5.3).sin() * 0.25 + (t * 1.7).sin() * 0.15)
}

/// The agents' own IDs of two chats.
const CHECKOUT: &str = "3f0c2a10-5b7e-4c1d-9a2b-0123456789ab";
const LOGIN: &str = "7be41d52-0c6f-4e83-8f15-ba9876543210";

/// Made-up processes that add up to each program, and what they send and receive.
fn breakdown(workloads: &Value) -> (Value, Value) {
    let shape = |title: &str| -> &[(usize, &str, f64)] {
        // Its parent's place in the list, its name, and its part of the whole.
        match title {
            "T3 Code shared server" => &[
                (0, "T3 Code", 0.08),
                (0, "node server.mjs", 0.15),
                (1, "claude", 0.17),
                (2, "zsh", 0.01),
                (3, "node vite.js", 0.09),
                (1, "codex", 0.12),
                (1, "claude", 0.14),
                (6, "cargo", 0.02),
                (7, "rustc", 0.11),
                (0, "T3 Code Helper (Renderer)", 0.05),
            ],
            "Google Chrome" => &[
                (0, "Google Chrome", 0.2),
                (0, "Google Chrome Helper (Renderer)", 0.3),
                (0, "Google Chrome Helper (GPU)", 0.25),
                (0, "Google Chrome Helper (Renderer)", 0.2),
            ],
            _ => &[
                (0, "claude", 0.5),
                (0, "zsh", 0.02),
                (1, "node next/cli.js", 0.38),
                (0, "caffeinate", 0.1),
            ],
        }
    };
    let (mut groups, mut rates, mut next) = (Vec::new(), serde_json::Map::new(), 4100);
    for w in workloads.as_array().into_iter().flatten() {
        let title = w["title"].as_str().unwrap_or("");
        let (mb, cpu) = (
            w["rss_mb"].as_f64().unwrap_or(0.),
            w["cpu"].as_f64().unwrap_or(0.),
        );
        let count = w["process_count"].as_u64().unwrap_or(1) as usize;
        let known = shape(title);
        let known = &known[..known.len().min(count)];
        let first = next;
        // The agent each process belongs to: itself, or its parent's.
        let mut agents: Vec<Option<(&str, Option<&str>)>> = Vec::new();
        for (i, (parent, name, _)) in known.iter().enumerate() {
            let agent = match *name {
                "claude" if title.starts_with("T3") && i > 5 => Some(("claude", Some(LOGIN))),
                "claude" => Some(("claude", Some(CHECKOUT))),
                "codex" => Some(("codex", None)),
                _ if i > 0 => agents[*parent],
                _ => None,
            };
            agents.push(agent);
        }
        let small = 1. - known.iter().map(|(_, _, part)| part).sum::<f64>();
        let processes: Vec<Value> = (0..count.max(1))
            .map(|i| {
                let (parent, name, part) = known.get(i).copied().unwrap_or((
                    0,
                    "node worker.js",
                    small / (count - known.len()).max(1) as f64,
                ));
                let pid = first + i;
                if i < 3 && mb > 800. {
                    let speed = mb * cpu * 9. / (i + 1) as f64;
                    rates.insert(pid.to_string(), json!([speed, speed / 7.]));
                }
                let (agent, session) = agents.get(i).copied().flatten().unzip();
                json!({ "agent": agent, "session": session.flatten(), "pid": pid, "ppid": if i == 0 { 1 } else { first + parent }, "name": name,
                        "cpu": cpu * part, "rss_mb": mb * part, "age": 7400usize.saturating_sub(83 * i),
                        "stuck": title == "iOS Simulator" && i % 3 == 1, "zombie": false })
            })
            .collect();
        next += count + 7;
        groups.push(json!({ "kind": w["kind"], "id": w["id"], "processes": processes }));
    }
    (json!({ "groups": groups }), rates.into())
}

/// What ran over the last day: what runs now, more or less busy, and an export that has ended.
fn write_history(dir: &Path, workloads: &Value, processes: &Value) -> std::io::Result<()> {
    let folder = dir.join("history");
    std::fs::create_dir_all(&folder)?;
    let (now, groups) = (platform::now(), processes["groups"].as_array().cloned());
    let groups = groups.unwrap_or_default();
    let mut days: std::collections::BTreeMap<String, String> = Default::default();
    for minute in (0..1440i64).rev().filter(|m| *m < 360 || m % 5 == 0) {
        let busy = wave(minute as usize, 1., 0.5);
        let mut programs: Vec<Value> = groups
            .iter()
            .zip(workloads.as_array().into_iter().flatten())
            .map(|(g, w)| {
                let part = |v: &Value, by: f64| (v.as_f64().unwrap_or(0.) * by * 10.).round() / 10.;
                let rows: Vec<Value> = g["processes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(10)
                    .map(|p| {
                        json!([p["pid"], p["name"], part(&p["cpu"], busy), part(&p["rss_mb"], 1.),
                               p["agent"], p["session"]])
                    })
                    .collect();
                json!({"kind": w["kind"], "id": w["id"], "title": w["title"], "harness": w["harness"],
                       "cpu": part(&w["cpu"], busy), "mb": w["rss_mb"], "count": w["process_count"], "rows": rows})
            })
            .collect();
        if (20..50).contains(&minute) {
            programs.push(json!({"kind": "app", "id": "app-HandBrake", "title": "HandBrake", "harness": "app",
                "cpu": 640., "mb": 1630., "count": 2,
                "rows": [[9001, "HandBrake", 4., 210., null, null], [9002, "HandBrakeCLI", 636., 1420., null, null]]}));
            let t3 = programs[0]["rows"]
                .as_array_mut()
                .expect("the server has rows");
            t3.push(json!([9100, "node playwright", 88., 940., "claude", LOGIN]));
        }
        let at = now - minute * 60;
        let day = iso_from_epoch(at as f64)[..10].to_string();
        *days.entry(day).or_default() +=
            &(json!({"at": at, "programs": programs}).to_string() + "\n");
    }
    for (day, lines) in days {
        std::fs::write(folder.join(day + ".jsonl"), lines)?;
    }
    Ok(())
}

/// A week of answers from a handful of chats.
fn tokens() -> Value {
    let chats = [
        (
            "claude",
            CHECKOUT,
            "Rework the checkout flow",
            "storefront",
            "claude-opus-5-6",
            5,
        ),
        (
            "claude",
            LOGIN,
            "Fix flaky login test",
            "accounts",
            "claude-opus-5-6",
            4,
        ),
        (
            "codex",
            "c1",
            "Review the payments branch",
            "payments",
            "gpt-5.5-codex",
            3,
        ),
        (
            "opencode",
            "o1",
            "Move the API to Hono",
            "api",
            "moonshotai/kimi-k3",
            3,
        ),
        (
            "muse",
            "m1",
            "Add dark mode to the email templates",
            "mailer",
            "muse-wonder-1.0",
            2,
        ),
        (
            "claude",
            "c9",
            "Write release notes",
            "storefront",
            "claude-haiku-5-5",
            1,
        ),
    ];
    let now = platform::now();
    let mut uses = Vec::new();
    for minute in (0..7 * 1440usize).rev() {
        // People sleep, and chats come and go.
        let awake = (minute / 60) % 24 < 15;
        for (i, (.., model, share)) in chats.iter().enumerate() {
            let active = wave(minute / 7 + i * 31, 0., 1.) > 0.45 - *share as f64 * 0.12;
            if awake && active && (minute * 7 + i * 3) % 4 == 0 {
                let size = 1 + (minute * 31 + i * 17) % 23;
                uses.push(json!({"at": now - minute as i64 * 60 - 20, "chat": i, "model": model, "count": {
                    "fresh": size * 310, "cached": 42_000 + size * 2900, "output": size * 74, "answers": 1}}));
            }
        }
    }
    let chats: Vec<Value> = chats
        .iter()
        .map(|(agent, id, title, folder, ..)| {
            let t3 = (*id == LOGIN).then_some("t3-Fix flaky login test");
            json!({"agent": agent, "id": id, "title": title, "folder": format!("/Users/sam/code/{folder}"), "t3": t3})
        })
        .collect();
    json!({"chats": chats, "uses": uses})
}

/// Write a machine under some pressure into `dir`.
fn write_machine(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let now = platform::now();
    let at = |age: i64| iso_from_epoch((now - age) as f64);
    let workloads = json!([
        workload("t3", "T3 Code shared server", 4218., 38.2, 61),
        workload("claude", "Rework the checkout flow", 2140., 24.8, 14),
        workload("", "Google Chrome", 1890., 9.6, 38),
        workload("codex", "Codex shared server", 1204., 3.4, 9),
        workload("opencode", "Move the API to Hono", 866., 12.1, 7),
        workload("", "iOS Simulator", 742., 0.2, 88),
        workload("", "Docker", 690., 2.2, 12),
        workload("claude", "Write release notes", 512., 0.4, 5),
        workload("", "Xcode", 431., 0.1, 6),
        workload("cursor", "Cursor", 388., 1.1, 17),
        workload("", "Spotify", 214., 0.7, 6),
    ]);
    let sessions = json!([
        chat(
            "claude",
            "Rework the checkout flow",
            "storefront",
            Some(2140.),
            12
        ),
        chat(
            "claude",
            "Write release notes",
            "storefront",
            Some(512.),
            5400
        ),
        chat("t3", "Fix flaky login test", "accounts", None, 40),
        chat(
            "t3",
            "Add dark mode to the email templates",
            "mailer",
            None,
            1900
        ),
        chat("codex", "Review the payments branch", "payments", None, 700),
        chat("opencode", "Move the API to Hono", "api", Some(866.), 95),
        chat("ao", "Release audit", "infra", Some(180.), 9400),
    ]);
    let status = json!({
        "schema_version": 1, "observed_at": at(0), "stale_after_seconds": 120,
        "hostname": "studio", "platform": "macos", "level": "WARN",
        "reasons": ["free_pct=16.4<=18.0"],
        "metrics": {
            "memory": {
                "total_gb": 32.0, "free_pct": 16.4, "pressure_label": "warning",
                "swap_used_gb": 9.8, "swap_total_gb": 16.0,
                "vm": { "active_gb": 10.6, "inactive_gb": 7.8, "speculative_gb": 0.4, "wired_gb": 4.4,
                        "compressor_gb": 7.9, "compressed_gb": 21.3, "free_gb": 0.6 }
            },
            "cpu": { "used_pct": 15.0, "user_pct": 11.0, "system_pct": 4.0 },
            "load": { "1": 11.2, "5": 8.4, "15": 6.9, "per_core": 1.1 },
            "processes": { "total": 684, "running": 9, "stuck": 31, "zombie": 12, "sleeping": 632 },
            "cpu_count": 10
        },
        "harnesses": { "ao": "ok", "t3": "ok", "opencode": "ok", "claude": "ok", "codex": "ok" },
        "warnings": [],
        "stuck_groups": [
            { "root_label": "iOS Simulator", "root_pid": 4102, "stuck": 29, "zombie": 12,
              "rss_bytes": 209715200, "sample": ["launchd_sim", "SpringBoard"] },
            { "root_label": "simctl", "root_pid": 9911, "stuck": 2, "zombie": 0,
              "rss_bytes": 8388608, "sample": ["simctl list"] }
        ],
        "actions": [
            { "action": "kill_wedged_simulator", "reason": "29 processes stopped answering 42 min ago",
              "rss_mb": 742.0, "pid_count": 88 },
            { "action": "exit_idle_ao_session", "reason": "“Release audit” has been idle for 2 h",
              "rss_mb": 180.0, "pid_count": 6 },
            { "action": "kill_detached_ao_host", "reason": "Its chat ended 3 h ago",
              "rss_mb": 96.0, "pid_count": 2 }
        ],
        "workloads": workloads,
    });
    let (processes, network) = breakdown(&workloads);
    write_history(dir, &workloads, &processes)?;
    let runtime = json!({
        "docker_available": true, "docker_status": "Running, 3 containers",
        "containers": [
            { "id": "a1", "name": "storefront-db", "image": "postgres:17", "state": "running",
              "status": "Up 3 hours", "ports": "5432", "cpu_pct": "0.8%", "mem_usage": "212 MB",
              "mem_pct": "1.3%", "used_by": ["Rework the checkout flow"] },
            { "id": "b2", "name": "storefront-cache", "image": "redis:8", "state": "running",
              "status": "Up 3 hours", "ports": "6379", "cpu_pct": "0.2%", "mem_usage": "18 MB",
              "mem_pct": "0.1%", "used_by": [] },
            { "id": "c3", "name": "mailhog", "image": "mailhog/mailhog", "state": "exited",
              "status": "Exited (0) 2 days ago", "ports": "", "cpu_pct": "", "mem_usage": "",
              "mem_pct": "" }
        ],
        "services": [
            { "name": "PostgreSQL", "category": "Database", "pid": 812, "rss_mb": 148.0, "cpu": 0.4,
              "etime": "3-04:12:08", "stat": "Ss", "ports": [5433], "processes": 9,
              "used_by": ["Fix flaky login test", "Move the API to Hono"] },
            { "name": "Ollama", "category": "AI runtime", "pid": 990, "rss_mb": 5210.0, "cpu": 0.0,
              "etime": "02:41:19", "stat": "S", "ports": [11434], "processes": 2 },
            { "name": "Vite", "category": "Dev server", "pid": 7201, "rss_mb": 344.0, "cpu": 1.9,
              "etime": "51:02", "stat": "S", "ports": [5173], "processes": 3,
              "owner": "Rework the checkout flow" }
        ]
    });
    let beats: Vec<Value> = (0..300)
        .map(|i| {
            let together = wave(i, 0., 26.) + if (180..215).contains(&i) { 32. } else { 0. };
            let cores: Vec<f64> = (0..10)
                .map(|c| (together + wave(i + c * 23, 48. - c as f64 * 3.5, 14.)).clamp(1., 100.))
                .collect();
            let cpu = cores.iter().sum::<f64>() / 10.;
            json!({
                "cpu_pct": cpu, "cores": cores, "free_pct": wave(i, 22. - i as f64 / 60., 5.),
                "swap_gb": 9.2 + i as f64 / 500., "load": wave(i, 9., 3.),
                "down": wave(i, 900_000., 850_000.).max(0.).powf(1.04),
                "up": wave(i + 40, 700_000., 650_000.).max(0.),
                "disk_free_gb": 212.0, "disk_total_gb": 994.0,
            })
        })
        .collect();
    // Three days, the last one with a gap while the Mac slept.
    const HISTORY: usize = 3 * 2880;
    let log: String = (0..HISTORY)
        .filter(|i| !(HISTORY - 1580..HISTORY - 1460).contains(i))
        .map(|i| {
            let free = wave(i / 4, 27., 12.) - if i > HISTORY - 280 { 8. } else { 0. };
            // Ten cores: a build every few hours.
            let build = if i % 430 < 6 { 88. } else { 0. };
            format!(
                "[{}] {} free={free:.1}% swap={:.1}/16.0GB load={:.1}/8.4/6.9 cpu={:.0}% procs=684 stuck=31 zombie=12 actions=0\n",
                at((HISTORY - i) as i64 * 30),
                if free < 18. { "WARN" } else { "OK" },
                wave(i / 9, 7., 3.),
                wave(i / 3, 9., 5.) + build,
                wave(i / 2, 42., 30.),
            )
        })
        .collect();
    let audit: String = [
        (900, "kill_stuck_simctl", "user", "simctl hung for 12 min"),
        (7300, "exit_idle_ao_session", "watchdog", "idle for 2 h"),
        (16000, "close_idle_app", "watchdog", "Firefox, unused for 5 h"),
    ]
    .iter()
    .map(|(age, action, by, reason)| {
        json!({"observed_at": at(*age), "at": at(*age), "action": action, "requested_by": by, "reason": reason})
            .to_string()
            + "\n"
    })
    .collect();
    let reclaim = |id: &str,
                   group: &str,
                   tier: &str,
                   title: &str,
                   detail: &str,
                   mb: f64,
                   blocked: Option<&str>| {
        json!({"id": id, "key": id, "group": group, "tier": tier, "title": title, "detail": detail,
               "path": null, "mb": mb, "blocked": blocked})
    };
    let disk = json!({"busy_worktrees": 3, "items": [
        reclaim("docker-build", "tool", "optional", "Docker build cache", "The next image build takes longer", 18_900., None),
        reclaim("storefront-search", "build", "optional", "storefront-search", "node_modules, target in storefront", 14_300., None),
        reclaim("xcode", "cache", "safe", "Xcode build data", "The next build of each project takes longer", 11_200., None),
        reclaim("docker-images", "tool", "optional", "Unused Docker images", "Images no container uses. Volumes and containers stay", 6_900., None),
        reclaim("npm", "cache", "safe", "npm downloads", "Downloaded again when needed", 5_100., Some("npm is running")),
        reclaim("mailer-templates", "build", "optional", "mailer-templates", "node_modules in mailer", 2_400., None),
        reclaim("homebrew", "cache", "safe", "Homebrew downloads", "Installed programs stay", 1_900., None),
        reclaim("playwright", "cache", "optional", "Playwright browsers", "Browser tests need “playwright install” afterwards", 640., None),
    ]});
    let sized = |path: &str, mb: f64| json!({"path": path, "mb": mb});
    let big = json!({
        "folders": [sized("/Users/sam/Movies/Screen recordings", 88_000.), sized("/Users/sam/code/storefront", 41_000.)],
        "files": [sized("/Users/sam/Downloads/Xcode_27.xip", 3_400.)],
    });
    let ui = json!({ "ui": { "onboarding_completed": true } });
    for (name, value) in [
        ("status.json", &status),
        (
            "workloads.json",
            &json!({"sessions": sessions, "workloads": workloads, "harnesses": status["harnesses"]}),
        ),
        ("runtime.json", &runtime),
        ("processes.json", &processes),
        ("network.json", &network),
        ("pulse.json", &json!(beats)),
        ("disk.json", &disk),
        ("big.json", &big),
        ("tokens-used.json", &tokens()),
        ("config.json", &ui),
    ] {
        std::fs::write(dir.join(name), value.to_string())?;
    }
    std::fs::write(dir.join("supadog.log"), log)?;
    std::fs::write(dir.join("audit.jsonl"), audit)
}

/// Whether a picture shows more than flat color.
fn drawn_on(image: &image::RgbaImage) -> bool {
    let mut seen = std::collections::HashSet::new();
    image.pixels().any(|pixel| {
        seen.insert(pixel.0);
        seen.len() > 20
    })
}

/// The folder after `--shots`.
pub fn requested() -> Option<PathBuf> {
    let mut args = std::env::args().skip_while(|arg| arg != "--shots");
    args.next()?;
    Some(args.next().unwrap_or_else(|| "shots".into()).into())
}

/// Click a graph on the overview, as a person would, and come back step by step.
fn check_pick(cx: &mut HeadlessAppContext, window: AnyWindowHandle, main: &Entity<ui::Main>) {
    use gpui_kit::test::{TestEventExt, TestWindowExt};
    let open = |cx: &mut HeadlessAppContext, place: &'static str, part: f32| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let graph = window.find(place).bounds();
            let at = graph.origin + point(graph.size.width * part, px(40.));
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        })
        .expect("the window is open");
        cx.run_until_parked();
    };
    let look = |cx: &mut HeadlessAppContext| cx.update(|cx| main.read(cx).shown_past());
    cx.update_window(window, |_, window, cx| {
        main.update(cx, |main, cx| {
            main.stage(
                ui::Scene::Page(crate::model::Page::Activity),
                Look::Dark,
                window,
                cx,
            )
        });
    })
    .expect("the window is open");
    cx.run_until_parked();

    open(cx, "g-cpu", 0.5);
    let (stat, moment, programs) = look(cx);
    assert_eq!(stat, Some(crate::model::Stat::Cpu));
    let (from, to) = moment.expect("the click picked a moment");
    let ago = platform::now() - from;
    assert!(to - from <= 4 && (60..240).contains(&ago), "{ago} s ago");
    assert!(programs > 5, "{programs} programs ran then");

    // Another moment in the open reading, then "Later", then back.
    open(cx, "g-cpu", 0.2);
    let earlier = look(cx).1.expect("a moment").0;
    assert!(earlier < from);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("later", cx);
    })
    .expect("the window is open");
    assert_eq!(look(cx).1.map(|m| m.0), Some(earlier + 60));
    for expected in [(true, false), (false, false)] {
        cx.update_window(window, |_, window, cx| window.press("escape", cx))
            .expect("the window is open");
        let (stat, moment, _) = look(cx);
        assert_eq!((stat.is_some(), moment.is_some()), expected);
    }
}

/// Take hold of a limit and move it, as a person would.
fn check_drag(cx: &mut HeadlessAppContext, window: AnyWindowHandle, main: &Entity<ui::Main>) {
    use gpui_kit::test::TestWindowExt;
    cx.update_window(window, |_, window, cx| {
        main.update(cx, |main, cx| {
            main.stage(ui::Scene::Setup(1), Look::Dark, window, cx)
        });
        window.render_frame(cx);
        let limits = |cx: &App| main.read(cx).shown_limits();
        let (warn, critical) = limits(cx);

        let from = window.find("warn").bounds().center();
        window.drag(from, from - point(px(0.), px(60.)), cx);
        let (dragged, same) = limits(cx);
        assert!(dragged > warn + 20. && same == critical, "{dragged} {same}");

        // Down past the other one, which holds it back.
        let from = window.find("warn").bounds().center();
        window.drag(from, from + point(px(0.), px(400.)), cx);
        assert_eq!(limits(cx), (critical + 1., critical));

        // The handle keeps the keyboard after a click.
        window.press("up", cx);
        assert_eq!(limits(cx), (critical + 2., critical));

        window.click("use-advice", cx);
        assert_eq!(limits(cx), (warn, critical), "back to what suits the Mac");
    })
    .expect("the window is open");
}

/// Draw everything into `out` and return the process's exit code. Must run on the main thread.
pub fn draw(out: &Path) -> i32 {
    let data = out.join("data");
    if let Err(error) = write_machine(&data) {
        eprintln!("could not write to {}: {error}", data.display());
        return 1;
    }
    // SAFETY: nothing else runs yet, so no other thread can be reading the environment.
    unsafe {
        for (name, value) in [
            ("SUPADOG_CONFIG_DIR", data.as_os_str()),
            ("SUPADOG_STATE_DIR", data.as_os_str()),
            ("SUPADOG_SNAPSHOT_ONLY", "1".as_ref()),
        ] {
            std::env::set_var(name, value);
        }
    }

    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(supadog_ui::Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(|cx| {
        gpui_kit::init(cx);
        supadog_ui::init(cx);
        supadog_ui::set_reduce_motion(true);
        cx.bind_keys(crate::shortcuts());
        cx.set_global(Tray(Shell::default()));
        cx.set_global(Commands(futures::channel::mpsc::unbounded().0));
    });
    let mut main = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(1080.), px(760.)), |window, cx| {
            let view = cx.new(|cx| ui::Main::new(window, cx));
            main = Some(view.clone());
            cx.new(|cx| base::Root::new(view, window, cx))
        })
        .expect("a window opens off screen")
        .into();
    let main = main.expect("the window has its view");
    cx.run_until_parked();

    cx.update_window(window, |_, window, cx| {
        main.update(cx, |main, cx| main.check_way_back(window, cx))
    })
    .expect("the window is open");
    check_drag(&mut cx, window, &main);
    check_pick(&mut cx, window, &main);

    let (mut drawn, mut blank) = (0, Vec::new());
    for look in [Look::Dark, Look::Light] {
        let theme = if look == Look::Dark { "dark" } else { "light" };
        let mut shoot = |name: String, window: AnyWindowHandle, cx: &mut HeadlessAppContext| {
            cx.run_until_parked();
            let name = format!("{name}-{theme}");
            match cx.capture_screenshot(window) {
                Ok(image) if drawn_on(&image) => {
                    drawn += 1;
                    let _ = image.save(out.join(format!("{name}.png")));
                }
                Ok(_) => blank.push(name),
                Err(error) => blank.push(format!("{name} ({error})")),
            }
        };
        for scene in ui::Scene::all() {
            cx.update_window(window, |_, window, cx| {
                main.update(cx, |main, cx| main.stage(scene, look, window, cx))
            })
            .expect("the window is open");
            shoot(scene.name(), window, &mut cx);
        }
        let popover: AnyWindowHandle = cx
            .open_window(
                size(px(ui::mini::WIDTH), px(ui::mini::HEIGHT)),
                |window, cx| {
                    let view = cx.new(|cx| ui::Mini::new(main.clone(), window, cx));
                    cx.new(|cx| base::Root::new(view, window, cx))
                },
            )
            .expect("the popover opens")
            .into();
        for (name, scene) in [
            ("popover", ui::Scene::Popover),
            ("popover-question", ui::Scene::PopoverQuestion),
        ] {
            cx.update_window(popover, |_, window, cx| {
                main.update(cx, |main, cx| main.stage(scene, look, window, cx))
            })
            .expect("the popover is open");
            shoot(name.into(), popover, &mut cx);
        }
        let _ = cx.update_window(popover, |_, window, _| window.remove_window());
    }
    println!("{drawn} pictures in {}", out.display());
    if !blank.is_empty() {
        eprintln!("not drawn: {}", blank.join(", "));
    }
    i32::from(!blank.is_empty())
}
