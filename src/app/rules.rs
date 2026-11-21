//! Traffic rules: the sidebar's list of rule sets, and the editor for one:
//! the canvas, with an inspector for the selected node. Changing the set in
//! use (or its graph) restarts a live connection so it applies at once.

use gpui::{
    AnyElement, ClickEvent, Context, Entity, FontWeight, MouseButton, MouseDownEvent,
    SharedString, Window, div, prelude::*, px,
};

use super::canvas::{action_color, is_traffic, match_icon, node_label, node_summary};
use super::menu::{self, MenuEntry};
use super::rename::Renaming;
use super::{AstryxApp, CONTENT_PADDING, Source};
use crate::apps::{self, InstalledApp};
use crate::log;
use crate::proxy::rules::{self, Action, Match, NodeKind, RuleSet};
use crate::theme::{self, color};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{ButtonKind, Icon, caption, icon, icon_button, icon_text_button};

const INSPECTOR_WIDTH: f32 = 300.;

pub struct RulesEditor {
    pub name: Entity<TextInput>,
    /// The selected condition's own name.
    pub node_name: Entity<TextInput>,
    pub value: Entity<TextInput>,
    pub error: Option<String>,
    /// Installed apps, found in the background at launch.
    pub apps: Vec<InstalledApp>,
    /// The app dropdown is open (its search field is `value`).
    pub picker_open: bool,
}

impl RulesEditor {
    pub fn new(window: &mut Window, cx: &mut Context<AstryxApp>) -> Self {
        let name = cx.new(|cx| TextInput::new("Rule set name", cx));
        cx.subscribe_in(&name, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::Changed => {
                let text = input.read(cx).text().trim().to_string();
                this.rename_rule_set(text, cx);
            }
            InputEvent::ContextMenu(position) => this.input_menu(input.clone(), *position, cx),
            InputEvent::Submit | InputEvent::Cancel => window.focus(&this.canvas.focus),
        })
        .detach();

        let node_name = cx.new(|cx| TextInput::new("e.g. Streaming, Work apps, Block ads", cx));
        cx.subscribe_in(&node_name, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::Changed => {
                let text = input.read(cx).text().trim().to_string();
                this.rename_node(text, cx);
            }
            InputEvent::ContextMenu(position) => this.input_menu(input.clone(), *position, cx),
            InputEvent::Submit | InputEvent::Cancel => window.focus(&this.canvas.focus),
        })
        .detach();

        let value = cx.new(|cx| TextInput::new(Match::App.placeholder(), cx));
        cx.subscribe_in(&value, window, |this, input, event: &InputEvent, _, cx| match event {
            InputEvent::Changed => {
                this.rules_editor.error = None;
                cx.notify();
            }
            InputEvent::Submit => {
                this.add_typed_value(cx);
                this.close_app_picker(cx);
            }
            InputEvent::Cancel if this.rules_editor.picker_open => this.close_app_picker(cx),
            InputEvent::Cancel => input.update(cx, |input, cx| input.clear(cx)),
            InputEvent::ContextMenu(position) => this.input_menu(input.clone(), *position, cx),
        })
        .detach();

        RulesEditor {
            name,
            node_name,
            value,
            error: None,
            apps: Vec::new(),
            picker_open: false,
        }
    }
}

impl AstryxApp {
    pub(super) fn editing_rule_set(&self) -> Option<&RuleSet> {
        let Source::Rules(id) = &self.source else {
            return None;
        };
        self.store.rule_sets.iter().find(|r| &r.id == id)
    }

    pub(super) fn editing_rule_set_mut(&mut self) -> Option<&mut RuleSet> {
        let Source::Rules(id) = &self.source else {
            return None;
        };
        let id = id.clone();
        self.store.rule_sets.iter_mut().find(|r| r.id == id)
    }

