//! Small controls: a segmented control, a switch, and a spinner.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, Transformation, Window,
    div, percentage, prelude::*, px,
};

use crate::icons::{Icon, icon};
use crate::theme::{self, color};

type Listener = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Options side by side, 36 px high; the chosen one is raised. Each option
/// is `(label, selected, on_click)`; options share the width equally.
pub fn segmented(
    id: &'static str,
    options: Vec<(&'static str, bool, impl Fn(&ClickEvent, &mut Window, &mut App) + 'static)>,
) -> impl IntoElement {
    let options: Vec<(&'static str, bool, Listener)> = options
        .into_iter()
        .map(|(label, selected, listener)| (label, selected, Box::new(listener) as Listener))
        .collect();
    div()
        .flex()
        .flex_shrink_0()
        .gap(px(2.))
        .p(px(3.))
        .h(px(36.))
        .rounded(px(8.))
        .bg(color(theme::BACKGROUND))
        .border_1()
        .border_color(color(theme::BORDER))
        .children(options.into_iter().enumerate().map(|(i, (label, selected, listener))| {
            div()
                .id((id, i))
                .flex()
                .flex_1()
                .justify_center()
                .items_center()
                .px(px(11.))
                .rounded(px(6.))
                .text_size(px(12.5))
                .cursor_pointer()
                .when(selected, |o| {
                    o.bg(color(theme::RAISED))
                        .text_color(color(theme::TEXT))
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!selected, |o| {
                    o.text_color(color(theme::MUTED))
                        .hover(|s| s.text_color(color(theme::TEXT)))
                })
                .child(label)
                .on_click(listener)
        }))
}

/// An on/off switch, 38 × 22 px; the accent when on.
pub fn switch(
    id: impl Into<ElementId>,
    on: bool,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .flex_shrink_0()
        .w(px(38.))
        .h(px(22.))
        .p(px(3.))
        .rounded_full()
        .cursor_pointer()
        .flex()
        .when(on, |s| s.justify_end().bg(color(theme::accent())))
        .when(!on, |s| s.bg(color(theme::BORDER_STRONG)))
        .child(
            div()
                .size(px(16.))
                .rounded_full()
                .bg(if on { color(theme::ON_ACCENT) } else { color(theme::TEXT) }),
        )
        .on_click(listener)
        .into_any_element()
}

/// A turning refresh icon in the accent; `key` keeps each spinner's own
/// animation.
pub fn spinner(key: &str, size: f32) -> impl IntoElement + use<> {
    icon(Icon::Refresh, size)
        .text_color(color(theme::accent()))
        .with_animation(
            ElementId::Name(format!("spin-{key}").into()),
            Animation::new(Duration::from_millis(900)).repeat(),
            |svg, t| svg.with_transformation(Transformation::rotate(percentage(t))),
        )
}
