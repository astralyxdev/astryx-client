//! Choose a saved server before editing the graph. Cancel leaves live routes intact.

use gpui::{
    AnyElement, ClickEvent, Context, Focusable, FontWeight, Window, div, prelude::*, px, relative, uniform_list,
};
use uuid::Uuid;

use super::{AstryxApp, describe, layout, matches_server};
use crate::proxy::rules::{Action, NodeKind, TRAFFIC};
use crate::proxy::store::Store;
use crate::theme::{self, color};
use crate::ui::{ButtonKind, Icon, icon, icon_button, icon_text_button};

pub(super) enum Pick {
    Add {
        from: Option<String>,
        at: Option<(f32, f32)>,
    },
    Edit(String),
}

struct Choice {
    id: Uuid,
    name: String,
    detail: String,
}

fn choices(store: &Store, query: &str) -> Vec<Choice> {
    let query = query.trim().to_lowercase();
    let subscriptions = store.subscriptions.iter().map(|s| (s.name.as_str(), &s.connections));
    let mut rows = Vec::new();
    for (source, servers) in subscriptions.chain([("Manual", &store.manual)]) {
        for server in servers {
            let Ok(id) = server.id.parse() else { continue };
            let detail = format!("{source} · {} · {}", describe(server), server.endpoint());
            if matches_server(server, &query) || detail.to_lowercase().contains(&query) {
                rows.push(Choice {
                    id,
                    name: server.name.clone(),
                    detail,
                });
            }
        }
    }
    rows
}

impl AstryxApp {
    pub(super) fn route_name(&self, action: Action) -> String {
        match action {
            Action::Server(id) => self
                .store
                .rule_server(id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "Missing · Blocked".into()),
            _ => action.label().into(),
        }
    }

    pub(super) fn open_rule_picker(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        self.rules_editor.server_picker = Some(pick);
        self.rules_editor.server_search.update(cx, |input, cx| input.clear(cx));
        window.focus(&self.rules_editor.server_search.read(cx).focus_handle(cx));
        cx.notify();
    }

