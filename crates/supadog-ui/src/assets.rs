//! supadog's marks on top of the component library's icons.

use std::borrow::Cow;

use gpui_kit::assets::AllAssets;
use gpui_kit::{AssetSource, Result, SharedString};

pub struct Assets;

macro_rules! bundled {
    ($($file:literal),* $(,)?) => {
        /// Asset path and contents. The path is the file's place under `assets/`.
        pub(crate) const BUNDLED: &[(&str, &[u8])] = &[
            $((concat!("supadog/", $file), include_bytes!(concat!("../assets/", $file)))),*
        ];
    };
}

bundled![
    "logo/supadog.svg",
    "logo/supadog-ear.svg",
    "logo/supadog-head.svg",
    "brands/amp.svg",
    "brands/anthropic.svg",
    "brands/antigravity.svg",
    "brands/ao.svg",
    "brands/claude.svg",
    "brands/codex.svg",
    "brands/cursor.svg",
    "brands/custom.svg",
    "brands/docker.svg",
    "brands/gemini.svg",
    "brands/githubcopilot.svg",
    "brands/grok.svg",
    "brands/lmstudio.svg",
    "brands/meta.svg",
    "brands/minimax.svg",
    "brands/mongodb.svg",
    "brands/muse.svg",
    "brands/mysql.svg",
    "brands/ollama.svg",
    "brands/openai.svg",
    "brands/opencode.svg",
    "brands/openrouter.svg",
    "brands/pi.svg",
    "brands/postgres.svg",
    "brands/redis.svg",
    "brands/sqlite.svg",
    "brands/t3.svg",
    "brands/xai.svg",
];

/// Inter for the interface and JetBrains Mono for code, in the weights Fold uses.
pub(crate) const FONTS: [&[u8]; 5] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf"),
];

pub(crate) fn bundled(path: &str) -> Option<&'static [u8]> {
    BUNDLED
        .iter()
        .find_map(|(name, bytes)| (*name == path).then_some(*bytes))
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match bundled(path) {
            Some(bytes) => Ok(Some(Cow::Borrowed(bytes))),
            // The whole icon set, since pages use more than the components do.
            None => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut found = AllAssets.list(path)?;
        found.extend(
            BUNDLED
                .iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| SharedString::from(*name)),
        );
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_outside_the_component_set_load_too() {
        for name in ["stethoscope", "brush-cleaning", "server", "check"] {
            let icon = Assets.load(&format!("icons/{name}.svg")).unwrap();
            assert!(icon.is_some_and(|bytes| !bytes.is_empty()), "{name}");
        }
    }

    #[test]
    fn supadog_marks_load_and_are_listed() {
        assert!(Assets.load("supadog/logo/supadog.svg").unwrap().is_some());
        assert_eq!(Assets.list("supadog/").unwrap().len(), BUNDLED.len());
    }
}
