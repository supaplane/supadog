//! Disk space: what can be deleted without losing work, and what else is big.
//!
//! Like [`crate::cleanup`], this lists first and acts later. [`scan`] only reads. [`clean`] takes
//! the keys of the items the user saw, plans again, and deletes only what still matches and is
//! still idle.
//!
//! Three kinds of things are offered, and nothing else:
//! - download and build caches from a fixed list, which their tools fill again by themselves;
//! - build output that git ignores, inside agent worktrees nobody has touched for days;
//! - leftovers that Docker and Xcode can delete themselves. Docker volumes are never touched.
//!
//! Folders are read in parallel with the `ignore` crate, the walker inside ripgrep.

use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use ignore::{WalkBuilder, WalkState};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cleanup::{CleanResult, Outcome, Tier};
use crate::config::Paths;
use crate::util::{
    append_jsonl, append_log, find_tool, home_dir, now_iso, run, run_owned, run_with_input,
};

/// A worktree counts as abandoned after this long without a change.
const IDLE: Duration = Duration::from_secs(2 * 24 * 3600);
/// A cache written to this recently is being used.
const BUSY: Duration = Duration::from_secs(10 * 60);
/// Smaller finds are not worth a row.
const WORTH_MB: f64 = 50.0;
/// Files at least this big are listed one by one.
const BIG_FILE_MB: f64 = 200.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    /// Filled again by the tool that owns it.
    Cache,
    /// Build output in an idle worktree.
    Build,
    /// Deleted by the tool that made it.
    Tool,
}

/// Something on disk the user can get rid of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reclaim {
    /// Short name for the command line.
    pub id: String,
    /// Exact identity, matched again right before deleting.
    pub key: String,
    pub group: Group,
    pub tier: Tier,
    pub title: String,
    pub detail: String,
    /// The folder, when there is one.
    pub path: Option<String>,
    pub mb: f64,
    /// Why it cannot go right now.
    pub blocked: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DiskReport {
    pub items: Vec<Reclaim>,
    /// Worktrees with build output that somebody still uses, so they are not offered.
    pub busy_worktrees: usize,
}

/// The largest folders and files under a folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Biggest {
    pub folders: Vec<Sized>,
    pub files: Vec<Sized>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sized {
    pub path: String,
    pub mb: f64,
}

/// The machine as this module sees it. Tests use a temporary home and made-up processes.
pub struct Machine {
    pub home: PathBuf,
    /// Per-user cache folder that macOS keeps outside the home folder.
    pub user_cache: Option<PathBuf>,
    /// Command lines of running processes.
    pub commands: Vec<String>,
    /// Folders processes are working in. `None` when they could not be read.
    pub working_dirs: Option<Vec<PathBuf>>,
    pub now: SystemTime,
    /// Ask Docker and Xcode what they could delete.
    pub ask_tools: bool,
}

impl Machine {
    pub fn this() -> Self {
        let list = |args: &[&str], timeout| {
            let out = run(args, timeout);
            (out.code == 0 || !out.stdout.is_empty()).then_some(out.stdout)
        };
        let working_dirs = list(&["lsof", "-w", "-a", "-d", "cwd", "-Fn"], 15).map(|text| {
            text.lines()
                .filter_map(|l| l.strip_prefix('n'))
                .map(PathBuf::from)
                .collect()
        });
        Self {
            home: home_dir(),
            user_cache: cfg!(target_os = "macos")
                .then(|| list(&["getconf", "DARWIN_USER_CACHE_DIR"], 5))
                .flatten()
                .map(|text| PathBuf::from(text.trim())),
            commands: list(&["ps", "-Ao", "command="], 12)
                .unwrap_or_default()
                .lines()
                .map(ToOwned::to_owned)
                .collect(),
            working_dirs,
            now: SystemTime::now(),
            ask_tools: true,
        }
    }

    /// Whether a program is running, by the name of its file.
    fn runs(&self, name: &str) -> bool {
        self.commands.iter().any(|c| command_is(c, name))
    }

    /// Whether a process works in this folder or was started with it. Unknown counts as yes.
    fn occupied(&self, folder: &Path) -> bool {
        let Some(dirs) = &self.working_dirs else {
            return true;
        };
        let text = folder.to_string_lossy();
        dirs.iter().any(|d| d.starts_with(folder))
            || self.commands.iter().any(|c| c.contains(text.as_ref()))
    }
}

/// Matches the program itself, or the script a runtime such as node was started with.
fn command_is(command: &str, name: &str) -> bool {
    if name.ends_with(".app") {
        return command.contains(&format!("/{name}/Contents/MacOS/"));
    }
    command
        .split_whitespace()
        .take(2)
        .any(|word| word.rsplit('/').next() == Some(name))
}

struct Cache {
    id: &'static str,
    title: &'static str,
    detail: &'static str,
    /// Where it is, from the home folder. The first one that exists is used.
    at: &'static [&'static str],
    /// Programs that use it.
    users: &'static [&'static str],
    tier: Tier,
}

