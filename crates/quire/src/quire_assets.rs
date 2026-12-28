//! Quire's asset source: Zed's bundled assets, plus the reference app's tag icons (Lucide, ISC;
//! `assets/icons/tags/LICENSE`) under `quire/icons/tags/<tone>.svg`, the icons of [`QuireIcon`]
//! under `icons/quire/`, and Quire's themes under `themes/quire/`.

use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

pub struct Assets;

const PREFIX: &str = "quire/icons/tags/";

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!("../assets/icons/tags/", $name, ".svg")).as_slice())),*]
    };
}

/// Every tone's icon, by tone name.
const TAG_ICONS: &[(&str, &[u8])] = icons!(
    "inbox",
    "next",
    "open",
    "pending",
    "waiting",
    "active",
    "inactive",
    "someday",
    "maybe",
    "done",
    "ignore",
    "blocked",
    "project",
    "meeting",
    "book",
    "article",
    "quote",
    "insult",
    "synthesize",
    "idea",
    "wisdom",
    "question",
    "doc",
    "learning",
);

/// The asset path of the icon drawn before tags of the tone `name`.
pub fn tag_icon_path(name: &str) -> Option<SharedString> {
    TAG_ICONS
        .iter()
        .any(|(icon, _)| *icon == name)
        .then(|| format!("{PREFIX}{name}.svg").into())
}

macro_rules! quire_icons {
    ($($(#[$note:meta])* $name:ident => $file:literal),* $(,)?) => {
        /// The icons Quire adds to Zed's (Lucide, ISC; the `LICENSE` beside each folder's files).
        /// `ui::Icon` draws a path outside `icons/` as an external image, which never shows, and a
        /// missing file as nothing, so the path and the embedded file both come from here.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum QuireIcon { $($(#[$note])* $name),* }

        impl QuireIcon {
            const ALL: &[Self] = &[$(Self::$name),*];

            pub const fn path(self) -> &'static str {
                match self { $(Self::$name => concat!("icons/quire/", $file, ".svg")),* }
            }

            const fn bytes(self) -> &'static [u8] {
                match self {
                    $(Self::$name => include_bytes!(concat!("../assets/icons/", $file, ".svg"))),*
                }
            }
        }
    };
}

quire_icons! {
    /// The save indicator: a circle when saved, a diamond while saving, a warning triangle.
    Saved => "save/saved",
    Saving => "save/pending",
    SaveFailed => "save/failed",
    /// The header's light and dark appearance toggle.
    Sun => "chrome/sun",
    Moon => "chrome/moon",
    BookOpen => "sidebar/book-open",
    CalendarDays => "sidebar/calendar-days",
    FilePlus => "sidebar/file-plus-corner",
    LayoutTemplate => "sidebar/layout-template",
    Upload => "sidebar/upload",
    /// The due date controls after Write's task lines.
    Calendar => "tasks/calendar",
    ChevronRight => "tasks/chevron-right",
    ChevronsRight => "tasks/chevrons-right",
}

impl QuireIcon {
    pub fn icon(self) -> ui::Icon {
        #[expect(
            clippy::disallowed_methods,
            reason = "the path is one of ours, under icons/"
        )]
        ui::Icon::from_path(self.path())
    }
}

/// Quire Light and Quire Dark, built from the reference app's palettes (`roam-theme.css`, its
/// generated `dark-theme.css`, and `controls.css`). Zed loads every `themes/*.json` asset as a
/// bundled theme family; `preferences` makes them the defaults.
pub const THEMES: &[(&str, &[u8])] = &[(
    "themes/quire/quire.json",
    include_bytes!("../assets/themes/quire.json"),
)];

fn named_asset(path: &str) -> Option<&'static [u8]> {
    let icons = QuireIcon::ALL
        .iter()
        .map(|icon| (icon.path(), icon.bytes()));
    icons
        .chain(THEMES.iter().copied())
        .find_map(|(asset, bytes)| (asset == path).then_some(bytes))
}

fn tag_icon(path: &str) -> Option<&'static [u8]> {
    let name = path.strip_prefix(PREFIX)?.strip_suffix(".svg")?;
    TAG_ICONS
        .iter()
        .find_map(|(icon, bytes)| (*icon == name).then_some(*bytes))
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match tag_icon(path).or_else(|| named_asset(path)) {
            Some(bytes) => Ok(Some(Cow::Borrowed(bytes))),
            None => assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = assets::Assets.list(path)?;
        paths.extend(
            TAG_ICONS
                .iter()
                .map(|(name, _)| format!("{PREFIX}{name}.svg"))
                .filter(|icon| icon.starts_with(path))
                .map(SharedString::from),
        );
        paths.extend(
            QuireIcon::ALL
                .iter()
                .map(|icon| icon.path())
                .chain(THEMES.iter().map(|(theme, _)| *theme))
                .filter(|asset| asset.starts_with(path))
                .map(SharedString::new_static),
        );
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quire_core::tag_tones::TONES;

    #[test]
    fn every_tone_has_an_icon_that_loads_as_svg() {
        for tone in TONES {
            let path = tag_icon_path(tone.name).unwrap_or_else(|| panic!("{}", tone.name));
            let bytes = Assets.load(&path).unwrap().unwrap();
            assert!(bytes.starts_with(b"<svg"), "{path}");
            assert!(Assets.list("quire/icons/").unwrap().contains(&path));
        }
        for icon in QuireIcon::ALL {
            let path = icon.path();
            assert!(
                Assets.load(path).unwrap().unwrap().starts_with(b"<svg"),
                "{path}"
            );
            let folder = &path[..=path.rfind('/').unwrap()];
            assert!(
                Assets
                    .list(folder)
                    .unwrap()
                    .contains(&SharedString::from(path))
            );
        }
        assert_eq!(TAG_ICONS.len(), TONES.len());
        assert!(
            Assets
                .load("fonts/lilex/Lilex-Regular.ttf")
                .unwrap()
                .is_some()
        );
    }
}
