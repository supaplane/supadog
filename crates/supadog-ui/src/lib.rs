//! supadog's components, built on Fold, the Supaplane design system.

mod assets;
mod brand;
mod controls;
mod graph;
mod limits;
mod motion;
mod surfaces;
mod tokens;

pub use assets::Assets;
pub use brand::{Mood, brand_icon, dog, dog_at, logo, logo_rgba, wordmark};
pub use controls::{
    button, danger, field, ghost, icon_button, keycap, primary, segmented, stepper, unavailable,
};
pub use graph::{DotGraph, core_grid, meter, shares, smooth_meter};
pub use limits::{LimitGraph, Line, Moved};
pub use motion::{reduce_motion, reveal, set_reduce_motion};
pub use surfaces::{
    chip, dialog, empty, facts, figure, icon, notice, page, panel, row, section, small, two_lines,
};
pub use tokens::{FONT, Fold, MONO, apply, apply_fold, init};