const CACHES: &[Cache] = &[
    Cache {
        id: "xcode",
        title: "Xcode build data",
        detail: "The next build of each project takes longer",
        at: &["Library/Developer/Xcode/DerivedData"],
        users: &["Xcode.app", "xcodebuild"],
        tier: Tier::Safe,
    },
    Cache {
        id: "homebrew",
        title: "Homebrew downloads",
        detail: "Installed programs stay",
        at: &["Library/Caches/Homebrew", ".cache/Homebrew"],
        users: &["brew", "brew.rb"],
        tier: Tier::Safe,
    },
    Cache {
        id: "npm",
        title: "npm downloads",
        detail: "Downloaded again when needed",
        at: &[".npm/_cacache"],
        users: &["npm", "npx", "npm-cli.js", "npx-cli.js"],
        tier: Tier::Safe,
    },
    Cache {
        id: "yarn",
        title: "Yarn downloads",
        detail: "Downloaded again when needed",
        at: &["Library/Caches/Yarn", ".cache/yarn"],
        users: &["yarn", "yarn.js"],
        tier: Tier::Safe,
    },
    Cache {
        id: "bun",
        title: "Bun downloads",
        detail: "Downloaded again when needed",
        at: &[".bun/install/cache"],
        users: &["bun", "bunx"],
        tier: Tier::Safe,
    },
    Cache {
        id: "pip",
        title: "pip downloads",
        detail: "Downloaded again when needed",
        at: &["Library/Caches/pip", ".cache/pip"],
        users: &["pip", "pip3"],
        tier: Tier::Safe,
    },
    Cache {
        id: "uv",
        title: "uv downloads",
        detail: "Downloaded again when needed",
        at: &[".cache/uv"],
        users: &["uv", "uvx"],
        tier: Tier::Safe,
    },
    Cache {
        id: "cocoapods",
        title: "CocoaPods downloads",
        detail: "Downloaded again when needed",
        at: &["Library/Caches/CocoaPods"],
        users: &["pod"],
        tier: Tier::Safe,
    },
    Cache {
        id: "gradle",
        title: "Gradle caches",
        detail: "Downloaded and built again when needed",
        at: &[".gradle/caches"],
        users: &["gradle", "gradlew", "java"],
        tier: Tier::Safe,
    },
    Cache {
        id: "go",
        title: "Go build cache",
        detail: "The next Go build takes longer",
        at: &["Library/Caches/go-build", ".cache/go-build"],
        users: &["go", "gopls"],
        tier: Tier::Safe,
    },
    Cache {
        id: "electron",
        title: "Electron downloads",
        detail: "Downloaded again when needed",
        at: &["Library/Caches/electron", ".cache/electron"],
        users: &["electron-builder", "electron-forge"],
        tier: Tier::Safe,
    },
    Cache {
        id: "playwright",
        title: "Playwright browsers",
        detail: "Browser tests need “playwright install” afterwards",
        at: &["Library/Caches/ms-playwright", ".cache/ms-playwright"],
        users: &["playwright", "chrome-headless-shell"],
        tier: Tier::Optional,
    },
];

/// Folders where agent tools keep their worktrees.
const WORKTREES: &[&str] = &[
    ".t3/worktrees",
    ".ao/data/worktrees",
    ".codex/worktrees",
    ".cursor/worktrees",
    "conductor/workspaces",
];

/// What to delete for one item.
enum Work {
    /// Everything inside this folder, but not the folder.
    Empty(PathBuf),
    /// These folders.
    Remove(Vec<PathBuf>),
    Command(Vec<String>),
}

struct Plan {
    item: Reclaim,
    work: Work,
}

/// Size on disk, and when something in there last changed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Measure {
    bytes: u64,
    newest: Option<SystemTime>,
}

#[cfg(unix)]
fn on_disk(meta: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks() * 512
}
#[cfg(not(unix))]
fn on_disk(meta: &Metadata) -> u64 {
    meta.len()
}

/// Device and file number, and how many names the file has.
#[cfg(unix)]
fn identity(meta: &Metadata) -> (u64, u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino(), meta.nlink())
}
#[cfg(not(unix))]
fn identity(_: &Metadata) -> (u64, u64, u64) {
    (0, 0, 1)
}

/// Leave most of the machine to the work the user is waiting for.
fn walk(roots: &[PathBuf]) -> Option<WalkBuilder> {
    let (first, rest) = roots.split_first()?;
    let mut walk = WalkBuilder::new(first);
    for root in rest {
        walk.add(root);
    }
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    walk.standard_filters(false)
        .follow_links(false)
        .same_file_system(true)
        .threads((cores / 2).clamp(1, 6));
    Some(walk)
}

