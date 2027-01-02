//! `supadog mcp`: a read-only MCP server, and one-click setup in the user's AI tools.
//!
//! Setup goes through each tool's own `mcp add` and `mcp remove` commands. Those tools rewrite
//! their config files while they run, so editing the files behind their back could lose the user's
//! settings. Only Cursor, and removal from OpenCode, need a direct edit.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::util::{
    find_tool, read_json, rewrite_foreign_file, run_owned, run_with_input, truncate,
};

/// How to add or remove the server in one tool.
enum Setup {
    /// The tool's own commands. `{bin}` stands for the supadog binary.
    Commands {
        add: &'static [&'static str],
        remove: Option<&'static [&'static str]>,
    },
    /// Edit the tool's JSON config.
    Json,
    /// The tool has no way for another program to add a server.
    Manual,
}

struct Tool {
    id: &'static str,
    name: &'static str,
    cli: Option<&'static str>,
    /// Config file, relative to the home folder.
    config: &'static str,
    /// Where servers are listed in that file.
    servers: &'static [&'static [&'static str]],
    /// Files or folders that show the tool is in use, relative to the home folder.
    traces: &'static [&'static str],
    setup: Setup,
}

const REMOVE: Option<&'static [&'static str]> = Some(&["mcp", "remove", "supadog"]);
const ADD_AFTER_DASHES: &[&str] = &["mcp", "add", "supadog", "--", "{bin}", "mcp"];

const TOOLS: &[Tool] = &[
    Tool {
        id: "claude",
        name: "Claude Code",
        cli: Some("claude"),
        config: ".claude.json",
        servers: &[&["mcpServers"]],
        traces: &[".claude.json"],
        setup: Setup::Commands {
            add: &[
                "mcp", "add", "--scope", "user", "supadog", "--", "{bin}", "mcp",
            ],
            remove: Some(&["mcp", "remove", "--scope", "user", "supadog"]),
        },
    },
    Tool {
        id: "codex",
        name: "Codex",
        cli: Some("codex"),
        config: ".codex/config.toml",
        servers: &[],
        traces: &[".codex/config.toml"],
        setup: Setup::Commands {
            add: ADD_AFTER_DASHES,
            remove: REMOVE,
        },
    },
    Tool {
        id: "muse",
        name: "Muse Code",
        cli: Some("muse"),
        config: ".config/muse/settings.json",
        servers: &[&["mcpServers"]],
        traces: &[".config/muse"],
        setup: Setup::Commands {
            add: ADD_AFTER_DASHES,
            remove: REMOVE,
        },
    },
    Tool {
        id: "opencode",
        name: "OpenCode",
        cli: Some("opencode"),
        config: ".config/opencode/opencode.json",
        servers: &[&["mcp", "servers"], &["mcp"]],
        traces: &[".config/opencode"],
        setup: Setup::Commands {
            add: &["mcp", "add", "--global", "supadog", "--", "{bin}", "mcp"],
            remove: None,
        },
    },
    Tool {
        id: "cursor",
        name: "Cursor",
        cli: None,
        config: ".cursor/mcp.json",
        servers: &[&["mcpServers"]],
        traces: &[".cursor"],
        setup: Setup::Json,
    },
    Tool {
        id: "antigravity",
        name: "Antigravity",
        cli: Some("agy"),
        config: ".gemini/config/mcp_config.json",
        servers: &[&["mcpServers"]],
        traces: &[".gemini/config"],
        setup: Setup::Commands {
            add: &["mcp", "add", "supadog", "{bin}", "mcp"],
            remove: REMOVE,
        },
    },
    Tool {
        id: "grok",
        name: "Grok Build",
        cli: Some("grok"),
        config: ".grok/config.toml",
        servers: &[],
        traces: &[".grok/config.toml"],
        setup: Setup::Commands {
            add: &["mcp", "add", "supadog", "{bin}", "--", "mcp"],
            remove: REMOVE,
        },
    },
    Tool {
        id: "copilot",
        name: "Copilot CLI",
        cli: Some("copilot"),
        config: ".copilot/mcp-config.json",
        servers: &[&["mcpServers"]],
        traces: &[".copilot"],
        setup: Setup::Commands {
            add: ADD_AFTER_DASHES,
            remove: REMOVE,
        },
    },
    Tool {
        id: "droid",
        name: "Droid",
        cli: Some("droid"),
        config: ".factory/mcp.json",
        servers: &[&["mcpServers"]],
        traces: &[".factory"],
        setup: Setup::Commands {
            add: &["mcp", "add", "supadog", "{bin}", "mcp"],
            remove: REMOVE,
        },
    },
    Tool {
        id: "amp",
        name: "Amp",
        cli: Some("amp"),
        config: ".config/amp/settings.json",
        servers: &[&["amp.mcpServers"]],
        traces: &[".config/amp"],
        setup: Setup::Commands {
            add: ADD_AFTER_DASHES,
            remove: REMOVE,
        },
    },
    Tool {
        id: "pi",
        name: "Pi",
        cli: Some("pi"),
        config: ".pi/agent/mcp.json",
        servers: &[&["mcpServers"]],
        traces: &[".pi/agent"],
        setup: Setup::Commands {
            add: ADD_AFTER_DASHES,
            remove: REMOVE,
        },
    },
    Tool {
        id: "t3",
        name: "T3 Code",
        cli: None,
        config: "",
        servers: &[],
        traces: &[".t3/userdata"],
        setup: Setup::Manual,
    },
];

