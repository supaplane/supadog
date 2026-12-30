//! supadog core: metrics, attribution, actions, snapshots, API, installer.
//! Original clean-room implementation; see `docs/CLEAN_ROOM.md`.

pub mod actions;
pub mod collector;
pub mod config;
pub mod harnesses;
pub mod install;
pub mod remote;
pub mod server;
pub mod util;
pub mod watchdog;

pub use config::{Paths, home_paths, load_config};
pub use util::{SCHEMA_VERSION, VERSION};