/// Add up these folders. A file with other names outside them frees nothing, so it is not counted.
fn measure(roots: &[PathBuf]) -> Measure {
    let Some(walk) = walk(roots) else {
        return Measure::default();
    };
    let bytes = AtomicU64::new(0);
    let newest = AtomicU64::new(0);
    let linked: Mutex<HashMap<(u64, u64), (u64, u64)>> = Mutex::new(HashMap::new());
    walk.build_parallel().run(|| {
        Box::new(|entry| {
            let Some(meta) = entry.ok().and_then(|e| e.metadata().ok()) else {
                return WalkState::Continue;
            };
            if let Some(age) = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            {
                newest.fetch_max(age.as_secs(), Ordering::Relaxed);
            }
            let (dev, ino, names) = identity(&meta);
            if names > 1 && !meta.is_dir() {
                let mut linked = linked.lock().unwrap_or_else(|e| e.into_inner());
                let (seen, _) = linked.entry((dev, ino)).or_insert((0, 0));
                *seen += 1;
                if *seen < names {
                    return WalkState::Continue;
                }
            }
            bytes.fetch_add(on_disk(&meta), Ordering::Relaxed);
            WalkState::Continue
        })
    });
    let newest = newest.into_inner();
    Measure {
        bytes: bytes.into_inner(),
        newest: (newest > 0).then(|| SystemTime::UNIX_EPOCH + Duration::from_secs(newest)),
    }
}

fn mb(bytes: u64) -> f64 {
    (bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0
}

/// A real folder, reached without any symbolic link, and not the home folder or right below it.
fn safe_folder(path: &Path, machine: &Machine) -> bool {
    let real = |p: &Path| p.canonicalize().ok();
    let Some(path_real) = real(path) else {
        return false;
    };
    let deep_in = |root: &Path, depth: usize| {
        real(root).is_some_and(|root| {
            path_real
                .strip_prefix(&root)
                .is_ok_and(|rest| rest.components().count() >= depth)
                // The same steps from the root, so nothing below it was a link.
                && path
                    .strip_prefix(root.as_path())
                    .or_else(|_| path.strip_prefix(root_name(&root, machine)))
                    .ok()
                    == path_real.strip_prefix(&root).ok()
        })
    };
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
        && (deep_in(&machine.home, 2)
            || machine.user_cache.as_deref().is_some_and(|c| deep_in(c, 2)))
}

/// The name a root was given by, when its real path differs (`/var` is `/private/var`).
fn root_name<'a>(real: &Path, machine: &'a Machine) -> &'a Path {
    match &machine.user_cache {
        Some(cache) if cache.canonicalize().is_ok_and(|c| c == real) => cache,
        _ => &machine.home,
    }
}

fn plan_caches(machine: &Machine) -> Vec<Plan> {
    let clang = machine
        .user_cache
        .as_ref()
        .map(|c| c.join("clang/ModuleCache"));
    let clang_cache = Cache {
        id: "clang",
        title: "C and Swift module cache",
        detail: "The next build takes longer",
        at: &[],
        users: &["Xcode.app", "xcodebuild", "clang", "swiftc", "swift-build"],
        tier: Tier::Safe,
    };
    CACHES
        .iter()
        .chain([&clang_cache])
        .filter_map(|cache| {
            let path = match cache.id {
                "clang" => clang.clone().filter(|p| p.exists())?,
                _ => cache
                    .at
                    .iter()
                    .map(|rel| machine.home.join(rel))
                    .find(|p| p.exists())?,
            };
            if !safe_folder(&path, machine) {
                return None;
            }
            let (dev, ino, _) = identity(&fs::symlink_metadata(&path).ok()?);
            let user = cache.users.iter().find(|name| machine.runs(name));
            Some(Plan {
                item: Reclaim {
                    id: cache.id.into(),
                    key: format!("cache|{}|{dev}|{ino}", path.display()),
                    group: Group::Cache,
                    tier: cache.tier,
                    title: cache.title.into(),
                    detail: cache.detail.into(),
                    path: Some(path.to_string_lossy().into_owned()),
                    mb: 0.0,
                    blocked: user
                        .map(|name| format!("{} is running", name.trim_end_matches(".app"))),
                },
                work: Work::Empty(path),
            })
        })
        .collect()
}

/// Linked worktrees below the agent tools' folders. Those have a `.git` file, not a folder, so a
/// main checkout never matches.
fn worktrees(home: &Path) -> Vec<PathBuf> {
    fn look(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
        if fs::symlink_metadata(dir.join(".git")).is_ok_and(|m| m.is_file()) {
            return found.push(dir.to_path_buf());
        }
        if depth == 0 || dir.join(".git").exists() {
            return;
        }
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                look(&entry.path(), depth - 1, found);
            }
        }
    }
    let mut found = Vec::new();
    for root in WORKTREES {
        look(&home.join(root), 3, &mut found);
    }
    found.sort();
    found
}

/// Build output below a worktree: folders a build tool made, recognised by what that tool leaves
/// beside or inside them and not by name alone.
fn build_folders(worktree: &Path) -> Vec<PathBuf> {
    fn made_by_a_tool(dir: &Path, name: &str) -> bool {
        let beside = |file: &str| dir.parent().is_some_and(|p| p.join(file).is_file());
        match name {
            "target" => dir.join("CACHEDIR.TAG").is_file() && beside("Cargo.toml"),
            "node_modules" | ".next" | ".turbo" => beside("package.json"),
            ".venv" => dir.join("pyvenv.cfg").is_file(),
            _ => false,
        }
    }
    fn look(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if made_by_a_tool(&path, &name) {
                found.push(path);
            } else if depth > 0 && !name.starts_with('.') && name != "node_modules" {
                look(&path, depth - 1, found);
            }
        }
    }
    let mut found = Vec::new();
    look(worktree, 4, &mut found);
    found.sort();
    found
}

