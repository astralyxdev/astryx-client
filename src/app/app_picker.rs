//! Choosing an app for an App condition: a dropdown with a search field
//! and the installed apps, with their icons.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, Context, Focusable, Image, ImageFormat, MouseButton, MouseDownEvent, Window, anchored,
    deferred, div, img, prelude::*, px,
};

use super::AstryxApp;
use crate::theme::{self, color};
use crate::ui::{Icon, caption, icon};

/// App icons, drawn once (`None`: no icon could be made).
#[derive(Default)]
pub struct AppIcons {
    images: HashMap<String, Option<Arc<Image>>>,
    loading: bool,
}

/// Icons drawn per step, so the window stays responsive.
const ICONS_PER_STEP: usize = 6;

impl AstryxApp {
    pub(super) fn open_app_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rules_editor.picker_open = true;
        self.rules_editor.error = None;
        self.rules_editor.value.update(cx, |input, cx| {
            input.clear(cx);
            input.set_placeholder("Search apps", cx);
        });
        window.focus(&self.rules_editor.value.read(cx).focus_handle(cx));
        self.load_app_icons(cx);
        cx.notify();
    }

    pub(super) fn close_app_picker(&mut self, cx: &mut Context<Self>) {
        if self.rules_editor.picker_open {
            self.rules_editor.picker_open = false;
            cx.notify();
        }
    }

    /// Draws the icons of every installed app, a few at a time.
    pub(super) fn load_app_icons(&mut self, cx: &mut Context<Self>) {
        if self.app_icons.loading {
            return;
        }
        self.app_icons.loading = true;
        cx.spawn(async move |this, cx| {
            loop {
                let more = this
                    .update(cx, |this, cx| {
                        let pending: Vec<String> = this
                            .rules_editor
                            .apps
                            .iter()
                            .map(|a| a.path.clone())
                            .filter(|p| !this.app_icons.images.contains_key(p))
                            .take(ICONS_PER_STEP)
                            .collect();
                        for path in &pending {
                            let image = app_icon_image(path);
                            this.app_icons.images.insert(path.clone(), image);
                        }
                        if !pending.is_empty() {
                            cx.notify();
                        }
                        !pending.is_empty()
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(8)).await;
            }
            this.update(cx, |this, _| this.app_icons.loading = false).ok();
        })
        .detach();
    }

    /// An app's icon, or a plain box until (or if not) it's drawn.
    pub(super) fn app_icon(&self, path: &str, size: f32) -> AnyElement {
        match self.app_icons.images.get(path) {
            Some(Some(image)) => img(image.clone()).size(px(size)).flex_shrink_0().into_any_element(),
            _ => div()
                .size(px(size))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::App, size * 0.75))
                .into_any_element(),
        }
    }

    /// The "Choose an app" button, and its dropdown when open.
    pub(super) fn render_app_picker(&self, values: &[String], cx: &mut Context<Self>) -> AnyElement {
        let editor = &self.rules_editor;
        let trigger = div()
            .id("app-picker")
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(38.))
            .px(px(12.))
            .rounded(px(8.))
            .bg(color(theme::BACKGROUND))
            .border_1()
            .border_color(if editor.picker_open {
                color(theme::ACCENT).opacity(0.7)
            } else {
                color(theme::BORDER)
            })
            .cursor_pointer()
            .hover(|s| s.border_color(color(theme::BORDER_STRONG)))
            .child(icon(Icon::Plus, 13.))
            .child(div().flex_1().text_color(color(theme::MUTED)).child("Choose an app…"))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                if !this.rules_editor.picker_open {
                    this.open_app_picker(window, cx);
                }
            }));
        if !editor.picker_open {
            return trigger.into_any_element();
        }

        let typed = editor.value.read(cx).text().to_string();
        let matches = self.app_suggestions(&typed);
        let count = matches.len();
        let rows: Vec<AnyElement> = matches
            .into_iter()
            .enumerate()
            .map(|(i, app)| {
                let added = values.contains(&app.path);
                let path = app.path.clone();
                div()
                    .id(("app-row", i))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(color(theme::HOVER)))
                    .child(self.app_icon(&app.path, 20.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .when(added, |name| name.text_color(color(theme::MUTED)))
                            .child(app.name.clone()),
                    )
                    .when(added, |row| row.child(icon(Icon::Check, 13.).text_color(color(theme::ACCENT))))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !added {
                            this.add_value(&path, cx);
                        }
                        this.close_app_picker(cx);
                    }))
                    .into_any_element()
            })
            .collect();

        let panel = div()
            .id("app-picker-panel")
            .w(px(264.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(6.))
            .rounded(px(10.))
            .bg(color(theme::RAISED))
            .border_1()
            .border_color(color(theme::BORDER_STRONG))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_app_picker(cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(editor.value.clone())
            .child(
                div()
                    .px(px(4.))
                    .flex()
                    .justify_between()
                    .child(caption(if typed.trim().is_empty() { "INSTALLED APPS" } else { "MATCHES" }))
                    .child(caption(count.to_string())),
            )
            .child(if rows.is_empty() {
                div()
                    .px(px(8.))
                    .py(px(14.))
                    .text_size(px(12.))
                    .text_color(color(theme::SUBTLE))
                    .child(if self.rules_editor.apps.is_empty() {
                        "Looking for installed apps…"
                    } else {
                        "No app by that name"
                    })
                    .into_any_element()
            } else {
                div()
                    .id("app-picker-list")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows)
                    .into_any_element()
            });

        div()
            .flex()
            .flex_col()
            .child(trigger)
            .child(
                deferred(anchored().snap_to_window_with_margin(px(8.)).child(div().pt(px(6.)).child(panel)))
                    .with_priority(1),
            )
            .into_any_element()
    }
}

#[cfg(target_os = "macos")]
fn app_icon_image(path: &str) -> Option<Arc<Image>> {
    crate::apps::icon_png(path, 32.).map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)))
}

#[cfg(not(target_os = "macos"))]
fn app_icon_image(_: &str) -> Option<Arc<Image>> {
    None
}
