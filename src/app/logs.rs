//! Developer mode's log panel, docked under the servers.

use std::time::Duration;

use gpui::{ClickEvent, ClipboardItem, Context, Hsla, div, prelude::*, px};

use super::AstryxApp;
use crate::log::{self, Level};
use crate::theme::{self, color};
use crate::ui::{ButtonKind, Icon, caption, icon, icon_button, icon_text_button};

const HEIGHT: f32 = 250.;
/// How often the panel looks for lines written by background work.
const POLL: Duration = Duration::from_millis(250);
/// Within this distance of the end, the panel follows new lines.
const FOLLOW_SLACK: f32 = 24.;

impl AstryxApp {
    pub(super) fn set_dev_mode(&mut self, on: bool, cx: &mut Context<Self>) {
        self.store.dev_mode = on;
        self.save();
        log::info("app", if on { "developer mode on" } else { "developer mode off" });
        self.log_poll = on.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(POLL).await;
                    let alive = this
                        .update(cx, |this, cx| {
                            if log::version() != this.logs_seen {
                                cx.notify();
                            }
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                }
            })
        });
        cx.notify();
    }

    /// Keeps the panel at the newest line, unless you've scrolled up.
    pub(super) fn follow_logs(&mut self) {
        let version = log::version();
        if version == self.logs_seen {
            return;
        }
        self.logs_seen = version;
        let distance_from_end =
            f32::from(self.logs_scroll.max_offset().height) + f32::from(self.logs_scroll.offset().y);
        if distance_from_end <= FOLLOW_SLACK {
            self.logs_scroll.scroll_to_bottom();
        }
    }

    pub(super) fn render_logs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entries: Vec<_> = log::entries()
            .into_iter()
            .filter(|e| self.logs_debug || e.level != Level::Debug)
            .collect();
        let count = entries.len();
        let show_debug = self.logs_debug;

        div()
            .id("logs-panel")
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let entries = this.logs_menu();
                    this.show_menu(event.position, entries, cx);
                }),
            )
            .flex_shrink_0()
            .h(px(HEIGHT))
            .max_h(gpui::relative(0.36))
            .flex()
            .flex_col()
            .bg(color(theme::SIDEBAR))
            .border_t_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(36.))
                    .px(px(super::CONTENT_PADDING))
                    .border_b_1()
                    .border_color(color(theme::BORDER))
                    .child(icon(Icon::Terminal, 13.).text_color(color(theme::MUTED)))
                    .child(caption("LOGS").text_color(color(theme::MUTED)))
                    .child(caption(count.to_string()))
                    .child(div().flex_1())
                    .child(
                        icon_text_button(
                            "logs-debug",
                            Icon::Bug,
                            if show_debug { "Hide debug" } else { "Show debug" },
                            ButtonKind::Ghost,
                        )
                        .h(px(24.))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.logs_debug = !this.logs_debug;
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_text_button("logs-copy", Icon::Copy, "Copy", ButtonKind::Ghost)
                            .h(px(24.))
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(log::as_text()));
                            })),
                    )
                    .child(
                        icon_text_button("logs-clear", Icon::Trash, "Clear", ButtonKind::Ghost)
                            .h(px(24.))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                log::clear();
                                this.logs_seen = log::version();
                                cx.notify();
                            })),
                    )
                    .child(div().w(px(1.)).h(px(16.)).mx(px(4.)).bg(color(theme::BORDER)))
                    .child(icon_button("logs-close", Icon::X).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| this.set_dev_mode(false, cx),
                    ))),
            )
            .child(
                div()
                    .id("logs")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.logs_scroll)
                    .px(px(super::CONTENT_PADDING))
                    .py(px(6.))
                    .font_family(theme::MONO)
                    .text_size(px(11.))
                    .line_height(px(17.))
                    .when(entries.is_empty(), |list| {
                        list.child(div().text_color(color(theme::SUBTLE)).child("Nothing logged yet."))
                    })
                    .children(entries.into_iter().map(|entry| {
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(64.))
                                    .text_color(color(theme::SUBTLE))
                                    .child(format!("{:>9.3}", entry.at.as_secs_f64())),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(40.))
                                    .text_color(level_color(entry.level))
                                    .child(entry.level.label()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(92.))
                                    .text_color(color(theme::MUTED))
                                    .child(entry.target),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(if entry.level == Level::Debug {
                                        color(theme::MUTED)
                                    } else {
                                        color(theme::TEXT)
                                    })
                                    .child(entry.message),
                            )
                    })),
            )
    }
}

fn level_color(level: Level) -> Hsla {
    match level {
        Level::Debug => color(theme::SUBTLE),
        Level::Info => color(theme::MUTED),
        Level::Warn => color(0xe8b04a),
        Level::Error => color(theme::DANGER),
    }
}