/// Only the folders git ignores. Without an answer from git, nothing.
fn ignored(worktree: &Path, folders: Vec<PathBuf>) -> Vec<PathBuf> {
    let Some(git) = find_tool("git").filter(|_| !folders.is_empty()) else {
        return Vec::new();
    };
    let args = [
        &git.to_string_lossy(),
        "-C",
        &worktree.to_string_lossy(),
        "check-ignore",
        "--stdin",
        "-z",
    ]
    .map(String::from);
    let names: Vec<_> = folders.iter().map(|p| p.to_string_lossy()).collect();
    let out = run_with_input(
        args.to_vec(),
        Some(names.join("\0") + "\0"),
        Duration::from_secs(10),
    );
    let listed: Vec<&str> = out.stdout.split('\0').collect();
    folders
        .into_iter()
        .filter(|p| listed.contains(&p.to_string_lossy().as_ref()))
        .collect()
}

/// When git last did something in this worktree.
fn last_git_use(worktree: &Path) -> Option<SystemTime> {
    let link = fs::read_to_string(worktree.join(".git")).ok()?;
    let git_dir = worktree.join(link.trim().strip_prefix("gitdir:")?.trim());
    ["index", "HEAD", "logs/HEAD"]
        .iter()
        .filter_map(|name| fs::metadata(git_dir.join(name)).ok()?.modified().ok())
        .max()
}

fn within(machine: &Machine, time: Option<SystemTime>, span: Duration) -> bool {
    time.is_some_and(|t| machine.now.duration_since(t).unwrap_or_default() < span)
}

/// Idle worktrees with build output, and how many were left out because they are in use.
fn plan_builds(machine: &Machine) -> (Vec<Plan>, usize) {
    let mut plans = Vec::new();
    let mut busy = 0;
    for worktree in worktrees(&machine.home) {
        let folders = build_folders(&worktree);
        if folders.is_empty() {
            continue;
        }
        // Worktrees without a readable git state are left alone too.
        let used = last_git_use(&worktree);
        if used.is_none() || within(machine, used, IDLE) || machine.occupied(&worktree) {
            busy += 1;
            continue;
        }
        let folders: Vec<PathBuf> = ignored(&worktree, folders)
            .into_iter()
            .filter(|p| safe_folder(p, machine))
            .collect();
        if folders.is_empty() {
            continue;
        }
        let name = |p: Option<&Path>| {
            p.and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let mut kinds: Vec<String> = folders.iter().map(|p| name(Some(p))).collect();
        kinds.sort();
        kinds.dedup();
        let parts: Vec<String> = folders
            .iter()
            .filter_map(|p| {
                let (dev, ino, _) = identity(&fs::symlink_metadata(p).ok()?);
                let rel = p.strip_prefix(&worktree).ok()?;
                Some(format!("{}:{dev}:{ino}", rel.display()))
            })
            .collect();
        let label = name(Some(&worktree));
        plans.push(Plan {
            item: Reclaim {
                id: label.clone(),
                key: format!("build|{}|{}", worktree.display(), parts.join("|")),
                group: Group::Build,
                tier: Tier::Optional,
                title: label,
                detail: format!("{} in {}", kinds.join(", "), name(worktree.parent())),
                path: Some(worktree.to_string_lossy().into_owned()),
                mb: 0.0,
                blocked: None,
            },
            work: Work::Remove(folders),
        });
    }
    (plans, busy)
}

/// A size the way Docker writes it, such as `19.8GB (95%)`.
fn docker_mb(text: &str) -> f64 {
    let text = text.split_whitespace().next().unwrap_or("");
    let split = text
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let value: f64 = text[..split].parse().unwrap_or(0.0);
    let bytes = value
        * match &text[split..] {
            "kB" | "KB" => 1e3,
            "MB" => 1e6,
            "GB" => 1e9,
            "TB" => 1e12,
            _ => 1.0,
        };
    mb(bytes as u64)
}

fn docker_plans(docker: &str, text: &str) -> Vec<Plan> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|row| {
            let size = docker_mb(row["Reclaimable"].as_str()?);
            let (id, title, detail, what, all) = match row["Type"].as_str()? {
                "Build Cache" => (
                    "docker-build",
                    "Docker build cache",
                    "The next image build takes longer",
                    "builder",
                    "--all",
                ),
                "Images" => (
                    "docker-images",
                    "Unused Docker images",
                    "Images no container uses. Volumes and containers stay",
                    "image",
                    "--all",
                ),
                _ => return None,
            };
            Some(Plan {
                item: Reclaim {
                    id: id.into(),
                    key: format!("tool|{id}"),
                    group: Group::Tool,
                    tier: Tier::Optional,
                    title: title.into(),
                    detail: detail.into(),
                    path: None,
                    mb: size,
                    blocked: None,
                },
                work: Work::Command(
                    [docker, what, "prune", all, "--force"]
                        .map(String::from)
                        .to_vec(),
                ),
            })
        })
        .collect()
}

