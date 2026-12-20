//! The rule set canvas: nodes you drag around, wires you drag between
//! ports, a + on every node to add what comes next. Drag the background or
//! scroll to pan; ⌘-scroll (or the buttons) to zoom.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, ClickEvent, Context, ElementId, FocusHandle, Focusable, FontWeight, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point, ScrollWheelEvent,
    SharedString, Window, canvas, div, fill, point, prelude::*, px, size,
};

use super::AstryxApp;
use super::rule_server::Pick;
use super::menu::{self, MenuEntry};
use crate::apps;
use crate::proxy::rules::{Action, Graph, Match, Node, NodeKind, TRAFFIC};
use crate::theme::{self, color};
use crate::ui::{Icon, caption, icon};

const CONDITION_WIDTH: f32 = 232.;
const RESULT_WIDTH: f32 = 150.;
const TRAFFIC_WIDTH: f32 = 190.;
const HEADER: f32 = 36.;
const ROW: f32 = 22.;
const MAX_ROWS: usize = 4;
const PORT: f32 = 12.;
const PLUS: f32 = 22.;
/// Horizontal room left between a node and what's added after it.
const GAP_X: f32 = 90.;
const GAP_Y: f32 = 28.;
const MIN_ZOOM: f32 = 0.4;
const MAX_ZOOM: f32 = 2.;
const WARNING: u32 = 0xe8b04a;

enum Drag {
    Pan { mouse: Point<Pixels>, pan: Point<Pixels> },
    Node { id: String, grab: (f32, f32), before: Vec<(Vec<String>, Action)> },
    Wire { from: String, cursor: Point<Pixels> },
}

pub struct CanvasView {
    pub pan: Point<Pixels>,
    pub zoom: f32,
    /// The canvas' top-left corner in the window, from the last paint.
    origin: Rc<Cell<Point<Pixels>>>,
    drag: Option<Drag>,
    pub selected: Option<String>,
    /// A selected wire (from, to); Backspace removes it.
    pub selected_edge: Option<(String, String)>,
    /// The wire under the pointer.
    hovered_edge: Option<(String, String)>,
    /// Why the last wire couldn't be made.
    pub hint: Option<String>,
    pub focus: FocusHandle,
}

impl CanvasView {
    pub fn new(focus: FocusHandle) -> Self {
        CanvasView {
            pan: point(px(32.), px(32.)),
            zoom: 1.,
            origin: Rc::new(Cell::new(Point::default())),
            drag: None,
            selected: None,
            selected_edge: None,
            hovered_edge: None,
            hint: None,
            focus,
        }
    }

    pub fn reset(&mut self) {
        self.pan = point(px(32.), px(32.));
        self.zoom = 1.;
        self.drag = None;
        self.selected = None;
        self.selected_edge = None;
        self.hovered_edge = None;
        self.hint = None;
    }

    /// A canvas position, in the canvas' own (unzoomed) units, for a window point.
    fn to_world(&self, position: Point<Pixels>) -> (f32, f32) {
        let origin = self.origin.get();
        (
            f32::from(position.x - origin.x - self.pan.x) / self.zoom,
            f32::from(position.y - origin.y - self.pan.y) / self.zoom,
        )
    }

    /// Where a canvas position is drawn, relative to the canvas' corner.
    fn to_local(&self, x: f32, y: f32) -> Point<Pixels> {
        point(px(x * self.zoom) + self.pan.x, px(y * self.zoom) + self.pan.y)
    }

    fn zoom_at(&mut self, position: Point<Pixels>, zoom: f32) {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let (x, y) = self.to_world(position);
        let origin = self.origin.get();
        self.zoom = zoom;
        self.pan = point(
            position.x - origin.x - px(x * zoom),
            position.y - origin.y - px(y * zoom),
        );
    }
}

pub fn node_size(node: &Node) -> (f32, f32) {
    match &node.kind {
        NodeKind::Traffic => (TRAFFIC_WIDTH, 96.),
        NodeKind::Condition { values, .. } => {
            let rows = values.len().clamp(1, MAX_ROWS) + usize::from(values.len() > MAX_ROWS);
            (CONDITION_WIDTH, HEADER + rows as f32 * ROW + 12.)
        }
        NodeKind::Result { action: Action::Server(_) } => (204., 52.),
        NodeKind::Result { .. } => (RESULT_WIDTH, 52.),
    }
}

fn input_port(node: &Node) -> (f32, f32) {
    let (_, h) = node_size(node);
    (node.x, node.y + h / 2.)
}

fn output_port(node: &Node) -> (f32, f32) {
    let (w, h) = node_size(node);
    (node.x + w, node.y + h / 2.)
}

pub fn match_icon(kind: Match) -> Icon {
    match kind {
        Match::App => Icon::App,
        Match::Domain => Icon::Globe,
        Match::Subdomains => Icon::Subdomains,
        Match::Mask => Icon::Mask,
        Match::Ip => Icon::Server,
    }
}

