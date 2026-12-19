use gpui::{
    Animation, AnimationExt, ClickEvent, Context, Div, FontWeight, Image, ImageFormat, ObjectFit, SharedString,
    Stateful, StyledImage, Window, div, ease_out_quint, img, linear_color_stop, linear_gradient, prelude::*, px,
    relative,
};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use super::{AstryxApp, CONTENT_PADDING, Source, layout};
use crate::theme::{self, color};
use crate::ui::{ButtonKind, Icon, button, caption, icon, icon_text_button};

impl AstryxApp {
    pub(super) fn open_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming = None;
        self.source = Source::Welcome;
        self.home_scroll.set_offset(Default::default());
        self.server_search.update(cx, |f, cx| f.clear(cx));
        window.focus(&self.focus_handle);
        cx.notify();
    }

    pub(super) fn welcome_library(&self, wide: bool, cx: &mut Context<Self>) -> Div {
        let count = self.total_servers();
        let subs = self.store.subscriptions.len();
        let mut summary = format!("{count} {}", if count == 1 { "server" } else { "servers" });
        if subs > 0 {
            summary.push_str(&format!(
                " · {subs} {}",
                if subs == 1 { "subscription" } else { "subscriptions" }
            ));
        }
        let title = |label: &'static str| div().font_weight(FontWeight::SEMIBOLD).text_size(px(16.)).child(label);
        let recent: Vec<_> = self
            .store
            .recent
            .iter()
            .filter_map(|id| self.store.servers().find(|c| &c.id == id))
            .collect();
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(
                div()
                    .id("welcome-header")
                    .on_click(super::titlebar_double_click)
                    .relative()
                    .flex_shrink_0()
                    .h(px(if wide { 162. } else { 142. }))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .items_start()
                    .gap(px(7.))
                    .child(
                        div()
                            .absolute()
                            .right(px(-CONTENT_PADDING))
                            .top(px(-20.))
                            .bottom(px(-10.))
                            .w(relative(if wide { 0.73 } else { 0.60 }))
                            .max_w(px(510.))
                            .child(earth(true, self.store.appearance.accent)),
                    )
                    .child(
                        div()
                            .relative()
                            .text_size(px(if wide { 30. } else { 26. }))
                            .line_height(px(36.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Welcome back"),
                    )
                    .child(layout::hint(summary).relative())
                    .child(self.library_actions(cx).relative().mt(px(12.))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(title("Recent connections"))
                            .when(!recent.is_empty(), |s| {
                                s.child(
                                    button("clear-recent", "Clear", ButtonKind::Ghost)
                                        .h(px(26.))
                                        .text_size(px(12.))
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.store.recent.clear();
                                            this.save();
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .child(if recent.is_empty() {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .rounded(px(9.))
                            .px(px(14.))
                            .py(px(12.))
                            .border_1()
                            .border_color(color(theme::BORDER))
                            .child(icon(Icon::History, 15.))
                            .child(layout::hint("Connect to a server to see it here."))
                    } else {
                        let full = wide || recent.len() < 3;
                        div()
                            .grid()
                            .grid_cols(recent.len() as u16)
                            .gap(px(10.))
                            .children(recent.into_iter().map(|server| self.recent_server(server, full, cx)))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(title("All my servers"))
                            .child(caption(count.to_string())),
                    )
                    .child(self.library_controls(cx)),
            )
    }

    fn recent_server(&self, server: &crate::proxy::Connection, full: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = server.id.clone();
        let current = self.tunnel.server.as_ref().is_some_and(|s| s.id == id);
        let active = current && self.tunnel.status != super::footer::Status::Disconnected;
        let (flag, name) = super::split_flag(&server.name);
        let name = super::display_name(name, server);
        let warning = active && self.tunnel.attention == Some(super::footer::Attention::ProxyOff);
        let accent = color(if warning {
            super::footer::PROXY_WARNING
        } else {
            theme::accent()
        });
        let (glyph, meta) = if warning {
            (Icon::Alert, "Proxy off".to_owned())
        } else if active && self.is_connected() {
            (Icon::Check, "Connected".to_owned())
        } else if active {
            (Icon::Clock, "Connecting…".to_owned())
        } else if full {
            (Icon::Zap, super::describe(server))
        } else {
            (Icon::Zap, server.protocol.label().to_string())
        };
        let key = format!("recent-{id}");
        div()
            .id(SharedString::from(key.clone()))
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(9.))
            .p(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::SURFACE))
            .when(active, |s| s.border_color(accent.opacity(0.5)).bg(accent.opacity(0.08)))
            .when(!active, |s| {
                s.cursor_pointer()
                    .hover(|s| s.border_color(accent.opacity(0.5)).bg(color(theme::RAISED)))
            })
            .on_hover(self.name_hover_listener(key.clone(), cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .child(match flag {
                        Some((flag, _)) => div().text_size(px(19.)).line_height(px(21.)).child(flag),
                        None => div().child(icon(Icon::Globe, 17.)),
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.sliding_name(key, name)),
                    )
                    .when(full, |s| s.child(icon(glyph, 14.).text_color(accent))),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(if active { accent } else { color(theme::MUTED) })
                    .child(meta),
            )
            .when(!active, |s| {
                s.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.connect_saved(id.clone(), cx);
                }))
            })
    }

    pub(super) fn render_welcome(&self, height: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = height < 585.;
        // Preserve the horizon when the window is wide but shallow.
        let art_width = ((height - 300.) * 2.25).clamp(360., 1150.);
        let options = div()
            .w_full()
            .max_w(px(492.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                option(
                    "welcome-import",
                    Icon::Plus,
                    "Add existing server",
                    "Use a link, a config file or your server details.",
                    true,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_add(window, cx))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(
                        option(
                            "welcome-create",
                            Icon::Server,
                            "Create server",
                            "Set up Xray on your VPS.",
                            false,
                        )
                        .flex_1()
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_admin(window, cx))),
                    )
                    .child(
                        option(
                            "welcome-manage",
                            Icon::Terminal,
                            "Manage servers",
                            "Open a host over SSH.",
                            false,
                        )
                        .flex_1()
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.manage_hosts(window, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(
                        icon_text_button("welcome-paste", Icon::Copy, "Paste from clipboard", ButtonKind::Ghost)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.open_add(window, cx);
                                this.paste_into_add(window, cx);
                            })),
                    )
                    .child(div().w(px(1.)).h(px(14.)).bg(color(theme::BORDER_STRONG)))
                    .child(
                        icon_text_button("welcome-file", Icon::Subdomains, "Import file…", ButtonKind::Ghost)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.pick_files(window, cx))),
                    ),
            );

        div()
            .id("welcome")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .flex_grow()
                    .flex_basis(px(0.))
                    .min_h(px(if compact { 142. } else { 225. }))
                    .w_full()
                    .max_w(px(art_width))
                    .max_h(px(470.))
                    .child(earth(false, self.store.appearance.accent)),
            )
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .w_full()
                    .mt(px(if compact { -12. } else { -24. }))
                    .px(px(CONTENT_PADDING))
                    .pb(px(if compact { 12. } else { 44. }))
                    .child(
                        div()
                            .text_size(px(if compact { 29. } else { 36. }))
                            .line_height(px(if compact { 36. } else { 44. }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .mb(px(if compact { 18. } else { 28. }))
                            .child("Welcome to Astryx"),
                    )
                    .child(options),
            )
            .child(div().flex_grow().max_h(px(80.)))
    }
}