    pub(super) fn open_rule_set(&mut self, id: String, cx: &mut Context<Self>) {
        let name = self
            .store
            .rule_sets
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.name.clone())
            .unwrap_or_default();
        if self.source != Source::Rules(id.clone()) {
            self.canvas.reset();
        }
        self.source = Source::Rules(id);
        self.rules_editor.error = None;
        self.rules_editor.name.update(cx, |input, cx| input.set_text(&name, cx));
        self.rules_editor.value.update(cx, |input, cx| input.clear(cx));
        cx.notify();
    }

    pub(super) fn new_rule_set(&mut self, cx: &mut Context<Self>) {
        let set = RuleSet::new(format!("Rules {}", self.store.rule_sets.len() + 1));
        let id = set.id.clone();
        log::info("rules", format!("created “{}”", set.name));
        self.store.rule_sets.push(set);
        self.collapsed_rules = false;
        self.save();
        self.open_rule_set(id, cx);
    }

    fn duplicate_rule_set(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(mut copy) = self.store.rule_sets.iter().find(|r| r.id == id).cloned() else {
            return;
        };
        copy.id = rules::new_id();
        copy.name = format!("{} copy", copy.name);
        let new_id = copy.id.clone();
        self.store.rule_sets.push(copy);
        self.save();
        self.open_rule_set(new_id, cx);
    }

    /// Saves a change to a rule set; a live connection using it restarts.
    pub(super) fn rules_changed(&mut self, id: &str, cx: &mut Context<Self>) {
        self.save();
        if self.store.active_rules.as_deref() == Some(id) {
            self.reconnect(cx);
        }
        cx.notify();
    }

    fn rename_rule_set(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(set) = self.editing_rule_set_mut() else {
            return;
        };
        if name.is_empty() || set.name == name {
            return;
        }
        set.name = name;
        self.save();
        cx.notify();
    }

    pub(super) fn use_rule_set(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.store.active_rules = id;
        match self.store.active_rule_set() {
            Some(set) => log::info("rules", format!("connections now use “{}”", set.name)),
            None => log::info("rules", "connections now send everything through the server"),
        }
        self.save();
        self.reconnect(cx);
        cx.notify();
    }

    pub(super) fn delete_rule_set(&mut self, id: String, cx: &mut Context<Self>) {
        let was_active = self.store.active_rules.as_deref() == Some(id.as_str());
        self.store.rule_sets.retain(|r| r.id != id);
        if was_active {
            self.store.active_rules = None;
            self.reconnect(cx);
        }
        if self.source == Source::Rules(id) {
            self.source = Source::All;
        }
        self.save();
        cx.notify();
    }

    pub(super) fn set_fallback(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(set) = self.editing_rule_set_mut() else {
            return;
        };
        set.fallback = action;
        let id = set.id.clone();
        self.rules_changed(&id, cx);
    }

    /// The selected condition node: its id, kind and values.
    fn selected_condition(&self) -> Option<(String, Match, Vec<String>)> {
        let id = self.canvas.selected.as_ref()?;
        let node = self.editing_rule_set()?.graph.node(id)?;
        match &node.kind {
            NodeKind::Condition { kind, values, .. } => Some((id.clone(), *kind, values.clone())),
            _ => None,
        }
    }

    /// Names the selected node (an empty name clears it).
    fn rename_node(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(id) = self.canvas.selected.clone() else {
            return;
        };
        let Some(node) = self.editing_rule_set_mut().and_then(|s| s.graph.node_mut(&id)) else {
            return;
        };
        let name = (!name.is_empty()).then_some(name);
        if node.name != name {
            node.name = name;
            self.save();
            cx.notify();
        }
    }

    fn edit_condition(&mut self, edit: impl FnOnce(&mut Match, &mut Vec<String>, &mut bool), cx: &mut Context<Self>) {
        let Some(id) = self.canvas.selected.clone() else {
            return;
        };
        let Some(node) = self.editing_rule_set_mut().and_then(|s| s.graph.node_mut(&id)) else {
            return;
        };
        if let NodeKind::Condition { kind, values, negate } = &mut node.kind {
            edit(kind, values, negate);
            self.graph_changed(cx);
        }
    }

    fn add_typed_value(&mut self, cx: &mut Context<Self>) {
        let Some((_, kind, _)) = self.selected_condition() else {
            return;
        };
        let typed = self.rules_editor.value.read(cx).text().to_string();
        if kind == Match::App {
            // Enter picks the first suggestion.
            match self.app_suggestions(&typed).first() {
                Some(app) => {
                    let path = app.path.clone();
                    self.add_value(&path, cx);
                }
                None => {
                    self.rules_editor.error = Some("No installed app matches".into());
                    cx.notify();
                }
            }
            return;
        }
        self.add_value(&typed, cx);
    }

    pub(super) fn add_value(&mut self, typed: &str, cx: &mut Context<Self>) {
        let Some((_, kind, values)) = self.selected_condition() else {
            return;
        };
        let value = match rules::normalize(kind, typed) {
            Ok(value) => value,
            Err(error) => {
                self.rules_editor.error = Some(error);
                cx.notify();
                return;
            }
        };
        if values.contains(&value) {
            self.rules_editor.error = Some("Already in the list".into());
            cx.notify();
            return;
        }
        self.rules_editor.value.update(cx, |input, cx| input.clear(cx));
        self.rules_editor.error = None;
        self.edit_condition(|_, values, _| values.push(value), cx);
    }

    /// Switches the condition's type, keeping the values that still fit.
    fn set_condition_kind(&mut self, new: Match, cx: &mut Context<Self>) {
        self.edit_condition(
            |kind, values, _| {
                *kind = new;
                values.retain_mut(|v| match rules::normalize(new, v) {
                    Ok(normalized) => {
                        *v = normalized;
                        true
                    }
                    Err(_) => false,
                });
            },
            cx,
        );
        self.rules_editor
            .value
            .update(cx, |input, cx| input.set_placeholder(new.placeholder(), cx));
    }

    pub(super) fn app_suggestions(&self, typed: &str) -> Vec<&InstalledApp> {
        let typed = typed.trim().to_lowercase();
        let mut matches: Vec<&InstalledApp> = self
            .rules_editor
            .apps
            .iter()
            .filter(|a| a.name.to_lowercase().contains(&typed))
            .collect();
        // Names starting with what was typed come first.
        matches.sort_by_key(|a| !a.name.to_lowercase().starts_with(&typed));
        matches
    }

    fn rule_set_menu(&self, set: &RuleSet) -> Vec<MenuEntry> {
        let active = self.store.active_rules.as_deref() == Some(set.id.as_str());
        let (open, toggle, duplicate, delete) =
            (set.id.clone(), set.id.clone(), set.id.clone(), set.id.clone());
        let rename = set.id.clone();
        vec![
            menu::item("Open", Icon::Rules, move |this, _, cx| this.open_rule_set(open.clone(), cx)),
            menu::item("Rename", Icon::Mask, move |this, window, cx| {
                this.start_rename(Renaming::RuleSet(rename.clone()), window, cx)
            }),
            if active {
                menu::item("Stop using", Icon::X, |this, _, cx| this.use_rule_set(None, cx))
            } else {
                menu::item("Use for connections", Icon::Check, move |this, _, cx| {
                    this.use_rule_set(Some(toggle.clone()), cx)
                })
            },
            menu::item("Duplicate", Icon::Copy, move |this, _, cx| this.duplicate_rule_set(&duplicate, cx)),
            MenuEntry::Separator,
            menu::danger("Delete", Icon::Trash, move |this, _, cx| this.delete_rule_set(delete.clone(), cx)),
        ]
    }
}

