//! Lucide icons (ISC licence, see the header in each file), compiled into
//! the binary and served to GPUI as assets.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString, Svg, prelude::*, px, svg};

macro_rules! icons {
    ($($variant:ident => $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum Icon {
            $($variant),*
        }

        impl Icon {
            pub fn path(self) -> &'static str {
                match self {
                    $(Icon::$variant => concat!("icons/", $file, ".svg")),*
                }
            }
        }

        const FILES: &[(&str, &[u8])] = &[
            $((
                concat!("icons/", $file, ".svg"),
                include_bytes!(concat!("../assets/icons/", $file, ".svg")),
            )),*
        ];
    };
}

icons! {
    Activity => "activity",
    Alert => "triangle-alert",
    App => "box",
    Bug => "bug",
    Check => "check",
    ChevronDown => "chevron-down",
    ChevronRight => "chevron-right",
    Clock => "clock",
    Cloud => "cloud",
    Copy => "copy",
    Globe => "globe",
    Grid => "layout-grid",
    History => "history",
    Link => "link",
    List => "list",
    More => "more",
    Mask => "code-xml",
    Plus => "plus",
    Refresh => "refresh-cw",
    Rules => "sliders-horizontal",
    Search => "search",
    Server => "server",
    Settings => "settings",
    ShieldBolt => "shield-bolt",
    Star => "star",
    StarFilled => "star-filled",
    Subdomains => "folder-tree",
    Terminal => "terminal",
    Trash => "trash-2",
    Unplug => "unplug",
    X => "x",
    Zap => "zap",
}

/// An icon at `size` px, muted unless coloured with `.text_color()` (an
/// SVG doesn't take its parent's text colour).
pub fn icon(icon: Icon, size: f32) -> Svg {
    svg()
        .path(icon.path())
        .size(px(size))
        .flex_shrink_0()
        .text_color(crate::theme::color(crate::theme::MUTED))
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(FILES
            .iter()
            .find(|(file, _)| *file == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(FILES
            .iter()
            .filter(|(file, _)| file.starts_with(path))
            .map(|(file, _)| SharedString::from(*file))
            .collect())
    }
}