/// One AI tool, as shown in the setup list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpTarget {
    pub id: String,
    pub name: String,
    /// The tool looks installed on this machine.
    pub detected: bool,
    pub installed: bool,
    pub automatic: bool,
    pub note: String,
}

fn servers_mut<'a>(doc: &'a mut Value, path: &[&str]) -> Option<&'a mut Value> {
    path.iter().try_fold(doc, |v, key| v.get_mut(*key))
}

fn has_server(tool: &Tool, home: &Path) -> bool {
    let path = home.join(tool.config);
    if tool.config.ends_with(".toml") {
        return std::fs::read_to_string(path)
            .map(|text| {
                text.lines()
                    .any(|l| l.trim().starts_with("[mcp_servers.supadog"))
            })
            .unwrap_or(false);
    }
    let Some(mut doc) = read_json(&path) else {
        return false;
    };
    tool.servers
        .iter()
        .any(|at| servers_mut(&mut doc, at).is_some_and(|s| s.get("supadog").is_some()))
}

/// The AI tools on this machine, those in use first.
pub fn detect_mcp_targets(home: &Path) -> Vec<McpTarget> {
    let mut targets: Vec<McpTarget> = TOOLS
        .iter()
        .map(|tool| {
            let has_cli = tool.cli.is_some_and(|cli| find_tool(cli).is_some());
            let in_use = tool.traces.iter().any(|t| home.join(t).exists());
            let automatic = match tool.setup {
                Setup::Commands { .. } => has_cli,
                Setup::Json => true,
                Setup::Manual => false,
            };
            let note = match &tool.setup {
                Setup::Manual => {
                    "Add it in T3 Code's MCP settings: command `supadog`, argument `mcp`".into()
                }
                _ => format!("~/{}", tool.config),
            };
            McpTarget {
                id: tool.id.into(),
                name: tool.name.into(),
                detected: has_cli || in_use,
                installed: has_server(tool, home),
                automatic,
                note,
            }
        })
        .collect();
    targets.sort_by_key(|t| !t.detected);
    targets
}

/// Ask a supadog binary to start its MCP server and introduce itself.
pub fn answers_mcp(bin: &Path) -> bool {
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});
    let out = run_with_input(
        vec![bin.to_string_lossy().into_owned(), "mcp".into()],
        Some(format!("{hello}\n")),
        Duration::from_secs(5),
    );
    out.stdout.lines().any(|line| {
        serde_json::from_str::<Value>(line)
            .is_ok_and(|v| v["result"]["serverInfo"]["name"] == "supadog")
    })
}

/// Find a supadog command-line binary that can serve MCP, preferring the installed copy.
pub fn find_mcp_binary() -> Result<PathBuf, String> {
    let installed = crate::install::installed_binary();
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("supadog")));
    let mut outdated = false;
    for bin in [Some(installed), find_tool("supadog"), sibling]
        .into_iter()
        .flatten()
        .filter(|b| b.exists())
    {
        if answers_mcp(&bin) {
            return Ok(bin);
        }
        outdated = true;
    }
    Err(if outdated {
        "The installed supadog command is too old for MCP. Run `supadog install` from this version, then try again".into()
    } else {
        "The supadog command is not installed. Run `supadog install`, then try again".into()
    })
}