/// Simulators whose iOS version is no longer installed. They cannot start any more.
fn simulator_plan(devices: &Value) -> Option<Plan> {
    let gone: Vec<&Value> = devices["devices"]
        .as_object()?
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .filter(|d| d["isAvailable"].as_bool() == Some(false))
        .collect();
    let bytes: u64 = gone.iter().filter_map(|d| d["dataPathSize"].as_u64()).sum();
    let mut ids: Vec<&str> = gone.iter().filter_map(|d| d["udid"].as_str()).collect();
    if ids.is_empty() {
        return None;
    }
    ids.sort_unstable();
    let mut command: Vec<String> = ["xcrun", "simctl", "delete"].map(String::from).to_vec();
    command.extend(ids.iter().map(|id| id.to_string()));
    Some(Plan {
        item: Reclaim {
            id: "simulators".into(),
            key: format!("tool|simulators|{}", ids.join(",")),
            group: Group::Tool,
            tier: Tier::Optional,
            title: "Simulators that cannot start".into(),
            detail: match ids.len() {
                1 => "1 device whose iOS version is gone".into(),
                n => format!("{n} devices whose iOS version is gone"),
            },
            path: None,
            mb: mb(bytes),
            blocked: None,
        },
        work: Work::Command(command),
    })
}

fn plan_tools(machine: &Machine) -> Vec<Plan> {
    if !machine.ask_tools {
        return Vec::new();
    }
    let mut plans = Vec::new();
    if let Some(docker) = find_tool("docker") {
        let docker = docker.to_string_lossy();
        let out = run(&[&docker, "system", "df", "--format", "{{json .}}"], 20);
        plans.extend(docker_plans(&docker, &out.stdout));
    }
    // Without Xcode, `xcrun` opens an installer.
    if machine
        .home
        .join("Library/Developer/CoreSimulator/Devices")
        .is_dir()
    {
        let out = run(&["xcrun", "simctl", "list", "devices", "--json"], 15);
        plans.extend(
            serde_json::from_str(&out.stdout)
                .ok()
                .and_then(|v| simulator_plan(&v)),
        );
    }
    plans
}

fn folders(work: &Work) -> Vec<PathBuf> {
    match work {
        Work::Empty(path) => vec![path.clone()],
        Work::Remove(paths) => paths.clone(),
        Work::Command(_) => Vec::new(),
    }
}

/// Fill in the size, and hold back anything written to a moment ago.
fn weigh(plan: &mut Plan, machine: &Machine) {
    let folders = folders(&plan.work);
    if folders.is_empty() {
        return;
    }
    let found = measure(&folders);
    plan.item.mb = mb(found.bytes);
    let quiet = match plan.item.group {
        Group::Build => IDLE,
        _ => BUSY,
    };
    if plan.item.blocked.is_none() && within(machine, found.newest, quiet) {
        plan.item.blocked = Some("Written to a moment ago".into());
    }
}

/// List what can be deleted, largest first. Only reads.
pub fn scan(machine: &Machine) -> DiskReport {
    let (builds, mut busy_worktrees) = plan_builds(machine);
    let mut plans = plan_caches(machine);
    plans.extend(builds);
    plans.extend(plan_tools(machine));
    for plan in &mut plans {
        weigh(plan, machine);
    }
    let mut items: Vec<Reclaim> = plans.into_iter().map(|p| p.item).collect();
    items.retain(|i| {
        let busy = i.group == Group::Build && i.blocked.is_some();
        busy_worktrees += usize::from(busy);
        !busy && i.mb >= WORTH_MB
    });
    items.sort_by(|a, b| b.mb.total_cmp(&a.mb));
    DiskReport {
        items,
        busy_worktrees,
    }
}

