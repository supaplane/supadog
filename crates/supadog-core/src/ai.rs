//! Optional cleanup advice from a model the user already has: a plan they are signed in to through
//! its command-line tool, an API key, or a model running on this machine.
//!
//! Only [`build_prompt`]'s text is ever sent, and only when the user asks for advice.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cleanup::{Candidate, Tier};
use crate::config::Paths;
use crate::inspector::RuntimeInspection;
use crate::util::{
    ensure_dir, find_tool, read_json, run_with_input, truncate, try_atomic_write_json,
};

/// How supadog reaches a provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// A signed-in command-line tool, billed to the user's existing plan. No key needed.
    Plan {
        cli: &'static str,
    },
    AnthropicKey,
    /// Any OpenAI-compatible endpoint with a bearer key.
    Key,
    /// An OpenAI-compatible server on this machine.
    Local,
}

#[derive(Clone, Copy, Debug)]
pub struct Provider {
    pub id: &'static str,
    pub label: &'static str,
    pub access: Access,
    pub base_url: &'static str,
    pub default_model: &'static str,
    pub hint: &'static str,
}

pub const PROVIDERS: &[Provider] = &[
    Provider {
        id: "claude-plan",
        label: "Claude",
        access: Access::Plan { cli: "claude" },
        base_url: "",
        default_model: "",
        hint: "Uses the Claude plan you are signed in to in Claude Code.",
    },
    Provider {
        id: "chatgpt-plan",
        label: "ChatGPT",
        access: Access::Plan { cli: "codex" },
        base_url: "",
        default_model: "",
        hint: "Uses the ChatGPT plan you are signed in to in Codex.",
    },
    Provider {
        id: "muse-plan",
        label: "Muse",
        access: Access::Plan { cli: "muse" },
        base_url: "",
        default_model: "",
        hint: "Uses the Muse plan you are signed in to in Muse Code. Can take a minute to start.",
    },
    Provider {
        id: "anthropic",
        label: "Anthropic",
        access: Access::AnthropicKey,
        base_url: "https://api.anthropic.com/v1",
        default_model: "claude-opus-5-6",
        hint: "API key from the Claude Console.",
    },
    Provider {
        id: "openai",
        label: "OpenAI",
        access: Access::Key,
        base_url: "https://api.openai.com/v1",
        default_model: "gpt-6.2-sol",
        hint: "API key from platform.openai.com.",
    },
    Provider {
        id: "meta",
        label: "Muse API",
        access: Access::Key,
        base_url: "https://api.meta.ai/v1",
        default_model: "muse-wonder-1.0",
        hint: "Model API key from dev.meta.ai.",
    },
    Provider {
        id: "gemini",
        label: "Gemini",
        access: Access::Key,
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        default_model: "gemini-3.8-flash",
        hint: "API key from Google AI Studio.",
    },
    Provider {
        id: "xai",
        label: "Grok",
        access: Access::Key,
        base_url: "https://api.x.ai/v1",
        default_model: "grok-4.7",
        hint: "API key from the xAI console.",
    },
    Provider {
        id: "minimax",
        label: "MiniMax",
        access: Access::Key,
        base_url: "https://api.minimax.io/v1",
        default_model: "MiniMax-M4",
        hint: "API key or Token Plan key from the MiniMax platform.",
    },
    Provider {
        id: "openrouter",
        label: "OpenRouter",
        access: Access::Key,
        base_url: "https://openrouter.ai/api/v1",
        default_model: "anthropic/claude-opus-5.6",
        hint: "One key for models from many providers.",
    },
    Provider {
        id: "ollama",
        label: "Ollama",
        access: Access::Local,
        base_url: "http://127.0.0.1:11434/v1",
        default_model: "",
        hint: "Runs on this Mac. Load the list to pick an installed model.",
    },
    Provider {
        id: "lmstudio",
        label: "LM Studio",
        access: Access::Local,
        base_url: "http://127.0.0.1:1234/v1",
        default_model: "",
        hint: "Runs on this Mac. Start LM Studio's server, then load the list.",
    },
    Provider {
        id: "custom",
        label: "Custom",
        access: Access::Key,
        base_url: "",
        default_model: "",
        hint: "Any OpenAI-compatible endpoint. The key is optional.",
    },
];