// Sidebar

impl AstryxApp {
    pub(super) fn render_rule_sets_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items: Vec<AnyElement> = if self.collapsed_rules {
            Vec::new()
        } else {
            self.store.rule_sets.iter().map(|set| self.rule_set_item(set, cx)).collect()
        };
        let empty = self.store.rule_sets.is_empty() && !self.collapsed_rules;
        div()
            .flex()
            .flex_col()
            .child(
                super::section_header(
                    "rules-heading",
                    "TRAFFIC RULES",
                    self.collapsed_rules,
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.collapsed_rules = !this.collapsed_rules;
                        cx.notify();
                    }),
                )
                .child(icon_button("new-rule-set", Icon::Plus).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| this.new_rule_set(cx),
                ))),
            )
            .when(empty, |list| {
                list.child(
                    div()
                        .px(px(10.))
                        .text_size(px(12.))
                        .text_color(color(theme::SUBTLE))
                        .child("Everything goes through the server. Add a rule set to choose apps and sites."),
                )
            })
            .child(div().flex().flex_col().gap(px(2.)).children(items))
    }

    fn rule_set_item(&self, set: &RuleSet, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.source == Source::Rules(set.id.clone());
        let active = self.store.active_rules.as_deref() == Some(set.id.as_str());
        let id = set.id.clone();
        let menu_set = set.clone();
        div()
            .id(SharedString::from(format!("rule-set-{}", set.id)))
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(32.))
            .px(px(10.))
            .rounded(px(7.))
            .cursor_pointer()
            .when(selected, |item| item.bg(color(theme::RAISED)))
            .when(!selected, |item| item.hover(|s| s.bg(color(theme::HOVER))))
            .child(icon(Icon::Rules, 15.).text_color(if active {
                color(theme::ACCENT)
            } else {
                color(theme::MUTED)
            }))
            .child(self.rename_field(&Renaming::RuleSet(set.id.clone())).unwrap_or_else(|| {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if selected {
                        color(theme::TEXT)
                    } else {
                        color(theme::TEXT).opacity(0.72)
                    })
                    .child(set.name.clone())
                    .into_any_element()
            }))
            .when(active, |item| {
                item.child(caption("IN USE").text_color(color(theme::ACCENT)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    this.start_rename(Renaming::RuleSet(id.clone()), window, cx);
                } else {
                    this.open_rule_set(id.clone(), cx)
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let entries = this.rule_set_menu(&menu_set);
                    this.show_menu(event.position, entries, cx);
                }),
            )
            .into_any_element()
    }
}