fn edit_json(
    path: &Path,
    edit: impl FnOnce(&mut Value) -> Result<(), String>,
) -> Result<(), String> {
    let mut doc = if path.exists() {
        read_json(path).ok_or_else(|| {
            format!(
                "{} is not plain JSON, so it was not changed",
                path.display()
            )
        })?
    } else {
        json!({})
    };
    edit(&mut doc)?;
    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())? + "\n";
    rewrite_foreign_file(path, &text).map_err(|e| format!("Could not save {}: {e}", path.display()))
}

fn run_tool(tool: &Tool, args: &[&str], bin: &str) -> Result<(), String> {
    let cli = tool
        .cli
        .and_then(find_tool)
        .ok_or_else(|| format!("{} is not installed", tool.name))?;
    let mut command = vec![cli.to_string_lossy().into_owned()];
    command.extend(args.iter().map(|a| a.replace("{bin}", bin)));
    let out = run_owned(command, 40);
    if out.code == 0 {
        return Ok(());
    }
    let said = if out.stderr.trim().is_empty() {
        &out.stdout
    } else {
        &out.stderr
    };
    Err(format!("{} said: {}", tool.name, truncate(said, 200)))
}

fn tool(id: &str) -> Result<&'static Tool, String> {
    TOOLS
        .iter()
        .find(|t| t.id == id)
        .ok_or_else(|| format!("unknown tool: {id}"))
}

/// Add the supadog MCP server to one tool, and check that it is really there afterwards.
pub fn install_mcp_target(home: &Path, id: &str, bin: &str) -> Result<String, String> {
    let tool = tool(id)?;
    match &tool.setup {
        Setup::Manual => return Err(format!("{} has to be set up by hand", tool.name)),
        Setup::Commands { .. } if has_server(tool, home) => {}
        Setup::Commands { add, .. } => run_tool(tool, add, bin)?,
        Setup::Json => edit_json(&home.join(tool.config), |doc| {
            let servers = doc
                .as_object_mut()
                .map(|o| o.entry(tool.servers[0][0]).or_insert_with(|| json!({})))
                .and_then(Value::as_object_mut)
                .ok_or_else(|| format!("~/{} has an unexpected layout", tool.config))?;
            servers.insert("supadog".into(), json!({"command": bin, "args": ["mcp"]}));
            Ok(())
        })?,
    }
    if !has_server(tool, home) {
        return Err(format!(
            "{} accepted the server, but ~/{} does not list it",
            tool.name, tool.config
        ));
    }
    Ok(format!("Added to {}. It shows up in new chats", tool.name))
}

/// Remove the supadog MCP server from one tool.
pub fn uninstall_mcp_target(home: &Path, id: &str) -> Result<String, String> {
    let tool = tool(id)?;
    let removed_by_command = match &tool.setup {
        Setup::Manual => return Err(format!("{} has to be set up by hand", tool.name)),
        Setup::Commands {
            remove: Some(args), ..
        } => {
            run_tool(tool, args, "")?;
            true
        }
        _ => false,
    };
    if !removed_by_command {
        edit_json(&home.join(tool.config), |doc| {
            for at in tool.servers {
                if let Some(servers) = servers_mut(doc, at).and_then(Value::as_object_mut) {
                    // `shift_remove` keeps the user's other entries in their original order.
                    servers.shift_remove("supadog");
                }
            }
            Ok(())
        })?;
    }
    if has_server(tool, home) {
        return Err(format!("{} still lists the server", tool.name));
    }
    Ok(format!("Removed from {}", tool.name))
}

// ---- Server -----------------------------------------------------------------

