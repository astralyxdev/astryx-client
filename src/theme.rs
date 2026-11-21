use gpui::{Hsla, rgb};

pub const BACKGROUND: u32 = 0x0e0e0d;
pub const SIDEBAR: u32 = 0x121211;
pub const SURFACE: u32 = 0x161615;
pub const RAISED: u32 = 0x1d1d1b;
pub const HOVER: u32 = 0x232320;
pub const BORDER: u32 = 0x262624;
pub const BORDER_STRONG: u32 = 0x3a3a36;
pub const TEXT: u32 = 0xecebe6;
pub const MUTED: u32 = 0x8f8e87;
pub const SUBTLE: u32 = 0x5f5e58;
/// The one signal colour: what's selected, and the primary action.
pub const ACCENT: u32 = 0xd2f25c;
pub const ON_ACCENT: u32 = 0x11120c;
pub const DANGER: u32 = 0xf2765f;

pub const MONO: &str = "Menlo";

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}
