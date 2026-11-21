pub mod icons;
pub mod text_input;

use gpui::{Div, ElementId, FontWeight, Hsla, SharedString, Stateful, div, prelude::*, px, transparent_black};

pub use icons::{Icon, icon};

use crate::theme::{self, color};

#[derive(Clone, Copy)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

fn button_base(id: impl Into<ElementId>, kind: ButtonKind) -> (Stateful<Div>, Hsla) {
    let (bg, fg, hover, border) = match kind {
        ButtonKind::Primary => (
            color(theme::ACCENT),
            color(theme::ON_ACCENT),
            color(theme::ACCENT).opacity(0.85),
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
        .h(px(28.))
        .px(px(10.))
        .rounded(px(6.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |style| style.bg(hover));
    (button, fg)
}

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
) -> Stateful<Div> {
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
        .pl(px(8.))
        .child(icon(glyph, 13.).text_color(fg))
        .child(label.into())
}

/// A square button with only an icon.
pub fn icon_button(id: impl Into<ElementId>, glyph: Icon) -> Stateful<Div> {
    div()
        .id(id)
        .group("icon-button")
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|style| style.bg(color(theme::HOVER)))
        .child(
            icon(glyph, 14.)
                .text_color(color(theme::MUTED))
                .group_hover("icon-button", |s| s.text_color(color(theme::TEXT))),
        )
}

/// Small label in the monospace face.
pub fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(theme::MONO)
        .text_size(px(10.))
        .text_color(color(theme::SUBTLE))
        .child(text.into())
}
