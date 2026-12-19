//! Re-export the palette and fonts used by the bundled UI components.

pub use gpui_kit::theme::*;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tint {
    Lime,
    White,
    #[default]
    #[serde(other)]
    Green,
}

impl Tint {
    pub const ALL: [Self; 3] = [Self::Green, Self::Lime, Self::White];

    pub fn label(self) -> &'static str {
        match self {
            Self::Green => "Toxic green",
            Self::Lime => "Lime",
            Self::White => "White",
        }
    }

    pub fn rgb(self) -> u32 {
        match self {
            Self::Green => TOXIC_GREEN,
            Self::Lime => 0xcef568,
            Self::White => 0xffffff,
        }
    }

    pub fn icon_png(self) -> &'static [u8] {
        match self {
            Self::Green => include_bytes!("../assets/logo/logo-512.png"),
            Self::Lime => include_bytes!("../assets/logo/lime-512.png"),
            Self::White => include_bytes!("../assets/logo/white-512.png"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub accent: Tint,
    pub icon: Tint,
    pub grid: bool,
}