pub fn action_color(action: Action) -> Hsla {
    match action {
        Action::Proxy | Action::Server(_) => color(theme::accent()),
        Action::Direct => color(0x7fb2f0),
        Action::Block => color(theme::DANGER),
    }
}

fn action_icon(action: Action) -> Icon {
    match action {
        Action::Proxy => Icon::Zap,
        Action::Server(_) => Icon::Server,
        Action::Direct => Icon::Globe,
        Action::Block => Icon::X,
    }
}

struct Wire {
    from: Point<Pixels>,
    to: Point<Pixels>,
    color: Hsla,
    width: f32,
}

impl AstryxApp {
    fn editing_graph(&self) -> Option<&Graph> {
        self.editing_rule_set().map(|s| &s.graph)
    }

    fn editing_graph_mut(&mut self) -> Option<&mut Graph> {
        self.editing_rule_set_mut().map(|s| &mut s.graph)
    }

    /// Saves a change to the open graph; a live connection using it restarts.
    pub(super) fn graph_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.editing_rule_set().map(|s| s.id.clone()) {
            self.rules_changed(&id, cx);
        }
    }

    pub(super) fn select_node(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.canvas.selected = id.clone();
        self.canvas.selected_edge = None;
        self.rules_editor.error = None;
        let kind = id
            .and_then(|id| self.editing_graph()?.node(&id).map(|n| n.kind.clone()));
        match kind {
            Some(NodeKind::Condition { kind, .. }) => {
                let name = self
                    .canvas
                    .selected
                    .as_ref()
                    .and_then(|id| self.editing_graph()?.node(id)?.name.clone())
                    .unwrap_or_default();
                self.rules_editor.node_name.update(cx, |input, cx| input.set_text(&name, cx));
                self.rules_editor.value.update(cx, |input, cx| {
                    input.clear(cx);
                    input.set_placeholder(kind.placeholder(), cx);
                });
                self.rules_editor.picker_open = false;
                if kind == Match::App {
                    self.load_app_icons(cx);
                }
                window.focus(&self.rules_editor.value.read(cx).focus_handle(cx));
            }
            _ => window.focus(&self.canvas.focus),
        }
        cx.notify();
    }

    /// Adds a node after `from` (if any) at a free spot, and selects it.
    /// A result reuses an existing node with the same action.
    pub(super) fn add_node_after(
        &mut self,
        from: Option<String>,
        kind: NodeKind,
        at: Option<(f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(graph) = self.editing_graph_mut() else {
            return;
        };
        let existing = match &kind {
            NodeKind::Result { action } => graph
                .nodes
                .iter()
                .find(|n| matches!(&n.kind, NodeKind::Result { action: a } if a == action))
                .map(|n| n.id.clone()),
            _ => None,
        };
        let id = match existing.filter(|_| from.is_some() && at.is_none()) {
            Some(id) => id,
            None => {
                let (x, y) = at.unwrap_or_else(|| free_spot(graph, from.as_deref(), &kind));
                graph.add_node(kind.clone(), x, y)
            }
        };
        if let Some(from) = from
            && let Err(e) = graph.connect(&from, &id)
        {
            self.canvas.hint = Some(e);
        }
        let select = matches!(kind, NodeKind::Condition { .. });
        self.graph_changed(cx);
        if select {
            self.select_node(Some(id), window, cx);
        }
    }

    fn add_menu(&self, from: Option<String>, at: Option<(f32, f32)>) -> Vec<MenuEntry> {
        let mut entries = vec![menu::label("Condition")];
        for kind in Match::ALL {
            let from = from.clone();
            entries.push(menu::item(kind.label(), match_icon(kind), move |this, window, cx| {
                let node = NodeKind::Condition {
                    kind,
                    values: Vec::new(),
                    negate: false,
                };
                this.add_node_after(from.clone(), node, at, window, cx);
            }));
        }
        entries.push(MenuEntry::Separator);
        entries.push(menu::label("Result"));
        for action in Action::BUILT_IN {
            let from = from.clone();
            entries.push(menu::item(action.label(), action_icon(action), move |this, window, cx| {
                this.add_node_after(from.clone(), NodeKind::Result { action }, at, window, cx);
            }));
        }
        entries.push(menu::item("Choose server…", Icon::Server, move |this, window, cx| {
            this.open_rule_picker(Pick::Add { from: from.clone(), at }, window, cx);
        }));
        entries
    }

    fn node_menu(&self, node: &Node) -> Vec<MenuEntry> {
        let id = node.id.clone();
        let mut entries = Vec::new();
        match &node.kind {
            NodeKind::Traffic => {
                entries.push(menu::label("Everything else"));
                for action in [Action::Proxy, Action::Direct] {
                    entries.push(menu::item(action.label(), action_icon(action), move |this, _, cx| {
                        this.set_fallback(action, cx)
                    }));
                }
                entries.push(menu::item("Choose server…", Icon::Server, move |this, window, cx| {
                    this.open_rule_picker(Pick::Edit(TRAFFIC.into()), window, cx);
                }));
                return entries;
            }
            NodeKind::Condition { negate, .. } => {
                let toggle = id.clone();
                entries.push(menu::item(
                    if *negate { "Match normally" } else { "Invert (doesn't match)" },
                    Icon::Mask,
                    move |this, _, cx| {
                        if let Some(graph) = this.editing_graph_mut()
                            && let Some(NodeKind::Condition { negate, .. }) =
                                graph.node_mut(&toggle).map(|n| &mut n.kind)
                        {
                            *negate = !*negate;
                        }
                        this.graph_changed(cx);
                    },
                ));
            }
            NodeKind::Result { action } => {
                entries.push(menu::label("Result"));
                let change = id.clone();
                entries.push(menu::item("Choose server…", Icon::Server, move |this, window, cx| {
                    this.open_rule_picker(Pick::Edit(change.clone()), window, cx);
                }));
                for other in Action::BUILT_IN.into_iter().filter(|a| a != action) {
                    let change = id.clone();
                    entries.push(menu::item(
                        format!("Change to {}", other.label()),
                        action_icon(other),
                        move |this, _, cx| {
                            if let Some(node) = this.editing_graph_mut().and_then(|g| g.node_mut(&change)) {
                                node.kind = NodeKind::Result { action: other };
                            }
                            this.graph_changed(cx);
                        },
                    ));
                }
            }
        }
        if matches!(node.kind, NodeKind::Condition { .. }) {
            let rename = id.clone();
            entries.push(menu::item("Rename", Icon::Mask, move |this, window, cx| {
                this.select_node(Some(rename.clone()), window, cx);
                let input = this.rules_editor.node_name.clone();
                window.focus(&input.read(cx).focus_handle(cx));
                input.update(cx, |input, cx| input.select_everything(cx));
            }));
        }
        let duplicate = id.clone();
        entries.push(menu::item("Duplicate", Icon::Copy, move |this, window, cx| {
            let Some(graph) = this.editing_graph_mut() else {
                return;
            };
            let Some(node) = graph.node(&duplicate).cloned() else {
                return;
            };
            let copy = graph.add_node(node.kind, node.x + 24., node.y + 24.);
            this.graph_changed(cx);
            this.select_node(Some(copy), window, cx);
        }));
        let unwire = id.clone();
        entries.push(menu::item("Disconnect all", Icon::Unplug, move |this, _, cx| {
            if let Some(graph) = this.editing_graph_mut() {
                graph.edges.retain(|e| e.from != unwire && e.to != unwire);
            }
            this.graph_changed(cx);
        }));
        entries.push(MenuEntry::Separator);
        entries.push(menu::danger("Delete", Icon::Trash, move |this, window, cx| {
            this.delete_node(&id, window, cx)
        }));
        entries
    }

    pub(super) fn delete_node(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(graph) = self.editing_graph_mut() {
            graph.remove_node(id);
        }
        if self.canvas.selected.as_deref() == Some(id) {
            self.select_node(None, window, cx);
        }
        self.graph_changed(cx);
    }

    // Mouse

    fn canvas_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.canvas.hint = None;
        if let Some(edge) = self.wire_at(event.position) {
            self.select_edge(Some(edge), window, cx);
            return;
        }
        self.canvas.drag = Some(Drag::Pan {
            mouse: event.position,
            pan: self.canvas.pan,
        });
        if self.canvas.selected.is_some() || self.canvas.selected_edge.is_some() {
            self.select_node(None, window, cx);
        }
        window.focus(&self.canvas.focus);
    }

    pub(super) fn select_edge(&mut self, edge: Option<(String, String)>, window: &mut Window, cx: &mut Context<Self>) {
        self.canvas.selected = None;
        self.canvas.selected_edge = edge;
        window.focus(&self.canvas.focus);
        cx.notify();
    }

    pub(super) fn delete_edge(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        if let Some(graph) = self.editing_graph_mut() {
            graph.disconnect(from, to);
        }
        if self.canvas.selected_edge.as_ref().is_some_and(|(f, t)| f == from && t == to) {
            self.canvas.selected_edge = None;
        }
        self.canvas.hovered_edge = None;
        self.graph_changed(cx);
    }

    /// The wire under a window position, if any (the nearest within reach).
    fn wire_at(&self, position: Point<Pixels>) -> Option<(String, String)> {
        let graph = self.editing_graph()?;
        let view = &self.canvas;
        let origin = view.origin.get();
        let at = (f32::from(position.x - origin.x), f32::from(position.y - origin.y));
        let reach = 7.;
        graph
            .edges
            .iter()
            .filter_map(|edge| {
                let (source, target) = (graph.node(&edge.from)?, graph.node(&edge.to)?);
                let (fx, fy) = output_port(source);
                let (tx, ty) = input_port(target);
                let distance = distance_to_wire(view.to_local(fx, fy), view.to_local(tx, ty), view.zoom, at);
                (distance <= reach).then(|| (distance, (edge.from.clone(), edge.to.clone())))
            })
            .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(_, edge)| edge)
    }

    fn canvas_right_click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((from, to)) = self.wire_at(event.position) {
            self.select_edge(Some((from.clone(), to.clone())), window, cx);
            let entries = vec![menu::danger("Remove connection", Icon::Unplug, move |this, _, cx| {
                this.delete_edge(&from, &to, cx)
            })];
            self.show_menu(event.position, entries, cx);
            return;
        }
        let at = self.canvas.to_world(event.position);
        let mut entries = vec![menu::label("Add here")];
        entries.extend(self.add_menu(None, Some(at)).into_iter().skip(1));
        entries.push(MenuEntry::Separator);
        entries.push(menu::item("Reset view", Icon::Refresh, |this, _, cx| {
            this.canvas.pan = point(px(32.), px(32.));
            this.canvas.zoom = 1.;
            cx.notify();
        }));
        self.show_menu(event.position, entries, cx);
    }

    fn node_mouse_down(&mut self, id: &str, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(node) = self.editing_graph().and_then(|g| g.node(id)) else {
            return;
        };
        let (x, y) = self.canvas.to_world(event.position);
        let grab = (x - node.x, y - node.y);
        let before = self.editing_graph().map(Graph::path_order).unwrap_or_default();
        self.canvas.drag = Some(Drag::Node {
            id: id.to_string(),
            grab,
            before,
        });
        if self.canvas.selected.as_deref() != Some(id) {
            self.select_node(Some(id.to_string()), window, cx);
        }
    }

    fn canvas_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let drag = match &self.canvas.drag {
            Some(drag) if event.dragging() => drag,
            _ => {
                let hovered = self.wire_at(event.position);
                if hovered != self.canvas.hovered_edge {
                    self.canvas.hovered_edge = hovered;
                    cx.notify();
                }
                return;
            }
        };
        match drag {
            Drag::Pan { mouse, pan } => {
                self.canvas.pan = *pan + (event.position - *mouse);
            }
            Drag::Node { id, grab, .. } => {
                let id = id.clone();
                let grab = *grab;
                let (x, y) = self.canvas.to_world(event.position);
                if let Some(node) = self.editing_graph_mut().and_then(|g| g.node_mut(&id)) {
                    node.x = (x - grab.0).round();
                    node.y = (y - grab.1).round();
                }
            }
            Drag::Wire { from, .. } => {
                self.canvas.drag = Some(Drag::Wire {
                    from: from.clone(),
                    cursor: event.position,
                });
            }
        }
        cx.notify();
    }

    fn canvas_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.canvas.drag.take() else {
            return;
        };
        match drag {
            Drag::Pan { .. } => {}
            Drag::Node { before, .. } => {
                // Moving a node can change which branch is tried first.
                let after = self.editing_graph().map(Graph::path_order).unwrap_or_default();
                if after != before {
                    self.graph_changed(cx);
                } else {
                    self.save();
                }
            }
            Drag::Wire { from, .. } => {
                let (x, y) = self.canvas.to_world(event.position);
                let target = self.editing_graph().and_then(|g| {
                    g.nodes.iter().rev().find(|n| {
                        let (w, h) = node_size(n);
                        x >= n.x - 14. && x <= n.x + w + 14. && y >= n.y - 14. && y <= n.y + h + 14.
                    })
                });
                match target.map(|n| n.id.clone()) {
                    Some(to) if to != from => {
                        let result = self.editing_graph_mut().map(|g| g.connect(&from, &to));
                        match result {
                            Some(Err(e)) => self.canvas.hint = Some(e),
                            _ => self.graph_changed(cx),
                        }
                    }
                    Some(_) => {}
                    // Dropped on empty canvas: choose what to add there.
                    None => {
                        let entries = self.add_menu(Some(from), Some((x, y - 20.)));
                        self.show_menu(event.position, entries, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    fn canvas_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(18.));
        if event.modifiers.platform || event.modifiers.control {
            let factor = 1. - f32::from(delta.y) * 0.004;
            self.canvas.zoom_at(event.position, self.canvas.zoom * factor);
        } else {
            self.canvas.pan = self.canvas.pan + delta;
        }
        cx.notify();
    }

    // Rendering

    pub(super) fn render_canvas(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(graph) = self.editing_graph() else {
            return div().into_any_element();
        };
        let view = &self.canvas;
        let zoom = view.zoom;
        let leads = graph.leads_to_result();
        let fallback = self.editing_rule_set().map(|s| s.fallback).unwrap_or(Action::Proxy);

        let mut wires = Vec::new();
        let mut badges: Vec<AnyElement> = Vec::new();
        for source in &graph.nodes {
            let outputs = graph.outputs(&source.id);
            let numbered = outputs.len() > 1;
            for (order, edge) in outputs.into_iter().enumerate() {
                let Some(target) = graph.node(&edge.to) else {
                    continue;
                };
                let key = Some((edge.from.clone(), edge.to.clone()));
                let selected = view.selected_edge == key;
                let hovered = view.hovered_edge == key;
                let base = match &target.kind {
                    NodeKind::Result { action } => action_color(*action),
                    _ => color(theme::MUTED),
                };
                let (tint, width) = if selected {
                    (color(theme::TEXT), 3.2)
                } else if hovered {
                    (base, 2.8)
                } else {
                    (base.opacity(0.75), 2.)
                };
                let (fx, fy) = output_port(source);
                let (tx, ty) = input_port(target);
                let from = view.to_local(fx, fy);
                let to = view.to_local(tx, ty);
                if numbered {
                    badges.push(order_badge(from, to, zoom, order + 1, selected));
                }
                wires.push(Wire { from, to, color: tint, width });
            }
        }
        // While a wire is dragged: where it would land, and whether it may.
        let mut wire_target: Option<(String, bool)> = None;
        if let Some(Drag::Wire { from, cursor }) = &view.drag
            && let Some(source) = graph.node(from)
        {
            let (x, y) = view.to_world(*cursor);
            wire_target = graph
                .nodes
                .iter()
                .rev()
                .find(|n| {
                    let (w, h) = node_size(n);
                    n.id != *from && x >= n.x - 14. && x <= n.x + w + 14. && y >= n.y - 14. && y <= n.y + h + 14.
                })
                .map(|n| (n.id.clone(), graph.can_connect(from, &n.id).is_ok()));
            let (sx, sy) = output_port(source);
            let end = match wire_target.as_ref().and_then(|(id, _)| graph.node(id)) {
                Some(target) => {
                    let (tx, ty) = input_port(target);
                    view.to_local(tx, ty)
                }
                None => *cursor - view.origin.get(),
            };
            let tint = match &wire_target {
                Some((_, false)) => color(theme::DANGER),
                _ => color(theme::accent()),
            };
            wires.push(Wire {
                from: view.to_local(sx, sy),
                to: end,
                color: tint,
                width: 2.4,
            });
        }

        let nodes: Vec<AnyElement> = graph
            .nodes
            .iter()
            .flat_map(|node| {
                let target = wire_target.as_ref().filter(|(id, _)| *id == node.id).map(|(_, ok)| *ok);
                self.node_elements(node, leads.contains(&node.id), fallback, target, cx)
            })
            .collect();
        let only_traffic = graph.nodes.len() == 1;

        let origin = view.origin.clone();
        let pan = view.pan;
        let layer = canvas(
            move |bounds, _, _| {
                origin.set(bounds.origin);
                bounds
            },
            move |bounds, _, window, _| {
                paint_grid(bounds, pan, zoom, window);
                for wire in wires {
                    let from = bounds.origin + wire.from;
                    let to = bounds.origin + wire.to;
                    let reach = (f32::from(to.x - from.x).abs() * 0.5).max(50. * zoom);
                    let mut path = PathBuilder::stroke(px((wire.width * zoom).max(1.2)));
                    path.move_to(from);
                    path.cubic_bezier_to(
                        to,
                        point(from.x + px(reach), from.y),
                        point(to.x - px(reach), to.y),
                    );
                    if let Ok(path) = path.build() {
                        window.paint_path(path, wire.color);
                    }
                }
            },
        )
        .absolute()
        .size_full();

        div()
            .id("rules-canvas")
            .key_context("RulesCanvas")
            .track_focus(&view.focus)
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(color(theme::BACKGROUND))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::canvas_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::canvas_right_click))
            .on_mouse_move(cx.listener(Self::canvas_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::canvas_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::canvas_mouse_up))
            .on_scroll_wheel(cx.listener(Self::canvas_scroll))
            .child(layer)
            .children(badges)
            .children(nodes)
            .when(only_traffic, |c| {
                let (x, y) = (40. + TRAFFIC_WIDTH + 60., 160. + 30.);
                let at = view.to_local(x, y);
                c.child(
                    div()
                        .absolute()
                        .left(at.x)
                        .top(at.y)
                        .text_size(px(12.5 * zoom.max(0.8)))
                        .text_color(color(theme::SUBTLE))
                        .child("Click + to add a condition"),
                )
            })
            .child(self.render_canvas_toolbar(cx))
            .when_some(view.hint.clone(), |c, hint| {
                c.child(
                    div()
                        .absolute()
                        .top(px(14.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(12.))
                                .py(px(7.))
                                .rounded(px(8.))
                                .bg(color(theme::RAISED))
                                .border_1()
                                .border_color(color(theme::DANGER).opacity(0.4))
                                .text_size(px(12.))
                                .text_color(color(theme::DANGER))
                                .child(icon(Icon::Alert, 13.).text_color(color(theme::DANGER)))
                                .child(hint),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_canvas_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let zoom_button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded(px(6.))
                .text_size(px(15.))
                .text_color(color(theme::MUTED))
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)).text_color(color(theme::TEXT)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(label)
        };
        let center = |this: &AstryxApp| {
            let origin = this.canvas.origin.get();
            origin + point(px(300.), px(200.))
        };
        div()
            .absolute()
            .bottom(px(16.))
            .left(px(16.))
            .right(px(16.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .p(px(3.))
                    .rounded(px(8.))
                    .bg(color(theme::SIDEBAR))
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .child(zoom_button("zoom-out", "−").on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            let at = center(this);
                            this.canvas.zoom_at(at, this.canvas.zoom / 1.2);
                            cx.notify();
                        },
                    )))
                    .child(
                        div()
                            .id("zoom-reset")
                            .w(px(46.))
                            .flex()
                            .justify_center()
                            .font_family(theme::MONO)
                            .text_size(px(11.))
                            .text_color(color(theme::MUTED))
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(format!("{:.0}%", self.canvas.zoom * 100.))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.canvas.zoom = 1.;
                                this.canvas.pan = point(px(32.), px(32.));
                                cx.notify();
                            })),
                    )
                    .child(zoom_button("zoom-in", "+").on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            let at = center(this);
                            this.canvas.zoom_at(at, this.canvas.zoom * 1.2);
                            cx.notify();
                        },
                    ))),
            )
            .child(caption("Drag to connect · Right-click for options")
                .min_w_0().truncate())
    }

    /// A node, plus its input port, output port and + button.
    fn node_elements(
        &self,
        node: &Node,
        leads: bool,
        fallback: Action,
        wire_target: Option<bool>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let view = &self.canvas;
        let zoom = view.zoom;
        let z = |v: f32| px(v * zoom);
        let (w, h) = node_size(node);
        let at = view.to_local(node.x, node.y);
        let selected = view.selected.as_deref() == Some(node.id.as_str());
        let id = node.id.clone();
        let menu_node = node.clone();

        let (border, background) = match &node.kind {
            NodeKind::Result { action } => (action_color(*action).opacity(0.7), action_color(*action).opacity(0.1)),
            NodeKind::Condition { values, .. } if values.is_empty() || !leads => {
                (color(WARNING).opacity(0.55), color(theme::SURFACE))
            }
            _ => (color(theme::BORDER_STRONG), color(theme::SURFACE)),
        };

        let body = match &node.kind {
            NodeKind::Traffic => div()
                .flex()
                .flex_col()
                .h_full()
                .justify_between()
                .p(z(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(z(8.))
                        .child(icon(Icon::Activity, 15. * zoom).text_color(color(theme::accent())))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Traffic")),
                )
                .child(
                    div()
                        .text_size(z(11.))
                        .text_color(color(theme::MUTED))
                        .child("Every connection starts here"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(z(6.))
                        .text_size(z(11.))
                        .text_color(color(theme::SUBTLE))
                        .child("Everything else →")
                        .child(
                            div()
                                .text_color(action_color(fallback))
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(self.route_name(fallback)),
                        ),
                ),
            NodeKind::Condition { kind, values, negate } => {
                let mut rows: Vec<AnyElement> = values
                    .iter()
                    .take(MAX_ROWS)
                    .map(|value| {
                        let text = if *kind == Match::App {
                            apps::display_name(value)
                        } else {
                            value.clone()
                        };
                        div()
                            .h(z(ROW))
                            .flex()
                            .items_center()
                            .truncate()
                            .font_family(theme::MONO)
                            .text_size(z(11.5))
                            .child(text)
                            .into_any_element()
                    })
                    .collect();
                if values.len() > MAX_ROWS {
                    rows.push(
                        div()
                            .h(z(ROW))
                            .text_size(z(11.))
                            .text_color(color(theme::SUBTLE))
                            .child(format!("+{} more", values.len() - MAX_ROWS))
                            .into_any_element(),
                    );
                }
                if values.is_empty() {
                    rows.push(
                        div()
                            .h(z(ROW))
                            .flex()
                            .items_center()
                            .text_size(z(11.5))
                            .text_color(color(WARNING))
                            .child("Add a value")
                            .into_any_element(),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(z(HEADER))
                            .flex()
                            .items_center()
                            .gap(z(8.))
                            .px(z(12.))
                            .border_b_1()
                            .border_color(color(theme::BORDER))
                            .child(icon(match_icon(*kind), 13. * zoom).text_color(color(theme::MUTED)))
                            .child(match &node.name {
                                // Named: the name first, the match type after it.
                                Some(name) => div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_baseline()
                                    .gap(z(6.))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(z(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(color(theme::TEXT))
                                            .child(name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(z(10.5))
                                            .text_color(color(theme::SUBTLE))
                                            .child(kind.label()),
                                    )
                                    .into_any_element(),
                                None => div()
                                    .flex_1()
                                    .truncate()
                                    .text_size(z(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color(theme::MUTED))
                                    .child(kind.label())
                                    .into_any_element(),
                            })
                            .when(*negate, |row| {
                                row.child(
                                    div()
                                        .px(z(5.))
                                        .rounded(z(4.))
                                        .bg(color(theme::DANGER).opacity(0.15))
                                        .font_family(theme::MONO)
                                        .text_size(z(9.5))
                                        .text_color(color(theme::DANGER))
                                        .child("NOT"),
                                )
                            })
                            .when(!leads && !values.is_empty(), |row| {
                                row.child(icon(Icon::Alert, 12. * zoom).text_color(color(WARNING)))
                            }),
                    )
                    .child(div().px(z(12.)).py(z(6.)).flex().flex_col().children(rows))
            }
            NodeKind::Result { action } => div()
                .h_full()
                .px(z(10.))
                .flex()
                .items_center()
                .justify_center()
                .gap(z(8.))
                .child(icon(action_icon(*action), 15. * zoom).text_color(action_color(*action)))
                .child(
                    div()
                        .text_size(z(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(action_color(*action))
                        .min_w_0()
                        .truncate()
                        .child(self.route_name(*action)),
                ),
        };

        let mut elements = vec![
            div()
                .id(ElementId::Name(format!("node-{}", node.id).into()))
                .absolute()
                .left(at.x)
                .top(at.y)
                .w(z(w))
                .h(z(h))
                .overflow_hidden()
                .rounded(z(10.))
                .border_1()
                .border_color(match wire_target {
                    Some(true) => color(theme::accent()),
                    Some(false) => color(theme::DANGER),
                    None if selected => color(theme::TEXT).opacity(0.85),
                    None => border,
                })
                .bg(background)
                .shadow_md()
                .text_size(z(13.))
                .cursor_grab()
                .child(body)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        this.node_mouse_down(&id, event, window, cx)
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.select_node(Some(menu_node.id.clone()), window, cx);
                        let entries = this.node_menu(&menu_node);
                        this.show_menu(event.position, entries, cx);
                    }),
                )
                .into_any_element(),
        ];

        let port = |x: f32, y: f32, filled: bool| {
            let at = view.to_local(x, y);
            let d = PORT * zoom.max(0.7);
            div()
                .absolute()
                .left(at.x - px(d / 2.))
                .top(at.y - px(d / 2.))
                .size(px(d))
                .rounded_full()
                .border_2()
                .border_color(color(theme::MUTED))
                .bg(if filled { color(theme::MUTED) } else { color(theme::BACKGROUND) })
        };

        if node.kind != NodeKind::Traffic {
            let (x, y) = input_port(node);
            elements.push(port(x, y, false).into_any_element());
        }
        if !matches!(node.kind, NodeKind::Result { .. }) {
            // The + shows where it helps: on a selected node, or one with
            // nothing after it yet (elsewhere it would sit on the wires).
            let show_plus = selected || !self.editing_graph().is_some_and(|g| g.edges.iter().any(|e| e.from == node.id));
            let (x, y) = output_port(node);
            let wire_from = node.id.clone();
            elements.push(
                port(x, y, true)
                    .id(ElementId::Name(format!("out-{}", node.id).into()))
                    .cursor_crosshair()
                    .hover(|s| s.bg(color(theme::accent())).border_color(color(theme::accent())))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.canvas.hint = None;
                            this.canvas.drag = Some(Drag::Wire {
                                from: wire_from.clone(),
                                cursor: event.position,
                            });
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
            if show_plus {
                // Beside the port when nothing leaves it; below it otherwise,
                // clear of the wires.
                let has_outputs = !show_plus || self.editing_graph().is_some_and(|g| g.edges.iter().any(|e| e.from == node.id));
                let plus_at = if has_outputs { view.to_local(x + 6., y + 20.) } else { view.to_local(x + 14., y) };
                let d = PLUS * zoom.max(0.7);
                let from = node.id.clone();
                elements.push(
                    div()
                        .id(ElementId::Name(format!("plus-{}", node.id).into()))
                        .absolute()
                        .left(plus_at.x)
                        .top(plus_at.y - px(d / 2.))
                        .size(px(d))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(color(theme::RAISED))
                        .border_1()
                        .border_color(color(theme::BORDER_STRONG))
                        .text_color(color(theme::MUTED))
                        .cursor_pointer()
                        .hover(|s| {
                            s.bg(color(theme::accent()))
                                .border_color(color(theme::accent()))
                                .text_color(color(theme::ON_ACCENT))
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(icon(Icon::Plus, 12. * zoom.max(0.7)))
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            let entries = this.add_menu(Some(from.clone()), None);
                            this.show_menu(event.position(), entries, cx);
                        }))
                        .into_any_element(),
                );
            }
        }
        elements
    }
}

/// A free place to the right of `from`, below anything already there.
fn free_spot(graph: &Graph, from: Option<&str>, kind: &NodeKind) -> (f32, f32) {
    let probe = Node {
        id: String::new(),
        name: None,
        x: 0.,
        y: 0.,
        kind: kind.clone(),
    };
    let (_, height) = node_size(&probe);
    let Some(source) = from.and_then(|id| graph.node(id)) else {
        return (320., 60.);
    };
    let (sw, sh) = node_size(source);
    let x = source.x + sw + GAP_X;
    let below = graph
        .edges
        .iter()
        .filter(|e| e.from == source.id)
        .filter_map(|e| graph.node(&e.to))
        .map(|n| n.y + node_size(n).1 + GAP_Y)
        .fold(None, |lowest: Option<f32>, y| Some(lowest.map_or(y, |l| l.max(y))));
    let y = below.unwrap_or(source.y + sh / 2. - height / 2.);
    (x, y)
}

/// The wire's curve: start, two control points, end (as it's drawn).
fn wire_curve(from: Point<Pixels>, to: Point<Pixels>, zoom: f32) -> [(f32, f32); 4] {
    let (x0, y0) = (f32::from(from.x), f32::from(from.y));
    let (x3, y3) = (f32::from(to.x), f32::from(to.y));
    let reach = ((x3 - x0).abs() * 0.5).max(50. * zoom);
    [(x0, y0), (x0 + reach, y0), (x3 - reach, y3), (x3, y3)]
}

fn bezier((p0, p1, p2, p3): ((f32, f32), (f32, f32), (f32, f32), (f32, f32)), t: f32) -> (f32, f32) {
    let u = 1. - t;
    let (a, b, c, d) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
    (
        a * p0.0 + b * p1.0 + c * p2.0 + d * p3.0,
        a * p0.1 + b * p1.1 + c * p2.1 + d * p3.1,
    )
}

/// How far a point is from the wire, sampled along its curve.
fn distance_to_wire(from: Point<Pixels>, to: Point<Pixels>, zoom: f32, at: (f32, f32)) -> f32 {
    let [p0, p1, p2, p3] = wire_curve(from, to, zoom);
    let steps = 32;
    let mut best = f32::MAX;
    let mut previous = p0;
    for i in 1..=steps {
        let next = bezier((p0, p1, p2, p3), i as f32 / steps as f32);
        best = best.min(distance_to_segment(at, previous, next));
        previous = next;
    }
    best
}

fn distance_to_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length == 0. { 0. } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length).clamp(0., 1.) };
    let (x, y) = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - x).powi(2) + (p.1 - y).powi(2)).sqrt()
}

