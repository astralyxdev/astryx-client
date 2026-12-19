use gpui::{Hsla, rgb};

use std::cell::Cell;

pub const BACKGROUND: u32 = 0x000000;
pub const SIDEBAR: u32 = 0x090909;
pub const SURFACE: u32 = 0x101010;
pub const RAISED: u32 = 0x1b1b1b;
pub const HOVER: u32 = 0x242424;
pub const BORDER: u32 = 0x282828;
pub const BORDER_STRONG: u32 = 0x414141;
pub const TEXT: u32 = 0xf6f6f6;
pub const MUTED: u32 = 0xb2b2b2;
pub const SUBTLE: u32 = 0x929292;
pub const TOXIC_GREEN: u32 = 0x65ff00;
pub const ON_ACCENT: u32 = 0x050505;
pub const DANGER: u32 = 0xff8078;

// GPUI renders the app and its shared controls on the same UI thread.
thread_local! {
    static ACCENT: Cell<u32> = const { Cell::new(TOXIC_GREEN) };
}

pub fn accent() -> u32 {
    ACCENT.get()
}

pub fn set_accent(rgb: u32) {
    ACCENT.set(rgb);
}

/// The monospace face: Menlo on macOS, Consolas on Windows.
pub const MONO: &str = if cfg!(target_os = "macos") { "Menlo" } else { "Consolas" };

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}