    pub(super) fn close_rule_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rules_editor.server_picker = None;
        window.focus(&self.canvas.focus);
        cx.notify();
    }

    pub(super) fn pick_first_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.rules_editor.server_search.read(cx).text();
        if let Some(first) = choices(&self.store, query).first() {
            self.pick_server(first.id, window, cx);
        }
    }

    fn pick_server(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.rule_server(id).is_none() {
            return;
        }
        let Some(pick) = self.rules_editor.server_picker.take() else {
            return;
        };
        let action = Action::Server(id);
        self.close_rule_picker(window, cx);
        match pick {
            Pick::Add { from, at } => {
                self.add_node_after(from, NodeKind::Result { action }, at, window, cx);
            }
            Pick::Edit(node) if node == TRAFFIC => self.set_fallback(action, cx),
            Pick::Edit(node) => {
                if let Some(NodeKind::Result { action: result }) = self
                    .editing_rule_set_mut()
                    .and_then(|set| set.graph.node_mut(&node))
                    .map(|n| &mut n.kind)
                    && *result != action
                {
                    *result = action;
                    self.graph_changed(cx);
                }
            }
        }
    }

    pub(super) fn server_choice(&self, node: String, action: Action, cx: &mut Context<Self>) -> AnyElement {
        let pinned = matches!(action, Action::Server(_));
        let button = icon_text_button(
            "pick-rule-server",
            Icon::Server,
            if pinned { "Change server…" } else { "Choose server…" },
            ButtonKind::Secondary,
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.open_rule_picker(Pick::Edit(node.clone()), window, cx);
        }));
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.))
            .when_some(
                match action {
                    Action::Server(id) => Some(id),
                    _ => None,
                },
                |column, id| {
                    if let Some(server) = self.store.rule_server(id) {
                        let source = self
                            .store
                            .subscriptions
                            .iter()
                            .find(|sub| sub.connections.iter().any(|entry| entry.id == server.id))
                            .map_or("Manual", |sub| sub.name.as_str());
                        column
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color(theme::accent()))
                                    .child(server.name.clone()),
                            )
                            .child(layout::hint(format!(
                                "{source} · {} · {}",
                                describe(server),
                                server.endpoint()
                            )))
                    } else {
                        column.child(div().text_color(color(theme::DANGER)).child(
                            "Server unavailable. Matching traffic is blocked until you choose another destination.",
                        ))
                    }
                },
            )
            .child(button)
            .when(action == Action::Proxy, |c| {
                c.child(layout::hint(
                    "Proxy follows your active connection. Choose a server to keep this route fixed.",
                ))
            })
            .into_any_element()
    }

    pub(super) fn render_rule_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pick = self.rules_editor.server_picker.as_ref()?;
        let set = self.editing_rule_set()?;
        let selected = match pick {
            Pick::Edit(id) if id == TRAFFIC => Some(set.fallback),
            Pick::Edit(id) => match set.graph.node(id)?.kind {
                NodeKind::Result { action } => Some(action),
                _ => None,
            },
            Pick::Add { .. } => None,
        };
        let input = self.rules_editor.server_search.clone();
        let rows = choices(&self.store, input.read(cx).text());
        let list =
            if rows.is_empty() {
                let message = if self.store.servers().next().is_none() {
                    "Add a server or subscription to choose a destination."
                } else {
                    "No matching servers. Try a different name or address."
                };
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(layout::hint(message))
                    .into_any_element()
            } else {
                uniform_list(
                    "rule-servers",
                    rows.len(),
                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                let choice = &rows[index];
                                let id = choice.id;
                                let current = selected == Some(Action::Server(id));
                                div()
                                    .id(("rule-server", index))
                                    .h(px(56.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .cursor_pointer()
                                    .when(current, |r| r.bg(color(theme::accent()).opacity(0.08)))
                                    .hover(|r| r.bg(color(theme::HOVER)))
                                    .child(icon(Icon::Server, 16.).text_color(color(if current {
                                        theme::accent()
                                    } else {
                                        theme::MUTED
                                    })))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .gap(px(3.))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .child(choice.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(12.))
                                                    .text_color(color(theme::MUTED))
                                                    .child(choice.detail.clone()),
                                            ),
                                    )
                                    .when(current, |r| {
                                        r.child(icon(Icon::Check, 15.).text_color(color(theme::accent())))
                                    })
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        this.pick_server(id, window, cx)
                                    }))
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .min_h_0()
                .into_any_element()
            };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::black().opacity(0.6))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(480.))
                        .h(px(455.))
                        .max_h(relative(0.9))
                        .max_w(relative(0.92))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(20.))
                        .rounded(px(14.))
                        .bg(color(theme::SIDEBAR))
                        .border_1()
                        .border_color(color(theme::BORDER_STRONG))
                        .shadow_lg()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(18.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Choose a server"),
                                )
                                .child(icon_button("close-rule-picker", Icon::X).on_click(
                                    cx.listener(|this, _: &ClickEvent, window, cx| this.close_rule_picker(window, cx)),
                                )),
                        )
                        .child(layout::hint(
                            "This route keeps using the selected server when you switch connections.",
                        ))
                        .child(input)
                        .child(list),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::link::parse_link;

    #[test]
    fn search_distinguishes_subscription_and_manual_servers_with_the_same_name() {
        let mut store = Store::default();
        store.add_subscription("https://provider.test/list");
        let from_sub = parse_link("socks://first.test:1080#Office").unwrap();
        let manual = parse_link("http://second.test:8080#Office").unwrap();
        store.subscriptions[0].connections.push(from_sub.clone());
        store.add_manual(vec![manual.clone()]);
        assert_eq!(choices(&store, "offICE").len(), 2);
        for term in ["provider", "first.test", "SOCKS5"] {
            let found = choices(&store, term);
            assert_eq!(found.len(), 1, "search for {term}");
            assert_eq!(found[0].id.to_string(), from_sub.id);
        }
        assert_eq!(choices(&store, "manual")[0].id.to_string(), manual.id);
    }
}