pub fn mcp_tool_definitions() -> Value {
    json!([
        {
            "name": "supadog_status",
            "description": "Collect current host memory pressure, swap, load, stuck/zombie counts, and top workloads (read-only).",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "supadog_sessions",
            "description": "List active AI harness chats (AO, T3, OpenCode, Claude, Codex) with shared-pool dedup attribution (read-only).",
            "inputSchema": {"type": "object", "properties": {"harness": {"type": "string"}}}
        },
        {
            "name": "supadog_stuck",
            "description": "List stuck (U) and zombie (Z) process groups by root ancestor (read-only).",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "supadog_runtime",
            "description": "List local Docker containers, databases, AI runtimes, and dev servers, with the chats and programs using each (read-only).",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "supadog_dry_run",
            "description": "List what the user could clean up right now, with memory held by each item. Changes nothing.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "supadog_disk",
            "description": "List caches, build files in idle worktrees, and Docker or simulator leftovers that could be deleted, with sizes. With a folder, list the largest folders and files in it. Can take a minute. Changes nothing.",
            "inputSchema": {"type": "object", "properties": {"folder": {"type": "string", "description": "Absolute path to look in"}}}
        }
    ])
}

/// Answer with the client's protocol version when supadog knows it. The methods used here are the
/// same in all of them.
fn negotiated_version(requested: &Value) -> &'static str {
    const KNOWN: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
    KNOWN
        .into_iter()
        .find(|v| requested.as_str() == Some(v))
        .unwrap_or(KNOWN[0])
}

pub fn handle_mcp_request(req: &Value) -> Option<Value> {
    let method = req["method"].as_str().unwrap_or("");
    let id = req.get("id").cloned();
    // Notifications have no id and require no response.
    if method.starts_with("notifications/") || id.is_none() {
        return None;
    }
    let id = id.unwrap();
    let result = match method {
        "initialize" => json!({
            "protocolVersion": negotiated_version(&req["params"]["protocolVersion"]),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "supadog", "version": crate::util::VERSION}
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": mcp_tool_definitions()}),
        "tools/call" => {
            let tool = req["params"]["name"].as_str().unwrap_or("");
            let args = &req["params"]["arguments"];
            let (cfg, _paths) = crate::load_config();
            let mut noop = |_: &str| {};
            let payload = match tool {
                "supadog_status" => {
                    let (status, _) = crate::watchdog::collect_status(&cfg, false, true, &mut noop);
                    status
                }
                "supadog_sessions" => {
                    let (_, harness) =
                        crate::watchdog::collect_status(&cfg, false, true, &mut noop);
                    let mut sessions = harness["sessions"].as_array().cloned().unwrap_or_default();
                    if let Some(h) = args["harness"].as_str() {
                        sessions.retain(|s| s["harness"].as_str() == Some(h));
                    }
                    json!({"sessions": sessions, "harnesses": harness["harnesses"]})
                }
                "supadog_stuck" => {
                    let (status, _) = crate::watchdog::collect_status(&cfg, false, true, &mut noop);
                    json!({"stuck_groups": status["stuck_groups"]})
                }
                "supadog_runtime" => {
                    let pass = crate::watchdog::collect_pass(&cfg, false, true, &mut noop);
                    let workloads = pass.harness["workloads"].as_array();
                    let rt = crate::inspector::collect_runtime_inspection(
                        &pass.rows,
                        workloads.map(Vec::as_slice).unwrap_or(&[]),
                        crate::config::cfg_bool(&cfg["privacy"], &["include_pids"], false),
                    );
                    serde_json::to_value(rt).unwrap_or(json!({}))
                }
                "supadog_dry_run" => {
                    let (metrics, rows) = crate::collector::collect_metrics();
                    let (level, reasons) = crate::collector::classify(&metrics, &cfg);
                    let items = crate::cleanup::scan_host(&metrics, &rows, &level, &cfg);
                    json!({
                        "level": level, "reasons": reasons, "can_clean": items,
                        "note": "Preview only. The user cleans up in the supadog app.",
                    })
                }
                "supadog_disk" => match args["folder"].as_str() {
                    Some(folder) if std::path::Path::new(folder).is_dir() => {
                        json!(crate::disk::biggest(std::path::Path::new(folder), 20))
                    }
                    Some(folder) => json!({"error": format!("Not a folder: {folder}")}),
                    None => {
                        let mut report = json!(crate::disk::scan(&crate::disk::Machine::this()));
                        report["note"] =
                            json!("Preview only. The user deletes these in the supadog app.");
                        report
                    }
                },
                other => {
                    return Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {"code": -32601, "message": format!("unknown tool: {other}")}
                    }));
                }
            };
            let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into());
            json!({"content": [{"type": "text", "text": text}]})
        }
        other => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": format!("method not found: {other}")}
            }));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// Serve MCP over stdin/stdout until the client closes the connection.