pub fn provider(id: &str) -> &'static Provider {
    PROVIDERS
        .iter()
        .find(|p| p.id == id)
        .unwrap_or(&PROVIDERS[0])
}

/// Whether a plan's command-line tool is on this machine. Always true for other providers.
pub fn plan_available(p: &Provider) -> bool {
    match p.access {
        Access::Plan { cli } => find_tool(cli).is_some(),
        _ => true,
    }
}

/// What the user entered for one provider.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
}

/// Saved AI settings. Every provider has its own entry, so switching provider can never send one
/// provider's key to another.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConfig {
    /// Empty until the user picks one.
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub entries: BTreeMap<String, Entry>,
}

impl AiConfig {
    /// Saved values for a provider, with its defaults where nothing was saved.
    pub fn entry(&self, id: &str) -> Entry {
        let p = provider(id);
        let mut entry = self.entries.get(id).cloned().unwrap_or_default();
        if entry.base_url.trim().is_empty() {
            entry.base_url = p.base_url.to_string();
        }
        if entry.model.trim().is_empty() {
            entry.model = p.default_model.to_string();
        }
        entry
    }

    pub fn set(&mut self, id: &str, entry: Entry) {
        self.provider = id.to_string();
        self.entries.insert(id.to_string(), entry);
    }

    pub fn is_set_up(&self) -> bool {
        let entry = self.entry(&self.provider);
        match (self.provider.is_empty(), provider(&self.provider).access) {
            (true, _) => false,
            (_, Access::Plan { .. }) => true,
            (_, Access::AnthropicKey) => !entry.api_key.is_empty(),
            (_, Access::Key) if self.provider != "custom" => !entry.api_key.is_empty(),
            _ => !entry.base_url.is_empty() && !entry.model.is_empty(),
        }
    }
}

pub fn load_ai_config(paths: &Paths) -> AiConfig {
    let Some(doc) = read_json(&paths.ai_config_file()) else {
        return AiConfig::default();
    };
    // The first format stored a single provider at the top level.
    if doc.get("entries").is_none()
        && let Some(id) = doc["provider"].as_str()
        && let Ok(entry) = serde_json::from_value::<Entry>(doc.clone())
    {
        let mut cfg = AiConfig::default();
        cfg.set(id, entry);
        return cfg;
    }
    serde_json::from_value(doc).unwrap_or_default()
}

/// Save AI settings to a file only the user can read. Keys are never logged.
pub fn save_ai_config(paths: &Paths, cfg: &AiConfig) -> Result<(), String> {
    ensure_dir(&paths.config_dir);
    let path = paths.ai_config_file();
    serde_json::to_value(cfg)
        .map_err(std::io::Error::from)
        .and_then(|v| try_atomic_write_json(&path, &v))
        .map_err(|e| format!("Could not save {}: {e}", path.display()))
}

/// Text to send, plus the private names its placeholders stand for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prompt {
    pub text: String,
    aliases: Vec<(String, String)>,
}

impl Prompt {
    /// Put the real chat names back into an answer, on this machine.
    pub fn restore(&self, answer: &str) -> String {
        // Longest first, so "Chat 12" is not rewritten as "Chat 1" followed by a 2.
        let mut aliases = self.aliases.clone();
        aliases.sort_by_key(|(alias, _)| std::cmp::Reverse(alias.len()));
        aliases
            .iter()
            .fold(answer.to_string(), |text, (alias, title)| {
                text.replace(alias, &format!("“{title}”"))
            })
    }
}