/// A wire's place in its node's order (1 is tried first), near its start.
fn order_badge(from: Point<Pixels>, to: Point<Pixels>, zoom: f32, order: usize, selected: bool) -> AnyElement {
    let [p0, p1, p2, p3] = wire_curve(from, to, zoom);
    let (x, y) = bezier((p0, p1, p2, p3), 0.22);
    let d = 17. * zoom.max(0.75);
    div()
        .absolute()
        .left(px(x - d / 2.))
        .top(px(y - d / 2.))
        .size(px(d))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(if selected { color(theme::TEXT) } else { color(theme::RAISED) })
        .border_1()
        .border_color(color(theme::BORDER_STRONG))
        .font_family(theme::MONO)
        .text_size(px(9.5 * zoom.max(0.8)))
        .text_color(if selected { color(theme::BACKGROUND) } else { color(theme::MUTED) })
        .child(order.to_string())
        .into_any_element()
}

fn paint_grid(bounds: gpui::Bounds<Pixels>, pan: Point<Pixels>, zoom: f32, window: &mut Window) {
    let step = 24. * zoom;
    if step < 9. {
        return;
    }
    let dot = color(theme::BORDER_STRONG).opacity(0.55);
    let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let start_x = f32::from(pan.x).rem_euclid(step);
    let start_y = f32::from(pan.y).rem_euclid(step);
    let mut y = start_y;
    while y < height {
        let mut x = start_x;
        while x < width {
            window.paint_quad(fill(
                gpui::Bounds::new(point(px(left + x), px(top + y)), size(px(1.5), px(1.5))),
                dot,
            ));
            x += step;
        }
        y += step;
    }
}

/// A node in a few words: "Domain + subdomains: 2ip.ru +3".
pub fn node_summary(node: &Node, app: &AstryxApp) -> String {
    match &node.kind {
        NodeKind::Traffic => "Traffic".into(),
        NodeKind::Result { action } => app.route_name(*action),
        NodeKind::Condition { kind, values, negate } => {
            let first = values
                .first()
                .map(|v| if *kind == Match::App { apps::display_name(v) } else { v.clone() })
                .unwrap_or_else(|| "no value yet".into());
            let more = if values.len() > 1 { format!(" +{}", values.len() - 1) } else { String::new() };
            let not = if *negate { "not " } else { "" };
            match &node.name {
                Some(name) => format!("{name} ({}: {not}{first}{more})", kind.label()),
                None => format!("{}: {not}{first}{more}", kind.label()),
            }
        }
    }
}

pub fn node_label(node: &Node) -> SharedString {
    match &node.kind {
        NodeKind::Traffic => "Traffic".into(),
        NodeKind::Condition { kind, .. } => kind.label().into(),
        NodeKind::Result { action } => action.label().into(),
    }
}

pub fn is_traffic(id: &str) -> bool {
    id == TRAFFIC
}