fn empty_folder(path: &Path) -> std::io::Result<()> {
    let mut first_error = None;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let gone = if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())
        } else {
            fs::remove_file(entry.path())
        };
        if let Err(e) = gone {
            first_error.get_or_insert(e);
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn act(work: &Work) -> Result<(), String> {
    match work {
        Work::Empty(path) => empty_folder(path).map_err(|e| e.to_string()),
        Work::Remove(paths) => paths
            .iter()
            .try_for_each(|p| fs::remove_dir_all(p).map_err(|e| e.to_string())),
        Work::Command(args) => {
            let out = run_owned(args.clone(), 600);
            if out.code == 0 {
                Ok(())
            } else {
                Err(out.stderr.lines().next().unwrap_or("It failed").to_string())
            }
        }
    }
}

/// Delete exactly these items, if they are still what the user saw and still idle.
pub fn clean_on(selected: &[Reclaim], machine: &Machine) -> Vec<CleanResult> {
    let wants = |group| selected.iter().any(|i| i.group == group);
    let mut plans = Vec::new();
    if wants(Group::Cache) {
        plans.extend(plan_caches(machine));
    }
    if wants(Group::Build) {
        plans.extend(plan_builds(machine).0);
    }
    if wants(Group::Tool) {
        plans.extend(plan_tools(machine));
    }
    selected
        .iter()
        .map(|wanted| {
            let result = |outcome, detail: &str, freed_mb| CleanResult {
                title: wanted.title.clone(),
                outcome,
                detail: detail.to_string(),
                freed_mb,
            };
            let Some(plan) = plans.iter_mut().find(|p| p.item.key == wanted.key) else {
                return result(
                    Outcome::Skipped,
                    "It changed or is in use again, so it was left alone",
                    0.0,
                );
            };
            weigh(plan, machine);
            if let Some(why) = &plan.item.blocked {
                return result(
                    Outcome::Skipped,
                    &format!("{why}, so it was left alone"),
                    0.0,
                );
            }
            match act(&plan.work) {
                Ok(()) => result(Outcome::Done, "", plan.item.mb),
                Err(error) => {
                    let left = mb(measure(&folders(&plan.work)).bytes);
                    result(Outcome::Failed, &error, (plan.item.mb - left).max(0.0))
                }
            }
        })
        .collect()
}

/// [`clean_on`] this machine, with a line in the log and the audit file for each item.
pub fn clean(selected: &[Reclaim], paths: &Paths) -> Vec<CleanResult> {
    let results = clean_on(selected, &Machine::this());
    for (item, result) in selected.iter().zip(&results) {
        append_log(
            &paths.log_file,
            &format!(
                "user disk cleanup: {} {:?} {:.0} MB {}",
                item.title, result.outcome, result.freed_mb, result.detail
            ),
            false,
        );
        if result.outcome == Outcome::Done {
            append_jsonl(
                &paths.audit_file,
                &json!({
                    "action": "free_disk_space",
                    "observed_at": now_iso(),
                    "requested_by": "user",
                    "freed_disk_mb": result.freed_mb,
                    "reason": format!("{}, about {:.1} GB", item.title, result.freed_mb / 1024.0),
                }),
            );
        }
    }
    results
}

/// Folders that belong to other apps or that download their contents when read.
const SKIP: &[&str] = &[
    "Library/Containers",
    "Library/Group Containers",
    "Library/CloudStorage",
    "Library/Mobile Documents",
    "Library/Photos",
];

/// Find the largest folders and files under a folder. Only reads.
pub fn biggest(root: &Path, count: usize) -> Biggest {
    let Some(mut walk) = walk(&[root.to_path_buf()]) else {
        return Biggest::default();
    };
    let home = home_dir();
    walk.filter_entry(move |entry| {
        let name = entry.file_name().to_string_lossy();
        !name.ends_with(".photoslibrary")
            && entry
                .path()
                .strip_prefix(&home)
                .map_or(true, |rel| !SKIP.iter().any(|s| rel == Path::new(s)))
    });
    let folders: Mutex<HashMap<PathBuf, u64>> = Mutex::new(HashMap::new());
    let files: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(Vec::new());
    let big = (BIG_FILE_MB * 1_048_576.0) as u64;
    walk.build_parallel().run(|| {
        // Added up per thread, so threads do not wait for each other on every file.
        struct Tally<'a>(HashMap<PathBuf, u64>, &'a Mutex<HashMap<PathBuf, u64>>);
        impl Drop for Tally<'_> {
            fn drop(&mut self) {
                let mut all = self.1.lock().unwrap_or_else(|e| e.into_inner());
                for (path, bytes) in self.0.drain() {
                    *all.entry(path).or_default() += bytes;
                }
            }
        }
        let mut tally = Tally(HashMap::new(), &folders);
        let files = &files;
        Box::new(move |entry| {
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            let Ok(meta) = entry.metadata() else {
                return WalkState::Continue;
            };
            if meta.is_dir() {
                return WalkState::Continue;
            }
            let bytes = on_disk(&meta);
            // Two levels say where to look without listing every parent of one big folder.
            if let Ok(rel) = entry.path().strip_prefix(root) {
                let depth = rel.components().count().saturating_sub(1).min(2);
                if depth > 0 {
                    let folder: PathBuf = rel.components().take(depth).collect();
                    *tally.0.entry(folder).or_default() += bytes;
                }
            }
            if bytes >= big {
                files
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((entry.into_path(), bytes));
            }
            WalkState::Continue
        })
    });
    let top = |mut list: Vec<(PathBuf, u64)>| {
        list.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
        list.into_iter()
            .take(count)
            .map(|(path, bytes)| Sized {
                path: path.to_string_lossy().into_owned(),
                mb: mb(bytes),
            })
            .collect()
    };
    let folders = folders.into_inner().unwrap_or_else(|e| e.into_inner());
    Biggest {
        folders: top(folders
            .into_iter()
            .map(|(p, b)| (root.join(p), b))
            .collect()),
        files: top(files.into_inner().unwrap_or_else(|e| e.into_inner())),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::config::tempfile_dir::TempDir;
    use std::os::unix::fs::symlink;

    const DAY: u64 = 24 * 3600;

    /// A machine whose clock is far enough ahead that files made by the test look old.
    fn machine(dir: &TempDir, days_later: u64) -> Machine {
        Machine {
            home: dir.path.canonicalize().unwrap(),
            user_cache: None,
            commands: Vec::new(),
            working_dirs: Some(Vec::new()),
            now: SystemTime::now() + Duration::from_secs(days_later * DAY),
            ask_tools: false,
        }
    }

    fn file(path: PathBuf, kb: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![7u8; kb * 1024]).unwrap();
    }

    fn git(dir: &Path, args: &[&str]) {
        let mut all = vec!["git", "-C", dir.to_str().unwrap()];
        all.extend(["-c", "user.name=t", "-c", "user.email=t@example.com"]);
        all.extend(args);
        let out = run(&all, 20);
        assert_eq!(out.code, 0, "{args:?}: {}", out.stderr);
    }

    /// A worktree with a Rust build in `target`, a tracked folder also called `target`, and an
    /// evidence folder that git ignores.
    fn worktree(machine: &Machine) -> PathBuf {
        let repo = machine.home.join("code/app");
        file(repo.join("Cargo.toml"), 1);
        file(repo.join("docs/target/CACHEDIR.TAG"), 1);
        file(repo.join("docs/Cargo.toml"), 1);
        fs::write(repo.join(".gitignore"), "/target\n.tmp\nnode_modules\n").unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "start"]);
        let tree = machine.home.join(".t3/worktrees/app/fix-login");
        fs::create_dir_all(tree.parent().unwrap()).unwrap();
        git(
            &repo,
            &["worktree", "add", "-q", tree.to_str().unwrap(), "-b", "fix"],
        );
        file(tree.join("target/CACHEDIR.TAG"), 1);
        file(tree.join("target/debug/app"), 60 * 1024);
        file(tree.join(".tmp/evidence.log"), 60 * 1024);
        file(tree.join("notes.txt"), 1);
        tree
    }

    #[test]
    fn a_cache_is_emptied_but_its_folder_stays() {
        let dir = TempDir::new();
        let m = machine(&dir, 1);
        let cache = m.home.join(".npm/_cacache");
        file(cache.join("content/a"), 60 * 1024);
        let report = scan(&m);
        assert_eq!(report.items.len(), 1);
        let item = &report.items[0];
        assert_eq!((item.id.as_str(), item.tier), ("npm", Tier::Safe));
        assert!(item.mb >= 60.0 && item.mb < 62.0, "{}", item.mb);
        assert!(cache.join("content/a").exists(), "a scan only reads");

        let results = clean_on(&report.items, &m);
        assert_eq!(results[0].outcome, Outcome::Done);
        assert!(cache.exists() && fs::read_dir(&cache).unwrap().next().is_none());
    }

    #[test]
    fn a_cache_in_use_is_left_alone() {
        let dir = TempDir::new();
        let mut m = machine(&dir, 1);
        let kept = m.home.join(".npm/_cacache/content/a");
        file(kept.clone(), 60 * 1024);
        let seen = scan(&m).items;
        assert_eq!(seen[0].blocked, None);

        // npm started after the list was made.
        m.commands = vec!["node /opt/homebrew/bin/npm install".into()];
        assert_eq!(scan(&m).items[0].blocked.as_deref(), Some("npm is running"));
        assert_eq!(clean_on(&seen, &m)[0].outcome, Outcome::Skipped);

        // Or something wrote to it just now.
        let m = machine(&dir, 0);
        assert_eq!(clean_on(&seen, &m)[0].outcome, Outcome::Skipped);
        assert!(kept.exists());
    }

    #[test]
    fn a_linked_cache_folder_is_never_offered() {
        let dir = TempDir::new();
        let m = machine(&dir, 1);
        let outside = m.home.join("Documents/important");
        file(outside.join("thesis.txt"), 60 * 1024);
        fs::create_dir_all(m.home.join(".npm")).unwrap();
        symlink(&outside, m.home.join(".npm/_cacache")).unwrap();
        // The parent can be the link just as well.
        file(m.home.join("Documents/cache/uv/a"), 60 * 1024);
        symlink(m.home.join("Documents/cache"), m.home.join(".cache")).unwrap();
        assert_eq!(scan(&m).items, vec![]);
    }

    #[test]
    fn links_inside_a_cache_are_removed_without_following_them() {
        let dir = TempDir::new();
        let m = machine(&dir, 1);
        let outside = m.home.join("Documents/keep.txt");
        file(outside.clone(), 1);
        file(m.home.join(".npm/_cacache/a"), 60 * 1024);
        symlink(outside.parent().unwrap(), m.home.join(".npm/_cacache/link")).unwrap();
        let results = clean_on(&scan(&m).items, &m);
        assert_eq!(results[0].outcome, Outcome::Done);
        assert!(outside.exists());
    }

    #[test]
    fn only_ignored_build_output_of_idle_worktrees_goes() {
        let dir = TempDir::new();
        let m = machine(&dir, 5);
        let tree = worktree(&m);
        let report = scan(&m);
        assert_eq!(report.items.len(), 1, "{report:?}");
        assert_eq!(report.items[0].title, "fix-login");
        assert_eq!(report.items[0].detail, "target in app");
        assert_eq!(report.items[0].tier, Tier::Optional);

        assert_eq!(clean_on(&report.items, &m)[0].outcome, Outcome::Done);
        assert!(!tree.join("target").exists());
        for kept in ["docs/target/CACHEDIR.TAG", ".tmp/evidence.log", "notes.txt"] {
            assert!(tree.join(kept).exists(), "{kept} must stay");
        }
    }

    #[test]
    fn a_worktree_somebody_uses_is_not_offered() {
        let dir = TempDir::new();
        let idle = machine(&dir, 5);
        let tree = worktree(&idle);
        let seen = scan(&idle).items;

        let mut working = machine(&dir, 5);
        working.working_dirs = Some(vec![tree.join("crates")]);
        let mut started_there = machine(&dir, 5);
        started_there.commands = vec![format!("cargo test --manifest-path {}", tree.display())];
        let mut unknown = machine(&dir, 5);
        unknown.working_dirs = None;
        let recent = machine(&dir, 1);
        for m in [working, started_there, unknown, recent] {
            let report = scan(&m);
            assert_eq!((report.items.len(), report.busy_worktrees), (0, 1));
            assert_eq!(clean_on(&seen, &m)[0].outcome, Outcome::Skipped);
        }
        assert!(tree.join("target/debug/app").exists());
    }

    #[test]
    fn a_rebuilt_folder_does_not_match_the_old_list() {
        let dir = TempDir::new();
        let m = machine(&dir, 5);
        let tree = worktree(&m);
        let seen = scan(&m).items;
        fs::rename(tree.join("target"), tree.join("old")).unwrap();
        file(tree.join("target/CACHEDIR.TAG"), 1);
        assert_eq!(clean_on(&seen, &m)[0].outcome, Outcome::Skipped);
        assert!(tree.join("target").exists());
    }

    #[test]
    fn files_with_other_names_elsewhere_are_not_counted() {
        let dir = TempDir::new();
        let (a, b) = (dir.path.join("a"), dir.path.join("b"));
        file(a.join("one"), 1024);
        fs::create_dir_all(&b).unwrap();
        fs::hard_link(a.join("one"), b.join("two")).unwrap();
        let mbs = |roots: &[&PathBuf]| {
            mb(measure(&roots.iter().map(|p| p.to_path_buf()).collect::<Vec<_>>()).bytes).round()
        };
        assert_eq!((mbs(&[&a]), mbs(&[&a, &b])), (0.0, 1.0));
    }

    #[test]
    fn docker_offers_cache_and_images_but_never_volumes() {
        let text = r#"{"Reclaimable":"6.9GB (72%)","Size":"9.5GB","TotalCount":"31","Type":"Images"}
{"Reclaimable":"12kB (0%)","Size":"40MB","TotalCount":"4","Type":"Containers"}
{"Reclaimable":"3.1GB (88%)","Size":"3.5GB","TotalCount":"9","Type":"Local Volumes"}
{"Reclaimable":"19.8GB","Size":"19.8GB","TotalCount":"402","Type":"Build Cache"}"#;
        let plans = docker_plans("docker", text);
        let ids: Vec<&str> = plans.iter().map(|p| p.item.id.as_str()).collect();
        assert_eq!(ids, ["docker-images", "docker-build"]);
        assert_eq!(plans[1].item.mb.round(), 18883.0);
        for plan in &plans {
            let Work::Command(args) = &plan.work else {
                panic!("Docker deletes its own data")
            };
            assert!(!args.iter().any(|a| a.contains("volume") || a == "system"));
        }
    }

    #[test]
    fn only_simulators_that_cannot_start_are_listed() {
        let devices = json!({"devices": {
            "iOS-26": [{"udid": "A", "isAvailable": true, "dataPathSize": 9_000_000_000u64}],
            "iOS-18": [{"udid": "B", "isAvailable": false, "dataPathSize": 2_147_483_648u64}],
        }});
        let plan = simulator_plan(&devices).unwrap();
        assert_eq!(plan.item.mb, 2048.0);
        let Work::Command(args) = &plan.work else {
            panic!()
        };
        assert_eq!(args.join(" "), "xcrun simctl delete B");
        assert!(simulator_plan(&json!({"devices": {"x": []}})).is_none());
    }

    #[test]
    fn the_biggest_folders_and_files_come_first() {
        let dir = TempDir::new();
        let root = dir.path.canonicalize().unwrap();
        file(root.join("Movies/raw/a.mov"), 210 * 1024);
        file(root.join("code/app/b"), 1024);
        file(root.join("code/app/deep/er/c"), 1024);
        let found = biggest(&root, 10);
        let names: Vec<(&str, f64)> = found
            .folders
            .iter()
            .map(|s| {
                let rel = s.path.strip_prefix(root.to_str().unwrap()).unwrap();
                (rel, s.mb.round())
            })
            .collect();
        assert_eq!(names, [("/Movies/raw", 210.0), ("/code/app", 2.0)]);
        assert_eq!(found.files.len(), 1);
    }
}
