//! Shared chrome for the library, setup, settings and diagnostic tools.
use gpui::{Div, ElementId, FontWeight, SharedString, Stateful, div, prelude::*, px};

use super::{CONTENT_PADDING, titlebar_double_click};
use crate::theme::{self, color};
use crate::ui::{Icon, icon};

/// Actions follow the title block. Extra rows (search, usage) align to the
/// same gutters as the scrolling body.
pub(super) fn header(
    title: impl Into<SharedString>,
    summary: impl Into<SharedString>,
    actions: impl IntoElement,
) -> Stateful<Div> {
    div()
        .id("page-header")
        .on_click(titlebar_double_click)
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(16.))
        .px(px(CONTENT_PADDING))
        .pt(px(24.))
        .pb(px(20.))
        .border_b_1()
        .border_color(color(theme::BORDER))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(22.))
                                .line_height(px(28.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title.into()),
                        )
                        .child(hint(summary)),
                )
                .child(actions),
        )
}

pub(super) fn hint(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.5))
        .line_height(px(18.))
        .text_color(color(theme::MUTED))
        .child(text.into())
}

pub(super) fn scroll_body(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(CONTENT_PADDING))
        .pt(px(20.))
        .pb(px(CONTENT_PADDING))
}

pub(super) fn sidebar_row(id: impl Into<ElementId>, glyph: Icon, selected: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(px(10.))
        .h(px(36.))
        .px(px(10.))
        .rounded(px(8.))
        .cursor_pointer()
        .when(selected, |row| {
            row.bg(color(theme::accent()).opacity(0.09))
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!selected, |row| {
            row.text_color(color(theme::TEXT).opacity(0.82))
                .hover(|s| s.bg(color(theme::HOVER)).text_color(color(theme::TEXT)))
        })
        .child(icon(glyph, 16.).text_color(color(if selected { theme::accent() } else { theme::MUTED })))
}
