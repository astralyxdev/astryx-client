//! Astralyx's GPUI kit: the look and the building blocks of Astryx, for
//! reuse in other apps.
//!
//! - [`theme`]: colours (a dark, neutral palette with one lime accent) and fonts
//! - [`icons`]: Lucide icons compiled in; register [`icons::Assets`] with
//!   `Application::new().with_assets(gpui_kit::Assets)`
//! - buttons ([`button`], [`icon_text_button`], [`icon_button`]) and [`caption`]
//! - [`text_input`]: a single-line text field (call [`text_input::bind_keys`]
//!   once at startup)
//! - [`marquee`]: a name that slides to show its end while hovered
//! - [`menu`]: right-click menus for any view
//! - [`controls`]: segmented control, switch, spinner

pub mod controls;
pub mod icons;
pub mod marquee;
pub mod menu;
pub mod text_input;
pub mod theme;

use gpui::{Div, ElementId, FontWeight, Hsla, SharedString, Stateful, div, prelude::*, px, transparent_black};

pub use icons::{Assets, Icon, icon};

use theme::color;

#[derive(Clone, Copy)]
pub enum ButtonKind {
    /// The accent fill: the one main action.
    Primary,
    Secondary,
    /// Text only, until hovered.
    Ghost,
    Danger,
}

fn button_base(id: impl Into<ElementId>, kind: ButtonKind) -> (Stateful<Div>, Hsla) {
    let (bg, fg, hover, border) = match kind {
        ButtonKind::Primary => (
            color(theme::accent()),
            color(theme::ON_ACCENT),
            color(theme::accent()).opacity(0.85),
            transparent_black(),
        ),
        ButtonKind::Secondary => (
            color(theme::RAISED),
            color(theme::TEXT),
            color(theme::HOVER),
            color(theme::BORDER),
        ),
        ButtonKind::Ghost => (
            transparent_black(),
            color(theme::MUTED),
            color(theme::HOVER),
            transparent_black(),
        ),
        ButtonKind::Danger => (
            transparent_black(),
            color(theme::DANGER),
            color(theme::DANGER).opacity(0.1),
            transparent_black(),
        ),
    };
    let button = div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(32.))
        .px(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .active(|style| style.opacity(0.78));
    (button, fg)
}

/// A text button, 32 px high.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: ButtonKind) -> Stateful<Div> {
    button_base(id, kind).0.child(label.into())
}

/// A button with an icon before its label.
pub fn icon_text_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    label: impl Into<SharedString>,
    kind: ButtonKind,
) -> Stateful<Div> {
    let (button, fg) = button_base(id, kind);
    button
        .pl(px(10.))
        .child(icon(glyph, 14.).text_color(fg))
        .child(label.into())
}

/// A square button with only an icon, 26 px.
pub fn icon_button(id: impl Into<ElementId>, glyph: Icon) -> Stateful<Div> {
    div()
        .id(id)
        .group("icon-button")
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|style| style.bg(color(theme::HOVER)))
        .child(
            icon(glyph, 14.)
                .text_color(color(theme::MUTED))
                .group_hover("icon-button", |s| s.text_color(color(theme::TEXT))),
        )
}

/// A small label in the monospace face.
pub fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(theme::MONO)
        .text_size(px(10.5))
        .text_color(color(theme::SUBTLE))
        .child(text.into())
}