/// Describe the machine without anything private: no chat titles, folders, command lines, or PIDs.
pub fn build_prompt(
    status: &Value,
    candidates: &[Candidate],
    runtime: Option<&RuntimeInspection>,
) -> Prompt {
    let mut aliases: Vec<(String, String)> = Vec::new();
    let mut alias_for = |title: &str| -> String {
        if let Some((alias, _)) = aliases.iter().find(|(_, t)| t == title) {
            return alias.clone();
        }
        let alias = format!("Chat {}", aliases.len() + 1);
        aliases.push((alias.clone(), title.to_string()));
        alias
    };
    let mem = &status["metrics"]["memory"];
    let procs = &status["metrics"]["processes"];
    let mut lines = vec![
        "You advise the owner of a developer machine on what to close to free memory.".to_string(),
        "Reply with at most three short bullet points in plain language, most useful first. \
         Only suggest items from the lists below. Never suggest closing system processes. \
         Memory of shared servers belongs to the server, not to single chats."
            .to_string(),
        String::new(),
        format!(
            "Health: {}. Free memory {}%. Swap {} of {} GB. CPU {}%. {} stuck and {} zombie processes.",
            status["level"].as_str().unwrap_or("unknown"),
            mem["free_pct"],
            mem["swap_used_gb"],
            mem["swap_total_gb"],
            status["metrics"]["cpu"]["used_pct"],
            procs["stuck"],
            procs["zombie"],
        ),
        String::new(),
        "Using the most memory:".to_string(),
    ];
    for w in status["workloads"]
        .as_array()
        .into_iter()
        .flatten()
        .take(10)
    {
        let title = w["title"].as_str().unwrap_or("?");
        let name = match w["harness"].as_str() {
            Some(harness) if w["shared"].as_bool() == Some(true) => {
                format!("{harness} shared server")
            }
            Some(harness) => format!("{} ({harness})", alias_for(title)),
            None => title.to_string(),
        };
        lines.push(format!(
            "- {name}: {:.0} MB, {} processes",
            w["rss_mb"].as_f64().unwrap_or(0.0),
            w["process_count"].as_i64().unwrap_or(0),
        ));
    }
    lines.push(String::new());
    if candidates.is_empty() {
        lines.push("Nothing is ready to clean up.".into());
    } else {
        lines.push("Can be cleaned up now:".into());
        for c in candidates.iter().take(15) {
            let name = if c.action == "exit_idle_ao_session" {
                alias_for(&c.title)
            } else {
                c.title.clone()
            };
            let kind = match c.tier {
                Tier::Safe => "broken or abandoned",
                Tier::Optional => "idle",
            };
            lines.push(format!("- {name}: {kind}, {:.0} MB", c.rss_mb));
        }
    }
    if let Some(rt) = runtime {
        lines.push(String::new());
        lines.push(format!("Docker: {}.", rt.docker_status));
        for s in rt.services.iter().take(10) {
            lines.push(format!("- {} ({}): {:.0} MB", s.name, s.category, s.rss_mb));
        }
    }
    Prompt {
        text: lines.join("\n"),
        aliases,
    }
}

/// Ask the chosen provider for advice. Blocking; call it off the UI thread.
pub fn ask(id: &str, entry: &Entry, prompt: &Prompt) -> Result<String, String> {
    let p = provider(id);
    let answer = match p.access {
        Access::Plan { cli } => ask_cli(cli, &prompt.text)?,
        Access::AnthropicKey => ask_anthropic(p, entry, &prompt.text)?,
        Access::Key | Access::Local => ask_openai_compatible(p, entry, &prompt.text)?,
    };
    let answer = answer.trim();
    if answer.is_empty() {
        return Err(format!("{} sent back an empty answer", p.label));
    }
    Ok(prompt.restore(answer))
}

