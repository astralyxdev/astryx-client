//! Adding servers: one field for subscription URLs, share links, Amnezia
//! keys or a pasted `.conf`, with a live preview of exactly what will be
//! added (and what can't be read, and why), a drop zone for files, and the
//! formats Astryx understands.

use gpui::{AnyElement, ClickEvent, Context, FontWeight, SharedString, div, prelude::*, px, relative};

use super::{AstryxApp, NextField, PreviousField, describe, read_sources};
use crate::proxy::link::{Connection, Protocol};
use crate::theme::{self, color};
use crate::ui::{ButtonKind, Icon, button, caption, icon, icon_text_button};
use gpui_kit::controls::segmented;

/// What the text in the field would add.
#[derive(Default)]
pub struct Preview {
    pub text: String,
    pub subscriptions: Vec<String>,
    pub servers: Vec<Connection>,
    pub errors: Vec<String>,
}

impl Preview {
    pub fn of(text: &str) -> Preview {
        let (subscriptions, servers, errors) = read_sources(text, "WireGuard");
        Preview {
            text: text.to_string(),
            subscriptions,
            servers,
            errors,
        }
    }

    fn is_empty(&self) -> bool {
        self.subscriptions.is_empty() && self.servers.is_empty()
    }
}

/// Rows shown before "and N more".
const PREVIEW_ROWS: usize = 40;

const FORMATS: [(&str, &str); 4] = [
    ("Subscriptions", "HTTPS links from your provider"),
    (
        "Share links",
        "VLESS, VMess, Trojan, Shadowsocks, Hysteria 2, TUIC,\nSOCKS, HTTP, HTTPS, WireGuard",
    ),
    ("Access keys", "Amnezia (vpn://) and Outline (ss://)"),
    (
        "Files",
        "WireGuard / AmneziaWG (.conf), Xray client (.json), text lists",
    ),
];

impl AstryxApp {
    /// Recomputes the preview when the field's text changed.
    pub(super) fn refresh_add_preview(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if self.add_preview.text != text {
            self.add_preview = Preview::of(&text);
            cx.notify();
        }
    }

