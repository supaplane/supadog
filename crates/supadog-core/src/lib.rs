//! supadog core: metrics, attribution, actions, snapshots, API, installer.
//! Original clean-room implementation; see `docs/CLEAN_ROOM.md`.

pub mod actions;
pub mod ai;
pub mod cleanup;
pub mod collector;
pub mod config;
pub mod disk;
pub mod harnesses;
pub mod history;
pub mod inspector;
pub mod install;
pub mod mcp;
pub mod processes;
pub mod pulse;
pub mod remote;
pub mod server;
pub mod tokens;
pub mod util;
pub mod watchdog;

pub use config::{Paths, home_paths, load_config};
pub use util::{SCHEMA_VERSION, VERSION};