/// Arguments that make each tool answer one question and do nothing else: no tools, no saved
/// session, no changes to files.
fn plan_args(cli: &str) -> &'static [&'static str] {
    match cli {
        "claude" => &[
            "-p",
            "--tools",
            "",
            "--strict-mcp-config",
            "--setting-sources",
            "",
            "--no-session-persistence",
            "--output-format",
            "text",
        ],
        "codex" => &[
            "exec",
            "--skip-git-repo-check",
            "--ephemeral",
            "-s",
            "read-only",
            "--color",
            "never",
            "-",
        ],
        "muse" => &[
            "exec",
            "--no-session-log",
            "--approval-mode",
            "never",
            "--disable-web-tools",
            "--no-foreign-personal-context",
            "--max-model-steps",
            "1",
            // Muse reads a question only from a real file. `ask_cli` adds its path.
            "--prompt-file",
        ],
        _ => &[],
    }
}

/// A new, empty folder that only this user can open, so the tool finds no project to read. The
/// name is random: with a fixed one, someone else on a shared machine could fill it first. It is
/// deleted when the value goes out of scope.
fn empty_folder() -> Result<tempfile::TempDir, String> {
    let mut folder = tempfile::Builder::new();
    folder.prefix("supadog-advisor-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        folder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    folder
        .tempdir()
        .map_err(|e| format!("could not make a temporary folder: {e}"))
}

fn ask_cli(cli: &str, prompt: &str) -> Result<String, String> {
    let bin = find_tool(cli).ok_or_else(|| format!("`{cli}` is not installed on this machine"))?;
    let folder = empty_folder()?;
    let mut command = vec![
        "/usr/bin/env".to_string(),
        "-C".to_string(),
        folder.path().to_string_lossy().into_owned(),
        bin.to_string_lossy().into_owned(),
    ];
    command.extend(plan_args(cli).iter().map(|s| s.to_string()));
    let mut input = Some(prompt.to_string());
    if cli == "muse" {
        let file = folder.path().join("question.txt");
        std::fs::write(&file, prompt).map_err(|e| format!("could not write the question: {e}"))?;
        command.push(file.to_string_lossy().into_owned());
        input = None;
    }
    let out = run_with_input(command, input, Duration::from_secs(150));
    if out.code == 0 {
        return Ok(out.stdout);
    }
    Err(format!("{cli}: {}", cli_error(&out.stderr, &out.stdout)))
}

/// The line that explains a failure, out of a tool's mixed progress output.
fn cli_error(stderr: &str, stdout: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let line = lines
        .iter()
        .rev()
        .find(|l| l.to_ascii_lowercase().contains("error"))
        .or(lines.last())
        .copied()
        .unwrap_or("it stopped without an explanation");
    truncate(line.trim_start_matches("ERROR:").trim(), 200)
}

fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        // Error replies carry the reason in their body, so read them instead of failing early.
        .http_status_as_error(false)
        .build()
        .into()
}

/// The endpoint without a trailing slash, refusing to send a key over an unencrypted connection.
fn checked_base(entry: &Entry) -> Result<&str, String> {
    let base = entry.base_url.trim().trim_end_matches('/');
    let host = base
        .strip_prefix("http://")
        .map(|rest| rest.split(['/', ':']).next().unwrap_or(""));
    let local =
        base.starts_with("http://[::1]") || matches!(host, Some("127.0.0.1") | Some("localhost"));
    if base.starts_with("https://") || local {
        return Ok(base);
    }
    if host.is_some() {
        return if entry.api_key.trim().is_empty() {
            Ok(base)
        } else {
            Err("Use an https:// address. supadog won't send a key unencrypted".into())
        };
    }
    Err("Enter the endpoint address, starting with https://".into())
}

fn need_key(p: &Provider, entry: &Entry) -> Result<(), String> {
    if entry.api_key.trim().is_empty() && p.id != "custom" {
        return Err(format!("Add your {} key first", p.label));
    }
    Ok(())
}

fn need_model(entry: &Entry) -> Result<(), String> {
    if entry.model.trim().is_empty() {
        return Err("Pick a model first".into());
    }
    Ok(())
}