pub fn run_mcp_stdio() -> i32 {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(resp) = handle_mcp_request(&req) {
            let _ = writeln!(
                stdout,
                "{}",
                serde_json::to_string(&resp).unwrap_or_default()
            );
            let _ = stdout.flush();
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tempfile_dir::TempDir;

    fn write(home: &Path, rel: &str, text: &str) -> PathBuf {
        let path = home.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn cursor_setup_keeps_other_servers_and_their_order() {
        let dir = TempDir::new();
        let path = write(
            &dir.path,
            ".cursor/mcp.json",
            r#"{"zeta":1,"mcpServers":{"zebra":{"command":"z"},"apple":{"command":"a"}},"alpha":2}"#,
        );
        install_mcp_target(&dir.path, "cursor", "/x/supadog").unwrap();
        let doc = read_json(&path).unwrap();
        assert_eq!(doc["mcpServers"]["supadog"]["command"], "/x/supadog");

        uninstall_mcp_target(&dir.path, "cursor").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("supadog"));
        let at = |k: &str| text.find(k).unwrap();
        assert!(at("zeta") < at("zebra") && at("zebra") < at("apple") && at("apple") < at("alpha"));
    }

    #[test]
    fn unreadable_configs_are_left_alone() {
        let dir = TempDir::new();
        let text = "{ // a comment\n \"mcpServers\": {} }";
        let path = write(&dir.path, ".cursor/mcp.json", text);
        assert!(install_mcp_target(&dir.path, "cursor", "/x/supadog").is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    }

    #[test]
    fn finds_the_server_in_every_layout() {
        // Layouts written by each tool's own `mcp add`.
        let json_map = r#"{"mcpServers":{"supadog":{"command":"x"}}}"#;
        for (id, text) in [
            ("claude", json_map),
            ("codex", "[mcp_servers.supadog]\ncommand = \"x\"\n"),
            ("muse", json_map),
            (
                "opencode",
                r#"{"mcp":{"servers":{"supadog":{"type":"local"}}}}"#,
            ),
            ("opencode", r#"{"mcp":{"supadog":{"type":"local"}}}"#),
            ("cursor", json_map),
            ("antigravity", json_map),
            ("grok", "[mcp_servers.supadog]\nenabled = true\n"),
            ("copilot", json_map),
            ("droid", json_map),
            ("amp", r#"{"amp.mcpServers":{"supadog":{"command":"x"}}}"#),
            ("pi", json_map),
        ] {
            let dir = TempDir::new();
            let tool = tool(id).unwrap();
            assert!(!has_server(tool, &dir.path), "{id} before");
            write(&dir.path, tool.config, text);
            assert!(has_server(tool, &dir.path), "{id} after");
        }
    }

    #[test]
    fn opencode_removal_edits_only_its_entry() {
        let dir = TempDir::new();
        let path = write(
            &dir.path,
            ".config/opencode/opencode.json",
            r#"{"model":"m","mcp":{"servers":{"ref":{"type":"remote"},"supadog":{"type":"local"}}}}"#,
        );
        uninstall_mcp_target(&dir.path, "opencode").unwrap();
        assert_eq!(
            read_json(&path).unwrap(),
            json!({"model": "m", "mcp": {"servers": {"ref": {"type": "remote"}}}})
        );
    }

    #[test]
    fn speaks_mcp() {
        let ask = |method: &str, params: Value| {
            handle_mcp_request(
                &json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
            )
            .unwrap()
        };
        let init = ask("initialize", json!({"protocolVersion": "2025-06-18"}));
        assert_eq!(init["result"]["serverInfo"]["name"], "supadog");
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(ask("ping", json!({}))["result"], json!({}));
        let tools = ask("tools/list", json!({}))["result"]["tools"].clone();
        assert_eq!(tools.as_array().unwrap().len(), 6);
        assert_eq!(ask("nope", json!({}))["error"]["code"], -32601);
        assert!(handle_mcp_request(&json!({"method": "notifications/initialized"})).is_none());
    }
}