/// Keep the original art in the executable. Decoding and GPU uploads are
/// shared between first launch and the populated home page.
fn earth(side: bool, tint: theme::Tint) -> impl IntoElement {
    static ART: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../../assets/orbit.png").to_vec(),
        ))
    });
    let edge = |angle, from, to| {
        linear_gradient(
            angle,
            linear_color_stop(gpui::black().opacity(from), 0.),
            linear_color_stop(gpui::black().opacity(to), 1.),
        )
    };
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .child(
            img(ART.clone())
                .grayscale(tint == theme::Tint::White)
                .object_fit(ObjectFit::Cover)
                .absolute()
                .inset_0()
                .size_full(),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(relative(if side { 0.46 } else { 0.15 }))
                .bg(edge(90., 1., 0.)),
        )
        .child(
            div()
                .absolute()
                .right_0()
                .top_0()
                .bottom_0()
                .w(relative(if side { 0.06 } else { 0.15 }))
                .bg(edge(90., 0., 1.)),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(relative(if side { 0.36 } else { 0.47 }))
                .bg(edge(180., 0., 1.)),
        )
        .with_animation(
            "orbit-in",
            Animation::new(Duration::from_millis(560)).with_easing(ease_out_quint()),
            |panel, t| panel.opacity(t).top(px((1. - t) * 9.)),
        )
}

fn option(id: &'static str, glyph: Icon, label: &'static str, detail: &'static str, primary: bool) -> Stateful<Div> {
    let ink = color(if primary { theme::ON_ACCENT } else { theme::TEXT });
    let accent = color(theme::accent());
    div()
        .id(id)
        .group("welcome-option")
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(15.))
        .py(px(14.))
        .rounded(px(11.))
        .border_1()
        .border_color(if primary { accent } else { color(theme::BORDER_STRONG) })
        .bg(if primary { accent } else { color(theme::SURFACE) })
        .text_color(ink)
        .cursor_pointer()
        .hover(|s| {
            s.bg(if primary {
                accent.opacity(0.9)
            } else {
                color(theme::RAISED)
            })
            .border_color(accent.opacity(0.55))
        })
        .child(icon(glyph, 19.).text_color(if primary { ink } else { accent }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(label))
                .child(layout::hint(detail).text_size(px(12.)).text_color(ink.opacity(0.75))),
        )
        .when(primary, |s| s.child(icon(Icon::ChevronRight, 17.).text_color(ink)))
}