    pub(super) fn render_add_dialog(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = &self.add_preview;
        let manual = self.details.active;
        let typed = !preview.text.is_empty();
        let (subs, servers) = (preview.subscriptions.len(), preview.servers.len());
        let add_label = match (subs, servers) {
            _ if manual => "Add server".into(),
            (0, 0) => "Add".to_string(),
            (0, n) => format!("Add {n} server{}", plural(n)),
            (n, 0) => format!("Add {n} subscription{}", plural(n)),
            (s, n) => format!("Add {} items", s + n),
        };

        let header = div()
            .flex()
            .items_start()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(19.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Add existing server"),
                    )
                    .when(!compact, |h| {
                        h.child(super::layout::hint(
                            "Use a provider link, a client file or your server details.",
                        ))
                    }),
            )
            .child(
                div()
                    .id("close-add")
                    .flex_shrink_0()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|s| s.bg(color(theme::HOVER)))
                    .child(icon(Icon::X, 14.))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_add(window, cx))),
            );

        let field = div().flex().flex_col().gap(px(8.)).child(
            div()
                .flex()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(self.input.clone()))
                .child(
                    icon_text_button("paste-add", Icon::Copy, "Paste", ButtonKind::Secondary)
                        .h(px(38.))
                        .flex_shrink_0()
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.paste_into_add(window, cx))),
                ),
        );

        let tabs = segmented(
            "add-method",
            [("Link or file", false), ("Manual entry", true)]
                .into_iter()
                .map(|(title, mode)| {
                    (
                        title,
                        manual == mode,
                        cx.listener(move |this, _: &ClickEvent, window, cx| this.set_entry_mode(mode, window, cx)),
                    )
                })
                .collect(),
        );

        let body = if manual {
            self.render_details(compact, cx)
        } else if typed {
            self.render_preview(preview)
        } else {
            self.render_start(cx)
        };

        let add = {
            let b = icon_text_button("confirm-add", Icon::Plus, add_label, ButtonKind::Primary).pr_4();
            if !manual && preview.is_empty() {
                b.opacity(0.4).cursor_default().into_any_element()
            } else {
                b.on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.submit_add(window, cx)))
                    .into_any_element()
            }
        };
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .pt(px(14.))
            .border_t_1()
            .border_color(color(theme::BORDER))
            .child(
                icon_text_button("import-manage", Icon::Terminal, "Manage via SSH", ButtonKind::Ghost)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.manage_hosts(window, cx))),
            )
            .child(div().flex_1())
            .child(
                button("cancel-add", "Cancel", ButtonKind::Secondary)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_add(window, cx))),
            )
            .child(add);

        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(0.6))
            .child(
                div()
                    .id("add-dialog")
                    .key_context("ServerSetup")
                    .on_action(|_: &NextField, window, _| window.focus_next())
                    .on_action(|_: &PreviousField, window, _| window.focus_prev())
                    // Fits the window: at most 600 wide and 90% of its height.
                    .w(px(600.))
                    .max_w(relative(0.92))
                    .max_h(relative(0.9))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(if compact { 10. } else { 16. }))
                    .p(px(if compact { 16. } else { 24. }))
                    .rounded(px(14.))
                    .bg(color(theme::SIDEBAR))
                    .border_1()
                    .border_color(color(theme::BORDER_STRONG))
                    .shadow_lg()
                    .child(header.flex_shrink_0())
                    .child(tabs)
                    .when(!manual, |dialog| dialog.child(field.flex_shrink_0()))
                    // Header, field and footer stay; the middle scrolls.
                    .child(
                        div()
                            .id(if manual { "manual-body" } else { "add-body" })
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .when_some(self.add_error.clone(), |dialog, error| {
                        dialog.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.))
                                .text_color(color(theme::DANGER))
                                .child(error),
                        )
                    })
                    .child(footer.flex_shrink_0()),
            )
    }

    /// Before anything is typed: the drop zone and what can be added.
    fn render_start(&self, cx: &mut Context<Self>) -> AnyElement {
        let drop_zone = div()
            .id("add-drop")
            .flex_shrink_0()
            .h(px(86.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_dashed()
            .border_color(color(theme::BORDER_STRONG))
            .bg(color(theme::BACKGROUND))
            .cursor_pointer()
            .hover(|s| {
                s.border_color(color(theme::accent()).opacity(0.6))
                    .bg(color(theme::SURFACE))
            })
            .drag_over::<gpui::ExternalPaths>(|s, _, _, _| {
                s.border_color(color(theme::accent()))
                    .bg(color(theme::accent()).opacity(0.06))
            })
            .child(icon(Icon::Subdomains, 18.).text_color(color(theme::accent())))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Choose a file or drop it here"),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.pick_files(window, cx)));

        let formats = div()
            .flex()
            .flex_col()
            .children(FORMATS.iter().enumerate().map(|(i, (title, detail))| {
                div()
                    .flex()
                    .items_start()
                    .gap(px(16.))
                    .py(px(10.))
                    .when(i > 0, |r| r.border_t_1().border_color(color(theme::BORDER)))
                    .child(
                        div()
                            .w(px(108.))
                            .flex_shrink_0()
                            .line_height(px(18.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(*title),
                    )
                    .child(super::layout::hint(*detail).flex_1().min_w_0())
            }));

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(drop_zone)
            .child(formats)
            .into_any_element()
    }

    /// What the field would add, server by server.
    fn render_preview(&self, preview: &Preview) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        for url in preview.subscriptions.iter().take(PREVIEW_ROWS) {
            rows.push(row(
                icon(Icon::Cloud, 15.)
                    .text_color(color(theme::accent()))
                    .into_any_element(),
                "Subscription".into(),
                crate::proxy::subscription::redact(url)
                    .trim_end_matches("/…")
                    .to_string()
                    .into(),
                "Syncs after import".into(),
                false,
            ));
        }
        for server in preview.servers.iter().take(PREVIEW_ROWS - rows.len()) {
            rows.push(row(
                badge(server.protocol),
                server.name.clone().into(),
                describe(server).into(),
                server.endpoint().into(),
                false,
            ));
        }
        for error in preview.errors.iter().take(PREVIEW_ROWS - rows.len()) {
            rows.push(row(
                icon(Icon::Alert, 15.)
                    .text_color(color(theme::DANGER))
                    .into_any_element(),
                "Can't be added".into(),
                error.clone().into(),
                SharedString::default(),
                true,
            ));
        }
        let total = preview.subscriptions.len() + preview.servers.len() + preview.errors.len();
        let hidden = total - rows.len();

        let summary = {
            let mut parts = Vec::new();
            if !preview.servers.is_empty() {
                parts.push(format!(
                    "{} server{}",
                    preview.servers.len(),
                    plural(preview.servers.len())
                ));
            }
            if !preview.subscriptions.is_empty() {
                parts.push(format!(
                    "{} subscription{}",
                    preview.subscriptions.len(),
                    plural(preview.subscriptions.len())
                ));
            }
            if !preview.errors.is_empty() {
                parts.push(format!("{} skipped", preview.errors.len()));
            }
            if parts.is_empty() {
                "Nothing recognised yet".to_string()
            } else {
                parts.join(" · ")
            }
        };

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .min_h_0()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(caption("PREVIEW"))
                    .child(caption(summary.to_uppercase())),
            )
            .child(if total == 0 {
                div()
                    .h(px(64.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .text_size(px(12.5))
                    .text_color(color(theme::SUBTLE))
                    .child("No links found. They start with https://, vless://, ss://, vpn://…")
                    .into_any_element()
            } else {
                div()
                    .id("add-preview")
                    .rounded(px(10.))
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .children(rows.into_iter().enumerate().map(|(i, r)| {
                        div()
                            .when(i > 0, |d| d.border_t_1().border_color(color(theme::BORDER)))
                            .child(r)
                    }))
                    .when(hidden > 0, |list| {
                        list.child(
                            div()
                                .h(px(34.))
                                .flex()
                                .items_center()
                                .px(px(14.))
                                .border_t_1()
                                .border_color(color(theme::BORDER))
                                .text_size(px(12.))
                                .text_color(color(theme::SUBTLE))
                                .child(format!("and {hidden} more")),
                        )
                    })
                    .into_any_element()
            })
            .into_any_element()
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// The protocol, short, in a fixed-size box.
fn badge(protocol: Protocol) -> AnyElement {
    div()
        .w(px(56.))
        .h(px(20.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .bg(color(theme::accent()).opacity(0.12))
        .font_family(theme::MONO)
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(theme::accent()))
        .child(protocol.label())
        .into_any_element()
}

/// One preview row: a mark, the name and what it is, and where it goes.
fn row(mark: AnyElement, title: SharedString, detail: SharedString, right: SharedString, error: bool) -> AnyElement {
    div()
        .h(px(48.))
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(14.))
        .child(div().w(px(56.)).flex_shrink_0().flex().justify_center().child(mark))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .when(error, |d| d.text_color(color(theme::DANGER)))
                        .child(title),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(color(theme::MUTED))
                        .child(detail),
                ),
        )
        .when(!right.is_empty(), |r| {
            r.child(
                div()
                    .flex_shrink_0()
                    .max_w(px(190.))
                    .truncate()
                    .font_family(theme::MONO)
                    .text_size(px(11.))
                    .text_color(color(theme::SUBTLE))
                    .child(right),
            )
        })
        .into_any_element()
}