fn read_reply(
    p: &Provider,
    reply: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<Value, String> {
    let mut resp = reply.map_err(|e| {
        format!(
            "Could not reach {}: {}",
            p.label,
            truncate(&e.to_string(), 160)
        )
    })?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Could not read the reply from {}: {e}", p.label))?;
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        return if body.is_null() {
            Err(format!("{} sent an unreadable reply", p.label))
        } else {
            Ok(body)
        };
    }
    let reason = body["error"]["message"]
        .as_str()
        .or(body["error"].as_str())
        .or(body["message"].as_str())
        .map(|s| truncate(s, 200))
        .unwrap_or_else(|| "no reason given".into());
    Err(match status {
        401 | 403 => format!("{} rejected the key: {reason}", p.label),
        404 => format!("{} does not have that model or address: {reason}", p.label),
        429 => format!("{} says you are over its limit: {reason}", p.label),
        _ => format!("{} returned error {status}: {reason}", p.label),
    })
}

fn ask_anthropic(p: &Provider, entry: &Entry, prompt: &str) -> Result<String, String> {
    need_key(p, entry)?;
    need_model(entry)?;
    let mut body = json!({
        "model": entry.model.trim(),
        // Current models think before they answer, and that counts towards this limit.
        "max_tokens": 16000,
        "messages": [{"role": "user", "content": prompt}],
    });
    if entry.model.trim() == p.default_model {
        // Older models reject this field, so it is only sent to the model it is known to suit.
        body["output_config"] = json!({"effort": "low"});
    }
    let reply = read_reply(
        p,
        http()
            .post(format!("{}/messages", checked_base(entry)?))
            .header("x-api-key", entry.api_key.trim())
            .header("anthropic-version", "2023-06-01")
            .send_json(&body),
    )?;
    parse_anthropic(&reply)
}