// Editor

impl AstryxApp {
    pub(super) fn render_rules_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(set) = self.editing_rule_set() else {
            return div().into_any_element();
        };
        let active = self.store.active_rules.as_deref() == Some(set.id.as_str());
        let id = set.id.clone();
        let delete_id = set.id.clone();
        let paths = set.graph.compile().len();

        let header = div()
            .id("rules-header")
            .on_click(super::titlebar_double_click)
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_4()
            .px(px(CONTENT_PADDING))
            .pt(px(22.))
            .pb(px(18.))
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(21.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(set.name.clone()),
                            )
                            .when(active, |title| {
                                title.child(caption("IN USE").text_color(color(theme::ACCENT)))
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color(theme::MUTED))
                            .child(match paths {
                                0 => "No complete paths yet: connect conditions to a result.".to_string(),
                                1 => "1 path · tried top to bottom, local network always direct".to_string(),
                                n => format!("{n} paths · tried top to bottom, local network always direct"),
                            }),
                    ),
            )
            .child(if active {
                icon_text_button("stop-using", Icon::X, "Stop using", ButtonKind::Secondary)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.use_rule_set(None, cx)))
                    .into_any_element()
            } else {
                icon_text_button("use-rules", Icon::Check, "Use for connections", ButtonKind::Primary)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.use_rule_set(Some(id.clone()), cx)
                    }))
                    .into_any_element()
            })
            .child(
                icon_text_button("delete-rules", Icon::Trash, "Delete", ButtonKind::Danger).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.delete_rule_set(delete_id.clone(), cx)
                    }),
                ),
            );

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_canvas(cx))
                    .when_some(self.render_inspector(cx), |row, inspector| row.child(inspector)),
            )
            .into_any_element()
    }

    /// What a selected wire joins, and where it stands in its node's order.
    fn render_edge_inspector(&self, from: &str, to: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let graph = &self.editing_rule_set()?.graph;
        let (source, target) = (graph.node(from)?, graph.node(to)?);
        let outputs = graph.outputs(from);
        let position = outputs.iter().position(|e| e.to == to).map(|i| i + 1).unwrap_or(1);
        let (delete_from, delete_to) = (from.to_string(), to.to_string());
        let end = |label: &str, node: &crate::proxy::rules::Node| {
            field(label).child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .text_size(px(12.5))
                    .child(node_summary(node)),
            )
        };
        Some(
            div()
                .id("inspector")
                .w(px(INSPECTOR_WIDTH))
                .flex_shrink_0()
                .h_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(20.))
                .p(px(18.))
                .bg(color(theme::SIDEBAR))
                .border_l_1()
                .border_color(color(theme::BORDER))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Connection"))
                        .child(
                            div()
                                .flex()
                                .gap(px(2.))
                                .child(icon_button("delete-edge", Icon::Trash).on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| this.delete_edge(&delete_from, &delete_to, cx),
                                )))
                                .child(icon_button("close-inspector", Icon::X).on_click(cx.listener(
                                    |this, _: &ClickEvent, window, cx| this.select_node(None, window, cx),
                                ))),
                        ),
                )
                .child(end("From", source))
                .child(end("To", target))
                .child(note(&if outputs.len() > 1 {
                    format!(
                        "Tried {position} of {} from this node (higher on the canvas goes first). Press Delete to remove it.",
                        outputs.len()
                    )
                } else {
                    "The only path from this node. Press Delete to remove it.".to_string()
                }))
                .into_any_element(),
        )
    }

    fn render_inspector(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some((from, to)) = self.canvas.selected_edge.clone() {
            return self.render_edge_inspector(&from, &to, cx);
        }
        let set = self.editing_rule_set()?;
        let id = self.canvas.selected.clone()?;
        let node = set.graph.node(&id)?;
        let body: Vec<AnyElement> = match &node.kind {
            NodeKind::Traffic => vec![
                field("Name").child(self.rules_editor.name.clone()).into_any_element(),
                field("Everything else")
                    .child(segmented(
                        "fallback",
                        [Action::Proxy, Action::Direct]
                            .into_iter()
                            .map(|action| {
                                (
                                    action.label(),
                                    set.fallback == action,
                                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.set_fallback(action, cx)
                                    }),
                                )
                            })
                            .collect(),
                    ))
                    .into_any_element(),
                note("Every connection starts here and follows the wires. Branches are tried top to bottom (the numbers on the wires); the first path whose conditions all match decides. Traffic that matches no path goes to “Everything else”.")
                    .into_any_element(),
            ],
            NodeKind::Condition { kind, values, negate } => {
                let kind = *kind;
                let negate = *negate;
                let rows: Vec<AnyElement> = values
                    .iter()
                    .enumerate()
                    .map(|(i, value)| {
                        let remove = value.clone();
                        let (title, detail) = if kind == Match::App {
                            (apps::display_name(value), Some(value.clone()))
                        } else {
                            (value.clone(), None)
                        };
                        div()
                            .id(("value", i))
                            .group("value-row")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_h(px(34.))
                            .px(px(10.))
                            .py(px(4.))
                            .when(i > 0, |row| row.border_t_1().border_color(color(theme::BORDER)))
                            .when(kind == Match::App, |row| row.child(self.app_icon(value, 20.)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().truncate().font_family(theme::MONO).text_size(px(12.)).child(title))
                                    .when_some(detail, |col, detail| {
                                        col.child(
                                            div()
                                                .truncate()
                                                .font_family(theme::MONO)
                                                .text_size(px(10.))
                                                .text_color(color(theme::SUBTLE))
                                                .child(detail),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .opacity(0.)
                                    .group_hover("value-row", |s| s.opacity(1.))
                                    .child(icon_button(("remove-value", i), Icon::X).on_click(cx.listener(
                                        move |this, _: &ClickEvent, _, cx| {
                                            let remove = remove.clone();
                                            this.edit_condition(|_, values, _| values.retain(|v| *v != remove), cx)
                                        },
                                    ))),
                            )
                            .into_any_element()
                    })
                    .collect();
                vec![
                    field("Name").child(self.rules_editor.node_name.clone()).into_any_element(),
                    field("Match by")
                        .child(
                            div().flex().flex_wrap().gap(px(4.)).children(Match::ALL.into_iter().map(|option| {
                                chip(
                                    SharedString::from(format!("kind-{}", option.label())),
                                    option.label(),
                                    Some(match_icon(option)),
                                    option == kind,
                                    cx.listener(move |this, _: &ClickEvent, _, cx| this.set_condition_kind(option, cx)),
                                )
                            })),
                        )
                        .into_any_element(),
                    field(if values.len() > 1 { "Any of" } else { "Value" })
                        .child(if kind == Match::App {
                            self.render_app_picker(values, cx)
                        } else {
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(div().flex_1().min_w_0().child(self.rules_editor.value.clone()))
                                .child(
                                    icon_button("add-value", Icon::Plus)
                                        .size(px(38.))
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(color(theme::BORDER))
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_typed_value(cx))),
                                )
                                .into_any_element()
                        })
                        .when_some(self.rules_editor.error.clone(), |f, error| {
                            f.child(div().text_size(px(12.)).text_color(color(theme::DANGER)).child(error))
                        })
                        .when(!rows.is_empty(), |f| {
                            f.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color(theme::BORDER))
                                    .children(rows),
                            )
                        })
                        .into_any_element(),
                    field("When")
                        .child(segmented(
                            "negate",
                            [("Matches", false), ("Doesn't match", true)]
                                .into_iter()
                                .map(|(label, value)| {
                                    (
                                        label,
                                        negate == value,
                                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            this.edit_condition(|_, _, negate| *negate = value, cx)
                                        }),
                                    )
                                })
                                .collect(),
                        ))
                        .into_any_element(),
                ]
            }
            NodeKind::Result { action } => {
                let incoming = set.graph.edges.iter().filter(|e| e.to == id).count();
                let current = *action;
                vec![
                    field("Send matching traffic")
                        .child(div().flex().flex_wrap().gap(px(4.)).children(Action::ALL.into_iter().map(|option| {
                            let target = id.clone();
                            chip(
                                SharedString::from(format!("action-{}", option.label())),
                                option.label(),
                                None,
                                option == current,
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if let Some(node) = this.editing_rule_set_mut().and_then(|s| s.graph.node_mut(&target)) {
                                        node.kind = NodeKind::Result { action: option };
                                    }
                                    this.graph_changed(cx);
                                }),
                            )
                        })))
                        .into_any_element(),
                    note(&match incoming {
                        0 => "Nothing leads here yet. Drag a wire from a condition's ● onto it.".to_string(),
                        1 => "1 wire leads here.".to_string(),
                        n => format!("{n} wires lead here."),
                    })
                    .into_any_element(),
                ]
            }
        };

        let title_color = match &node.kind {
            NodeKind::Result { action } => action_color(*action),
            _ => color(theme::TEXT),
        };
        let delete_id = id.clone();
        Some(
            div()
                .id("inspector")
                .w(px(INSPECTOR_WIDTH))
                .flex_shrink_0()
                .h_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(20.))
                .p(px(18.))
                .bg(color(theme::SIDEBAR))
                .border_l_1()
                .border_color(color(theme::BORDER))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(title_color)
                                .child(node_label(node)),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(2.))
                                .when(!is_traffic(&id), |row| {
                                    row.child(icon_button("delete-node", Icon::Trash).on_click(cx.listener(
                                        move |this, _: &ClickEvent, window, cx| this.delete_node(&delete_id, window, cx),
                                    )))
                                })
                                .child(icon_button("close-inspector", Icon::X).on_click(cx.listener(
                                    |this, _: &ClickEvent, window, cx| this.select_node(None, window, cx),
                                ))),
                        ),
                )
                .children(body)
                .into_any_element(),
        )
    }
}

/// A labelled block in the inspector.
fn field(label: &str) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(caption(label.to_uppercase()))
}

fn note(text: &str) -> gpui::Div {
    div()
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(color(theme::MUTED))
        .child(text.to_string())
}

/// A small toggle button among others.
fn chip(
    id: SharedString,
    label: &'static str,
    glyph: Option<Icon>,
    selected: bool,
    listener: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(10.))
        .rounded(px(6.))
        .border_1()
        .text_size(px(12.))
        .cursor_pointer()
        .when(selected, |c| {
            c.bg(color(theme::RAISED))
                .border_color(color(theme::BORDER_STRONG))
                .text_color(color(theme::TEXT))
        })
        .when(!selected, |c| {
            c.border_color(color(theme::BORDER))
                .text_color(color(theme::MUTED))
                .hover(|s| s.text_color(color(theme::TEXT)))
        })
        .when_some(glyph, |c, glyph| c.child(icon(glyph, 12.)))
        .child(label)
        .on_click(listener)
}

type Listener = Box<dyn Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static>;

/// Options side by side; the chosen one is raised.
pub(super) fn segmented(
    id: &'static str,
    options: Vec<(&'static str, bool, impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static)>,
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
