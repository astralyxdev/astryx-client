//! Shared controls, list rows and cards for Welcome and the server library.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, Hsla, MouseButton, MouseDownEvent, SharedString, div, prelude::*, px,
};

use super::{AstryxApp, CARD_GAP, Source, describe, display_name, footer, split_flag};
use crate::proxy::Connection;
use crate::theme::{self, color};
use crate::ui::{ButtonKind, Icon, button, caption, icon, icon_text_button};

impl AstryxApp {
    pub(super) fn library_actions(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.create_button("library-create", cx))
            .child(
                icon_text_button("library-add", Icon::Plus, "Add existing", ButtonKind::Primary)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_add(window, cx))),
            )
    }

    pub(super) fn library_controls(&self, cx: &mut Context<Self>) -> gpui::Div {
        let grid = self.store.appearance.grid;
        let updating = !self.updating.is_empty();
        let show_update = matches!(self.source, Source::Welcome | Source::All) && !self.store.subscriptions.is_empty();
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(div().flex_1().min_w_0().child(self.server_search.clone()))
            .when(show_update, |row| {
                row.child(
                    icon_text_button(
                        "update-all",
                        Icon::Refresh,
                        if updating { "Updating…" } else { "Update all" },
                        ButtonKind::Secondary,
                    )
                    .h(px(38.))
                    .when(updating, |b| b.opacity(0.6).cursor_default())
                    .when(!updating, |b| {
                        b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.update_all(cx)))
                    }),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .p(px(3.))
                    .rounded(px(8.))
                    .bg(color(theme::SURFACE))
                    .border_1()
                    .border_color(color(theme::BORDER_STRONG))
                    .children(
                        [(false, Icon::List), (true, Icon::Grid)]
                            .into_iter()
                            .map(|(value, glyph)| {
                                let active = grid == value;
                                div()
                                    .id(if value { "grid-view" } else { "list-view" })
                                    .w(px(34.))
                                    .h(px(30.))
                                    .rounded(px(5.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(active, |s| s.bg(color(theme::accent()).opacity(0.12)))
                                    .when(!active, |s| s.cursor_pointer().hover(|s| s.bg(color(theme::HOVER))))
                                    .child(icon(glyph, 16.).text_color(color(if active {
                                        theme::accent()
                                    } else {
                                        theme::MUTED
                                    })))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        if this.store.appearance.grid != value {
                                            this.store.appearance.grid = value;
                                            this.save();
                                            cx.notify();
                                        }
                                    }))
                            }),
                    ),
            )
    }

    /// Both views preserve favourites and the unavailable section.
    pub(super) fn server_collection(
        &self,
        servers: Vec<&Connection>,
        removable: bool,
        columns: u16,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let as_grid = self.store.appearance.grid;
        let entry = |server: &Connection, cx: &mut Context<Self>| {
            if as_grid {
                self.server_card(server, removable, cx).into_any_element()
            } else {
                self.server_row(server, removable, columns >= 3, cx)
            }
        };
        let collection = |cards: Vec<AnyElement>| {
            if !as_grid {
                return div()
                    .flex_shrink_0()
                    .rounded(px(11.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .bg(color(theme::SURFACE))
                    .children(cards.into_iter().enumerate().map(|(i, card)| {
                        div()
                            .when(i > 0, |row| row.border_t_1().border_color(color(theme::BORDER)))
                            .child(card)
                    }))
                    .into_any_element();
            }
            div()
                .grid()
                .flex_shrink_0()
                .grid_cols(columns)
                .gap(px(CARD_GAP))
                .children(cards)
                .into_any_element()
        };
        // Stable buckets preserve provider order without sorting every frame.
        let mut favourites = Vec::new();
        let mut other = Vec::new();
        let mut unavailable = Vec::new();
        for server in servers {
            if !self.available(server) {
                unavailable.push(server);
            } else if self.is_favorite(&server.id) {
                favourites.push(server);
            } else {
                other.push(server);
            }
        }
        let cards: Vec<AnyElement> = favourites
            .into_iter()
            .chain(other)
            .map(|server| entry(server, cx))
            .collect();
        if unavailable.is_empty() {
            return collection(cards);
        }
        let count = unavailable.len();
        let toggle_id = SharedString::from(format!("unavailable-{}", unavailable[0].id));
        let open = self.show_unavailable;
        let hidden: Vec<AnyElement> = if open {
            unavailable
                .into_iter()
                .map(|server| div().opacity(0.4).child(entry(server, cx)).into_any_element())
                .collect()
        } else {
            Vec::new()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(!cards.is_empty(), |column| column.child(collection(cards)))
            .child(
                div()
                    .id(toggle_id)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .px(px(4.))
                    .text_size(px(12.))
                    .text_color(color(theme::MUTED))
                    .cursor_pointer()
                    .hover(|s| s.text_color(color(theme::TEXT)))
                    .child(if open {
                        format!("Hide unavailable ({count})")
                    } else {
                        format!("Show unavailable ({count})")
                    })
                    .child(caption("DNS LOOKUP FAILED"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.show_unavailable = !this.show_unavailable;
                        cx.notify();
                    })),
            )
            .when(open, |column| column.child(collection(hidden)))
            .into_any_element()
    }

    fn open_server_menu(&mut self, id: &str, removable: bool, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let Some(server) = self.store.servers().find(|c| c.id == id) else {
            return;
        };
        let entries = self.server_menu(server, removable);
        self.show_menu(at, entries, cx);
    }

    fn server_options(
        &self,
        server: &Connection,
        removable: bool,
        ink: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = server.id.clone();
        div()
            .id(SharedString::from(format!("menu-{id}")))
            .size(px(26.))
            .rounded(px(6.))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .hover(move |s| s.bg(ink.opacity(0.12)))
            .child(icon(Icon::More, 16.).text_color(ink))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.open_server_menu(&id, removable, event.position(), cx);
            }))
    }

    fn server_row(&self, server: &Connection, removable: bool, wide: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = server.id.clone();
        let current = self.tunnel.server.as_ref().is_some_and(|s| s.id == id);
        let connected = current && self.is_connected();
        let connecting = current && self.tunnel.status == footer::Status::Connecting;
        let active = connected || connecting;
        let warning = connected && self.tunnel.attention == Some(footer::Attention::ProxyOff);
        let accent = color(if warning {
            footer::PROXY_WARNING
        } else {
            theme::accent()
        });
        let (flag, name) = split_flag(&server.name);
        let name = display_name(name, server);
        let protocol = describe(server);
        let endpoint = server.endpoint();
        let meta = if wide && !server.is_group() && name != endpoint {
            endpoint
        } else {
            protocol.clone()
        };
        let key = format!("row-{id}");
        let action_id = id.clone();
        let label = if connecting {
            "Cancel"
        } else if connected {
            "Disconnect"
        } else {
            "Connect"
        };
        div()
            .id(SharedString::from(key.clone()))
            .group("server-row")
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(62.))
            .px(px(12.))
            .min_w_0()
            .when(active, |s| s.bg(accent.opacity(0.085)))
            .when(!active, |s| s.hover(|s| s.bg(color(theme::RAISED))))
            .on_hover(self.name_hover_listener(key.clone(), cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(28.))
                    .flex_shrink_0()
                    .text_size(px(21.))
                    .child(match flag {
                        Some((flag, _)) => div().child(flag),
                        None => div().child(icon(if server.is_group() { Icon::Server } else { Icon::Globe }, 18.)),
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(active, |s| {
                                s.text_color(accent).child(div().size(px(6.)).rounded_full().bg(accent))
                            })
                            .child(self.sliding_name(key, name)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(color(theme::MUTED))
                            .child(meta.clone()),
                    ),
            )
            .when(wide, |row| {
                let status = if warning {
                    "Proxy off"
                } else if connecting {
                    "Connecting…"
                } else if connected {
                    "Connected"
                } else if meta != protocol {
                    &protocol
                } else {
                    ""
                };
                row.child(
                    div()
                        .w(px(158.))
                        .truncate()
                        .text_size(px(12.))
                        .text_color(if active { accent } else { color(theme::MUTED) })
                        .child(status.to_string()),
                )
            })
            .child(self.favorite_star(server, false, color(theme::SUBTLE), cx))
            .child(
                button(SharedString::from(format!("action-{id}")), label, ButtonKind::Secondary)
                    .w(px(94.))
                    .h(px(30.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .when(!active, |s| {
                        s.group_hover("server-row", |s| {
                            s.border_color(color(theme::accent()).opacity(0.65))
                                .text_color(color(theme::accent()))
                        })
                    })
                    .when(active, |s| s.border_color(accent.opacity(0.4)).text_color(accent))
                    .on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.select_server(action_id.clone(), cx)),
                    ),
            )
            .child(self.server_options(server, removable, color(theme::MUTED), cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_server_menu(&id, removable, event.position, cx);
                }),
            )
            .into_any_element()
    }

    fn favorite_star(
        &self,
        server: &Connection,
        card_selected: bool,
        secondary: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let favorite = self.is_favorite(&server.id);
        // Use dark ink on filled, connected cards.
        let on = if card_selected {
            color(theme::ON_ACCENT)
        } else {
            color(theme::accent())
        };
        let id = server.id.clone();
        div()
            .id(SharedString::from(format!("star-{}", server.id)))
            .flex()
            .items_center()
            .justify_center()
            .size(px(24.))
            .rounded_full()
            .cursor_pointer()
            .hover(|s| s.bg(color(theme::accent()).opacity(0.14)))
            .child(if favorite {
                icon(Icon::StarFilled, 15.).text_color(on)
            } else {
                icon(Icon::Star, 15.).text_color(secondary)
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_favorite(&id, cx);
            }))
    }

    fn server_card(&self, server: &Connection, removable: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // Only the server in use is highlighted: filled once connected,
        // lifted while connecting.
        let in_use = self.tunnel.server.as_ref().is_some_and(|s| s.id == server.id);
        let selected = in_use && self.is_connected();
        let proxy_off = selected && self.tunnel.attention == Some(footer::Attention::ProxyOff);
        let connecting = in_use && self.tunnel.status == footer::Status::Connecting;
        let (flag, name) = split_flag(&server.name);
        let name = display_name(name, server);
        let (fg, secondary) = if selected {
            (color(theme::ON_ACCENT), color(theme::ON_ACCENT).opacity(0.62))
        } else {
            (color(theme::TEXT), color(theme::MUTED))
        };
        let select_id = server.id.clone();

        let mark = match flag {
            Some((emoji, _)) => div().text_size(px(22.)).line_height(px(24.)).child(emoji),
            None => div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded_full()
                .bg(if selected {
                    color(theme::ON_ACCENT).opacity(0.12)
                } else {
                    color(theme::HOVER)
                })
                .child(icon(Icon::Globe, 13.).text_color(secondary)),
        };

        div()
            .id(SharedString::from(format!("server-{}", server.id)))
            .group("card")
            .h(px(104.))
            .min_w_0()
            .border_1()
            .border_color(gpui::transparent_black())
            .on_hover(self.name_hover_listener(format!("card-{}", server.id), cx))
            .flex()
            .flex_col()
            .justify_between()
            .p(px(14.))
            .rounded(px(12.))
            .cursor_pointer()
            .when(selected, |card| {
                card.bg(color(if proxy_off {
                    footer::PROXY_WARNING
                } else {
                    theme::accent()
                }))
            })
            .when(connecting, |card| {
                card.bg(color(theme::RAISED)).border_color(color(theme::accent()))
            })
            .when(!selected && !connecting, |card| {
                card.bg(color(theme::SURFACE))
                    .border_color(color(theme::BORDER))
                    .hover(|s| s.bg(color(theme::RAISED)).border_color(color(theme::BORDER_STRONG)))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(mark)
                    .when(selected || connecting, |row| {
                        row.child(
                            div()
                                .ml(px(6.))
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.))
                                .line_height(px(24.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if selected { fg } else { color(theme::accent()) })
                                .child(if proxy_off {
                                    "Proxy off"
                                } else if selected {
                                    "Connected"
                                } else {
                                    "Connecting…"
                                }),
                        )
                    })
                    .when(!selected && !connecting, |row| {
                        row.child(
                            div()
                                .ml(px(6.))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color(theme::accent()))
                                .opacity(0.)
                                .group_hover("card", |s| s.opacity(1.))
                                .child("Connect"),
                        )
                    })
                    .child(div().flex_1())
                    .child(self.server_options(server, removable, secondary, cx))
                    .child(self.favorite_star(server, selected, secondary, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .text_size(px(14.))
                            .line_height(px(19.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child(self.sliding_name(format!("card-{}", server.id), name)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(secondary)
                            .child(describe(server)),
                    ),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.select_server(select_id.clone(), cx)))
            .on_mouse_down(MouseButton::Right, {
                let id = server.id.clone();
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_server_menu(&id, removable, event.position, cx);
                })
            })
    }
}