fn parse_anthropic(reply: &Value) -> Result<String, String> {
    let text: String = reply["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect();
    match reply["stop_reason"].as_str() {
        Some("refusal") => Err("Claude declined to answer this one".into()),
        Some("max_tokens") if text.trim().is_empty() => {
            Err("Claude ran out of room before answering. Try again".into())
        }
        _ => Ok(text),
    }
}

fn ask_openai_compatible(p: &Provider, entry: &Entry, prompt: &str) -> Result<String, String> {
    if p.access == Access::Key {
        need_key(p, entry)?;
    }
    need_model(entry)?;
    // No token limit: providers disagree on the field's name, and thinking counts towards it.
    let body = json!({
        "model": entry.model.trim(),
        "messages": [{"role": "user", "content": prompt}],
    });
    let mut request = http().post(format!("{}/chat/completions", checked_base(entry)?));
    if !entry.api_key.trim().is_empty() {
        request = request.header("authorization", format!("Bearer {}", entry.api_key.trim()));
    }
    let reply = read_reply(p, request.send_json(&body))?;
    Ok(parse_openai(&reply))
}

fn parse_openai(reply: &Value) -> String {
    let content = reply["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("");
    // Some local models put their reasoning in the answer.
    match content.rsplit_once("</think>") {
        Some((_, answer)) => answer.to_string(),
        None => content.to_string(),
    }
}

/// Model ids the provider offers this key, for the picker.
pub fn list_models(id: &str, entry: &Entry) -> Result<Vec<String>, String> {
    let p = provider(id);
    let base = checked_base(entry)?;
    let mut request = http().get(format!("{base}/models"));
    let key = entry.api_key.trim();
    match p.access {
        Access::Plan { .. } => return Ok(Vec::new()),
        Access::AnthropicKey => {
            need_key(p, entry)?;
            request = request
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01");
        }
        Access::Key | Access::Local if !key.is_empty() => {
            request = request.header("authorization", format!("Bearer {key}"));
        }
        _ => {}
    }
    let models = parse_models(&read_reply(p, request.call())?);
    if models.is_empty() {
        return Err(format!("{} has no models to list", p.label));
    }
    Ok(models)
}

fn parse_models(reply: &Value) -> Vec<String> {
    let mut models: Vec<String> = reply["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str())
        // Gemini lists ids as "models/…", but expects them without the prefix.
        .map(|id| id.trim_start_matches("models/").to_string())
        .collect();
    models.sort();
    models.dedup();
    models
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{paths_in, tempfile_dir::TempDir};

    fn entry(url: &str, key: &str) -> Entry {
        Entry {
            base_url: url.into(),
            model: "m".into(),
            api_key: key.into(),
        }
    }

    #[test]
    fn each_provider_keeps_its_own_key() {
        let dir = TempDir::new();
        let paths = paths_in(&dir.path);
        let mut cfg = AiConfig::default();
        assert!(!cfg.is_set_up());
        cfg.set("anthropic", entry("", "sk-ant-secret"));
        cfg.set("openai", entry("", "sk-openai"));
        save_ai_config(&paths, &cfg).unwrap();

        let loaded = load_ai_config(&paths);
        assert_eq!(loaded.provider, "openai");
        assert!(loaded.is_set_up());
        assert_eq!(loaded.entry("anthropic").api_key, "sk-ant-secret");
        assert_eq!(loaded.entry("openai").api_key, "sk-openai");
        let fresh = loaded.entry("gemini");
        assert_eq!(
            fresh.api_key, "",
            "a key must never follow a provider switch"
        );
        assert_eq!(fresh.model, "gemini-3.8-flash");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(paths.ai_config_file())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn reads_the_first_config_format() {
        let dir = TempDir::new();
        let paths = paths_in(&dir.path);
        let old = json!({"provider": "minimax", "base_url": "https://api.minimax.io/v1", "model": "x", "api_key": "k"});
        try_atomic_write_json(&paths.ai_config_file(), &old).unwrap();
        let cfg = load_ai_config(&paths);
        assert_eq!(cfg.provider, "minimax");
        assert_eq!(cfg.entry("minimax").api_key, "k");
    }

    #[test]
    fn plan_tools_start_in_a_new_private_folder() {
        let (a, b) = (empty_folder().unwrap(), empty_folder().unwrap());
        assert_ne!(a.path(), b.path());
        assert_eq!(std::fs::read_dir(a.path()).unwrap().count(), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(a.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        let path = a.path().to_path_buf();
        drop(a);
        assert!(!path.exists());
        assert!(!plan_args("muse").contains(&"--trust-workspace"));
    }

    /// Uses the signed-in Muse app and its plan, so it only runs when asked for.
    #[test]
    #[ignore = "asks the real Muse app"]
    fn muse_plan_answers() {
        let prompt = Prompt {
            text: "Reply with the single word: ready".into(),
            aliases: Vec::new(),
        };
        let answer = ask("muse-plan", &Entry::default(), &prompt).unwrap();
        assert!(answer.to_lowercase().contains("ready"), "{answer}");
    }

    /// Uses the signed-in Claude app and its plan, so it only runs when asked for:
    /// `cargo test -p supadog-core -- --ignored claude_plan`.
    #[test]
    #[ignore = "asks the real Claude app"]
    fn claude_plan_answers() {
        let prompt = Prompt {
            text: "Reply with the single word: ready".into(),
            aliases: Vec::new(),
        };
        let answer = ask("claude-plan", &Entry::default(), &prompt).unwrap();
        assert!(answer.to_lowercase().contains("ready"), "{answer}");
    }

    #[test]
    fn prompt_has_no_private_names_and_answers_get_them_back() {
        let status = json!({
            "level": "WARN",
            "metrics": {"memory": {"free_pct": 12.0}, "processes": {}, "cpu": {"used_pct": 40.0}},
            "workloads": [
                {"title": "Fix payroll bug", "harness": "claude", "shared": false, "rss_mb": 900.0,
                 "worktree": "/Users/someone/secret-project", "pids": [4242]},
                {"title": "t3 server", "harness": "t3", "shared": true, "rss_mb": 700.0},
                {"title": "Google Chrome", "harness": null, "rss_mb": 500.0},
            ],
        });
        let chat = Candidate {
            key: "exit_idle_ao_session|s1".into(),
            action: "exit_idle_ao_session".into(),
            tier: Tier::Optional,
            title: "Draft offer letter".into(),
            detail: "AO chat".into(),
            verb: "End chat".into(),
            rss_mb: 300.0,
            processes: 2,
        };
        let prompt = build_prompt(&status, &[chat], None);
        for secret in ["payroll", "secret-project", "4242", "offer letter", "s1"] {
            assert!(!prompt.text.contains(secret), "{secret} leaked");
        }
        assert!(prompt.text.contains("Chat 1 (claude): 900 MB"));
        assert!(prompt.text.contains("Google Chrome"));
        assert_eq!(
            prompt.restore("End Chat 2, keep Chat 1."),
            "End “Draft offer letter”, keep “Fix payroll bug”."
        );
    }

    #[test]
    fn keys_only_travel_encrypted_or_locally() {
        assert!(checked_base(&entry("https://api.example.com/v1/", "k")).is_ok());
        assert!(checked_base(&entry("http://127.0.0.1:11434/v1", "k")).is_ok());
        assert!(checked_base(&entry("http://localhost:1234/v1", "k")).is_ok());
        assert!(checked_base(&entry("http://192.168.1.9:11434/v1", "")).is_ok());
        assert!(checked_base(&entry("http://192.168.1.9:11434/v1", "k")).is_err());
        assert!(checked_base(&entry("http://127.0.0.1.evil.com/v1", "k")).is_err());
        assert!(checked_base(&entry("", "")).is_err());
    }

    #[test]
    fn parses_answers_and_refusals() {
        let ok = json!({"stop_reason": "end_turn", "content": [
            {"type": "thinking", "thinking": "hmm"}, {"type": "text", "text": "Close Chrome."}]});
        assert_eq!(parse_anthropic(&ok).unwrap(), "Close Chrome.");
        assert!(parse_anthropic(&json!({"stop_reason": "refusal", "content": []})).is_err());
        assert!(parse_anthropic(&json!({"stop_reason": "max_tokens", "content": []})).is_err());
        let local = json!({"choices": [{"message": {"content": "<think>x</think>Close Chrome."}}]});
        assert_eq!(parse_openai(&local), "Close Chrome.");
        assert_eq!(
            parse_models(&json!({"data": [{"id": "models/b"}, {"id": "a"}, {"id": "a"}]})),
            vec!["a", "b"]
        );
    }

    #[test]
    fn explains_command_line_failures() {
        let stderr = "hook: UserPromptSubmit\nERROR: Your workspace is out of credits. Add credits to continue.\n";
        assert_eq!(
            cli_error(stderr, ""),
            "Your workspace is out of credits. Add credits to continue."
        );
        assert_eq!(cli_error("", ""), "it stopped without an explanation");
    }

    #[test]
    fn http_errors_give_the_providers_reason() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", server.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            // Hanging up with part of the request unread would reset the connection.
            let mut request = String::new();
            let mut buf = [0u8; 8192];
            loop {
                let n = stream.read(&mut buf).unwrap();
                request += &String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let whole = request.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    let length = head.split("content-length: ").nth(1).unwrap_or("0");
                    let length = length.lines().next().unwrap_or("0");
                    body.len() >= length.trim().parse().unwrap_or(0)
                });
                if n == 0 || whole {
                    break;
                }
            }
            let body = r#"{"error":{"message":"bad key"}}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            request
        });
        let err = ask(
            "custom",
            &entry(&url, "k"),
            &Prompt {
                text: "hi".into(),
                aliases: vec![],
            },
        )
        .unwrap_err();
        assert_eq!(err, "Custom rejected the key: bad key");
        let request = handle.join().unwrap();
        assert!(request.starts_with("post /v1/chat/completions"));
        assert!(request.contains("authorization: bearer k"));
    }
}
