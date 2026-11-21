//! The main window: sources in the sidebar (everything, servers added by
//! hand, each subscription), the chosen source's servers as cards on the
//! right, and the dialog for adding links and subscriptions.

mod app_picker;
mod block_check;
mod canvas;
mod footer;
mod helper_panel;
mod logs;
mod menu;
mod menus;
mod rename;
mod settings;
mod rules;
mod tools;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, ClickEvent, Context, ElementId, Entity, FocusHandle,
    Focusable, FontWeight, Hsla, KeyBinding, MouseButton, MouseDownEvent, ScrollHandle, SharedString, Task, Transformation,
    Window, actions, div, percentage, prelude::*, px, relative,
};

use crate::log;
use crate::proxy::store::{self, Store, Subscription};
use crate::proxy::{Connection, link, subscription};
use crate::theme::{self, color};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{ButtonKind, Icon, button, caption, icon, icon_button, icon_text_button};
use app_picker::AppIcons;
use block_check::BlockCheck;
use canvas::CanvasView;
use footer::Tunnel;
use menu::ContextMenu;
use rename::Renaming;
use settings::SettingsForm;
use rules::RulesEditor;
use tools::{MyIp, Tool};

actions!(astryx_app, [AddSource, ToggleDevMode, Dismiss, DeleteNode, ReloadAll]);

/// Height of the strip that holds the traffic lights.
pub const TITLEBAR_HEIGHT: f32 = 40.;
const SIDEBAR_WIDTH: f32 = 260.;
const CONTENT_PADDING: f32 = 28.;
const CARD_MIN_WIDTH: f32 = 200.;
const CARD_GAP: f32 = 10.;
/// Subscriptions older than this are updated when the app starts.
const STALE_AFTER_SECS: u64 = 60 * 60;
const SCHEMES: &str = "https · vless · vmess · trojan · ss · hysteria2 · tuic · socks";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-n", AddSource, None),
        KeyBinding::new("cmd-alt-i", ToggleDevMode, None),
        KeyBinding::new("secondary-r", ReloadAll, None),
        KeyBinding::new("escape", Dismiss, Some("Astryx")),
        KeyBinding::new("backspace", DeleteNode, Some("RulesCanvas")),
        KeyBinding::new("delete", DeleteNode, Some("RulesCanvas")),
    ]);
}

#[derive(Clone, PartialEq)]
enum Source {
    All,
    Favorites,
    Manual,
    Subscription(String),
    /// A traffic rule set, open in the editor.
    Rules(String),
    Tool(Tool),
    Settings,
}

pub struct AstryxApp {
    store: Store,
    source: Source,
    updating: HashSet<String>,
    errors: HashMap<String, String>,
    /// Whether the sidebar lists subscriptions whose update failed.
    show_failed: bool,
    /// Server hostnames with no DNS record (placeholders some providers send).
    unavailable_hosts: HashSet<String>,
    show_unavailable: bool,
    collapsed_subscriptions: bool,
    collapsed_rules: bool,
    collapsed_tools: bool,
    my_ip: MyIp,
    block_check: BlockCheck,
    settings_form: SettingsForm,
    menu: Option<ContextMenu>,
    /// What's being renamed in the sidebar, and the field for it.
    renaming: Option<Renaming>,
    rename_input: Entity<TextInput>,
    app_icons: AppIcons,
    canvas: CanvasView,
    adding: bool,
    add_error: Option<String>,
    notice: Option<String>,
    input: Entity<TextInput>,
    focus_handle: FocusHandle,
    tunnel: Tunnel,
    rules_editor: RulesEditor,
    logs_scroll: ScrollHandle,
    logs_seen: u64,
    logs_debug: bool,
    log_poll: Option<Task<()>>,
    #[cfg(target_os = "macos")]
    tray: Option<crate::tray::Tray>,
}

impl AstryxApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("Subscription URL or server links", cx));
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::Changed => {
                if this.add_error.take().is_some() {
                    cx.notify();
                }
            }
            InputEvent::Submit => this.submit_add(window, cx),
            InputEvent::Cancel => this.close_add(window, cx),
            InputEvent::ContextMenu(position) => this.input_menu(input.clone(), *position, cx),
        })
        .detach();

        let rename_input = cx.new(|cx| TextInput::new("Name", cx).dense());
        cx.subscribe_in(&rename_input, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::Submit => this.commit_rename(window, cx),
            InputEvent::Cancel => this.cancel_rename(window, cx),
            InputEvent::ContextMenu(position) => this.input_menu(input.clone(), *position, cx),
            InputEvent::Changed => {}
        })
        .detach();

        let store = Store::load();
        let block_check = BlockCheck::new(window, cx);
        let settings_form = SettingsForm::new(&store.core, window, cx);

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle);
        let rules_editor = RulesEditor::new(window, cx);

        let find_apps = cx.background_executor().spawn(async { crate::apps::installed() });
        cx.spawn(async move |this, cx| {
            let apps = find_apps.await;
            this.update(cx, |this, _| this.rules_editor.apps = apps).ok();
        })
        .detach();

        // Quitting while connected gives the system its proxy settings back.
        cx.on_app_quit(|this, _| {
            let session = this.take_session();
            async move { drop(session) }
        })
        .detach();

        let mut app = AstryxApp {
            store,
            source: Source::All,
            updating: HashSet::new(),
            errors: HashMap::new(),
            show_failed: false,
            unavailable_hosts: HashSet::new(),
            show_unavailable: false,
            collapsed_subscriptions: false,
            collapsed_rules: false,
            collapsed_tools: false,
            my_ip: MyIp::default(),
            block_check,
            settings_form,
            menu: None,
            renaming: None,
            rename_input,
            app_icons: AppIcons::default(),
            canvas: CanvasView::new(cx.focus_handle()),
            adding: false,
            add_error: None,
            notice: None,
            input,
            focus_handle,
            tunnel: Tunnel::new(),
            rules_editor,
            logs_scroll: ScrollHandle::new(),
            logs_seen: 0,
            logs_debug: true,
            log_poll: None,
            #[cfg(target_os = "macos")]
            tray: None,
        };
        #[cfg(target_os = "macos")]
        if let Some((tray, mut commands)) = crate::tray::Tray::new() {
            app.tray = Some(tray);
            cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                while let Some(command) = commands.next().await {
                    if this.update(cx, |this, cx| this.tray_command(command, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        if app.store.dev_mode {
            app.set_dev_mode(true, cx);
        }
        app.watch_system_proxy(cx);
        app.check_helper(cx);
        app.check_hosts(cx);
        let stale: Vec<String> = app
            .store
            .subscriptions
            .iter()
            .filter(|s| s.updated_at.is_none_or(|t| store::now().saturating_sub(t) > STALE_AFTER_SECS))
            .map(|s| s.id.clone())
            .collect();
        for id in stale {
            app.update_subscription(id, cx);
        }
        app
    }

    fn save(&self) {
        if let Err(error) = self.store.save() {
            log::error("store", format!("can't save: {error}"));
        }
    }

    fn has_sources(&self) -> bool {
        !self.store.manual.is_empty() || !self.store.subscriptions.is_empty()
    }

    fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // With nothing added yet, the form is already on screen.
        self.adding = self.has_sources();
        self.add_error = None;
        self.input.update(cx, |input, cx| input.clear(cx));
        window.focus(&self.input.focus_handle(cx));
        cx.notify();
    }

    fn close_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = false;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    fn paste_and_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            self.add_error = Some("The clipboard has no text".into());
            cx.notify();
            return;
        };
        self.input.update(cx, |input, cx| input.set_text(&text, cx));
        self.submit_add(window, cx);
    }

    fn submit_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() {
            self.add_error = Some("Paste a subscription URL or a server link".into());
            cx.notify();
            return;
        }

        let mut urls = Vec::new();
        let mut connections = Vec::new();
        let mut errors = Vec::new();
        for token in link::split_links(&text) {
            if link::is_subscription_url(&token) {
                urls.push(token);
            } else {
                match link::parse_link(&token) {
                    Ok(connection) => connections.push(connection),
                    Err(error) => errors.push(error),
                }
            }
        }
        if urls.is_empty() && connections.is_empty() {
            self.add_error = Some(match errors.into_iter().next() {
                Some(error) => format!("Couldn't read the link: {error}"),
                None => "No links found. They start with https://, vless://, ss://…".into(),
            });
            cx.notify();
            return;
        }

        log::info(
            "app",
            format!(
                "adding {} subscriptions and {} servers ({} links skipped)",
                urls.len(),
                connections.len(),
                errors.len()
            ),
        );
        for error in &errors {
            log::warn("app", format!("skipped a link: {error}"));
        }
        let mut last_subscription = None;
        for url in urls {
            let id = self.store.add_subscription(&url);
            self.update_subscription(id.clone(), cx);
            last_subscription = Some(id);
        }
        if let Some(first) = connections.first()
            && self.store.selected.is_none()
        {
            self.store.selected = Some(first.id.clone());
        }
        let added_links = !connections.is_empty();
        self.store.manual.extend(connections);

        self.source = match last_subscription {
            Some(id) if !added_links => Source::Subscription(id),
            Some(_) => Source::All,
            None => Source::Manual,
        };
        self.notice = match errors.len() {
            0 => None,
            1 => Some(format!("1 link was skipped: {}", errors[0])),
            n => Some(format!("{n} links were skipped. First: {}", errors[0])),
        };
        self.input.update(cx, |input, cx| input.clear(cx));
        self.add_error = None;
        self.save();
        self.close_add(window, cx);
    }

    fn update_subscription(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(url) = self.store.subscription(&id).map(|s| s.url.clone()) else {
            return;
        };
        if !self.updating.insert(id.clone()) {
            return;
        }
        self.errors.remove(&id);
        cx.notify();

        let fetch = cx
            .background_executor()
            .spawn(async move { subscription::fetch(&url) });
        cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |this, cx| {
                this.updating.remove(&id);
                match result {
                    Ok(fetched) => {
                        this.store.apply(&id, fetched);
                        this.check_hosts(cx);
                        if this.store.selected.is_none() {
                            this.store.selected = this
                                .store
                                .subscription(&id)
                                .and_then(|s| s.connections.first())
                                .map(|c| c.id.clone());
                        }
                        this.save();
                    }
                    Err(error) => {
                        this.errors.insert(id, error);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn update_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.store.subscriptions.iter().map(|s| s.id.clone()).collect();
        for id in ids {
            self.update_subscription(id, cx);
        }
    }

    fn remove_subscription(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(s) = self.store.subscription(id) {
            log::info("app", format!("removed subscription “{}”", s.name));
        }
        self.store.remove_subscription(id);
        self.errors.remove(id);
        if self.source == Source::Subscription(id.to_string()) {
            self.source = Source::All;
        }
        self.save();
        cx.notify();
    }

    /// Clicking a card: select it and connect to it.
    fn select_server(&mut self, id: String, cx: &mut Context<Self>) {
        // Clicking the server in use disconnects, like the bar does.
        let in_use = self.tunnel.server.as_ref().is_some_and(|s| s.id == id);
        if in_use && self.tunnel.status != footer::Status::Disconnected {
            self.disconnect(cx);
            return;
        }
        self.store.selected = Some(id);
        self.save();
        if let Some(server) = self.selected_server().cloned() {
            log::debug("app", format!("selected {} ({})", server.name, server.endpoint()));
            self.connect(server, cx);
        }
        cx.notify();
    }

    fn total_servers(&self) -> usize {
        self.store.manual.len()
            + self
                .store
                .subscriptions
                .iter()
                .map(|s| s.connections.len())
                .sum::<usize>()
    }

    /// Every favourite server, from wherever it lives.
    fn favorite_servers(&self) -> Vec<Connection> {
        self.store
            .manual
            .iter()
            .chain(self.store.subscriptions.iter().flat_map(|s| &s.connections))
            .filter(|c| self.is_favorite(&c.id))
            .cloned()
            .collect()
    }

    fn selected_server(&self) -> Option<&Connection> {
        let id = self.store.selected.as_deref()?;
        self.store
            .manual
            .iter()
            .chain(self.store.subscriptions.iter().flat_map(|s| &s.connections))
            .find(|c| c.id == id)
    }

    /// Its last update failed and it has nothing to show.
    fn is_failed(&self, s: &Subscription) -> bool {
        s.connections.is_empty() && self.errors.contains_key(&s.id) && !self.updating.contains(&s.id)
    }
}

impl Render for AstryxApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let available = f32::from(window.viewport_size().width) - SIDEBAR_WIDTH - CONTENT_PADDING * 2.;
        let columns = ((available + CARD_GAP) / (CARD_MIN_WIDTH + CARD_GAP)).floor().clamp(1., 6.) as u16;
        if self.store.dev_mode {
            self.follow_logs();
        }
        #[cfg(target_os = "macos")]
        {
            let state = self.tray_state();
            if let Some(tray) = self.tray.as_mut() {
                tray.update(state);
            }
        }
        div()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &AddSource, window, cx| this.open_add(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleDevMode, _, cx| {
                this.set_dev_mode(!this.store.dev_mode, cx)
            }))
            .on_action(cx.listener(|this, _: &ReloadAll, _, cx| {
                log::info("app", "updating all subscriptions");
                this.update_all(cx);
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if this.menu.is_some() {
                    this.close_menu(cx);
                } else if this.canvas.selected.is_some() || this.canvas.selected_edge.is_some() {
                    this.select_node(None, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteNode, window, cx| {
                if let Some((from, to)) = this.canvas.selected_edge.clone() {
                    this.delete_edge(&from, &to, cx);
                } else if let Some(id) = this.canvas.selected.clone() {
                    this.delete_node(&id, window, cx);
                }
            }))
            .key_context("Astryx")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(color(theme::BACKGROUND))
            .text_color(color(theme::TEXT))
            .text_size(px(13.))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_sidebar(window.is_fullscreen(), cx))
                    .child(self.render_main(columns, cx)),
            )
            .children(self.render_footer(cx))
            .when(self.adding, |root| root.child(self.render_add_dialog(cx)))
            .children(self.render_menu(cx))
    }
}

// Sidebar

impl AstryxApp {
    fn render_sidebar(&self, fullscreen: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let (failed, healthy): (Vec<&Subscription>, Vec<&Subscription>) =
            self.store.subscriptions.iter().partition(|s| {
                self.is_failed(s) && self.source != Source::Subscription(s.id.clone())
            });
        let collapsed = self.collapsed_subscriptions;
        let healthy: Vec<_> = if collapsed {
            Vec::new()
        } else {
            healthy.into_iter().map(|s| self.subscription_item(s, cx)).collect()
        };
        let failed_count = failed.len();
        let failed: Vec<_> = if self.show_failed && !collapsed {
            failed.into_iter().map(|s| self.subscription_item(s, cx)).collect()
        } else {
            Vec::new()
        };
        let has_subscriptions = !self.store.subscriptions.is_empty();

        div()
            .id("sidebar")
            .w(px(SIDEBAR_WIDTH))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(color(theme::SIDEBAR))
            .border_r_1()
            .border_color(color(theme::BORDER))
            // Room for the traffic lights, which full screen hides.
            .child(
                div()
                    .id("sidebar-titlebar")
                    .flex_shrink_0()
                    .h(px(if fullscreen { 14. } else { TITLEBAR_HEIGHT }))
                    .on_click(titlebar_double_click),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pl(px(18.))
                    .pr(px(12.))
                    .pb(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Astryx"),
                            ),
                    )
                    .child(icon_button("add-source", Icon::Plus).on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| this.open_add(window, cx),
                    ))),
            )
            .children(self.render_attention(cx))
            .child(
                div()
                    .id("sources")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(10.))
                    .pb(px(16.))
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            let entries = this.general_menu();
                            this.show_menu(event.position, entries, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(self.nav_item(
                                Source::All,
                                Icon::Grid,
                                "All servers",
                                self.total_servers(),
                                cx,
                            ))
                            .child(self.nav_item(
                                Source::Favorites,
                                Icon::Star,
                                "Favourites",
                                self.favorite_servers().len(),
                                cx,
                            ))
                            .child(self.nav_item(
                                Source::Manual,
                                Icon::Link,
                                "Manual",
                                self.store.manual.len(),
                                cx,
                            )),
                    )
                    .child(
                        section_header(
                            "subscriptions-heading",
                            "SUBSCRIPTIONS",
                            collapsed,
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.collapsed_subscriptions = !this.collapsed_subscriptions;
                                cx.notify();
                            }),
                        )
                        .when(has_subscriptions, |row| {
                            row.child(icon_button("update-all-sidebar", Icon::Refresh).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.update_all(cx)),
                            ))
                        }),
                    )
                    .when(!has_subscriptions && !collapsed, |list| {
                        list.child(
                            div()
                                .px(px(10.))
                                .text_size(px(12.))
                                .text_color(color(theme::SUBTLE))
                                .child("Add your provider's URL with +"),
                        )
                    })
                    .child(div().flex().flex_col().gap(px(6.)).children(healthy))
                    .when(failed_count > 0 && !collapsed, |list| {
                        list.child(self.show_failed_toggle(failed_count, cx))
                            .child(div().flex().flex_col().gap(px(6.)).children(failed))
                    })
                    .child(self.render_rule_sets_sidebar(cx))
                    .child(self.render_tools_sidebar(cx)),
            )
            .child(self.render_settings_button(cx))
    }

    fn nav_item(
        &self,
        source: Source,
        glyph: Icon,
        title: &'static str,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = self.source == source;
        let id = match source {
            Source::All => "nav-all",
            Source::Favorites => "nav-favorites",
            _ => "nav-manual",
        };
        let fg = if selected {
            color(theme::TEXT)
        } else {
            color(theme::TEXT).opacity(0.72)
        };
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(32.))
            .px(px(10.))
            .rounded(px(7.))
            .cursor_pointer()
            .when(selected, |item| item.bg(color(theme::RAISED)))
            .when(!selected, |item| item.hover(|s| s.bg(color(theme::HOVER))))
            .child(icon(glyph, 15.).text_color(if selected {
                color(theme::ACCENT)
            } else {
                color(theme::MUTED)
            }))
            .child(div().flex_1().text_color(fg).child(title))
            .child(
                div()
                    .font_family(theme::MONO)
                    .text_size(px(10.5))
                    .text_color(color(theme::SUBTLE))
                    .child(count.to_string()),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.source = source.clone();
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let entries = this.general_menu();
                    this.show_menu(event.position, entries, cx);
                }),
            )
    }

    /// A subscription as its own small panel: status and name, usage and
    /// expiry, and a usage meter.
    fn subscription_item(&self, s: &Subscription, cx: &mut Context<Self>) -> AnyElement {
        let source = Source::Subscription(s.id.clone());
        let selected = self.source == source;
        let updating = self.updating.contains(&s.id);
        let failed = self.errors.contains_key(&s.id) && !updating;
        let usage = s.usage.as_ref();
        let meter = usage
            .filter(|u| u.total > 0)
            .map(|u| (u.used() as f64 / u.total as f64).min(1.0) as f32);

        let status_icon = if updating {
            spinner(&s.id, 14.).into_any_element()
        } else if failed {
            icon(Icon::Alert, 14.).text_color(color(theme::DANGER)).into_any_element()
        } else {
            icon(Icon::Cloud, 14.)
                .text_color(if selected { color(theme::ACCENT) } else { color(theme::MUTED) })
                .into_any_element()
        };
        let (left, left_color) = if updating {
            ("Updating…".to_string(), color(theme::ACCENT))
        } else if failed {
            ("Update failed".to_string(), color(theme::DANGER))
        } else if let Some(u) = usage.filter(|u| u.total > 0) {
            (format!("{} / {}", format_bytes(u.used()), format_bytes(u.total)), color(theme::MUTED))
        } else if let Some(u) = usage.filter(|u| u.used() > 0) {
            (format!("{} used", format_bytes(u.used())), color(theme::MUTED))
        } else {
            match s.updated_at {
                Some(updated) => (format!("Updated {}", ago(updated)), color(theme::MUTED)),
                None => ("Never updated".to_string(), color(theme::MUTED)),
            }
        };
        let right = usage.and_then(|u| u.expire).map(expiry_short);

        div()
            .id(SharedString::from(format!("subscription-{}", s.id)))
            .flex()
            .flex_col()
            .gap(px(7.))
            .p(px(10.))
            .rounded(px(8.))
            .border_1()
            .cursor_pointer()
            .when(selected, |item| {
                item.bg(color(theme::RAISED))
                    .border_color(color(theme::ACCENT).opacity(0.5))
            })
            .when(!selected, |item| {
                item.bg(color(theme::SURFACE))
                    .border_color(color(theme::BORDER))
                    .hover(|s| s.bg(color(theme::RAISED)).border_color(color(theme::BORDER_STRONG)))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(status_icon)
                    .child(
                        self.rename_field(&Renaming::Subscription(s.id.clone())).unwrap_or_else(|| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(s.name.clone())
                                .into_any_element()
                        }),
                    )
                    .child(
                        div()
                            .font_family(theme::MONO)
                            .text_size(px(10.5))
                            .text_color(color(theme::SUBTLE))
                            .child(s.connections.len().to_string()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .font_family(theme::MONO)
                    .text_size(px(10.5))
                    .child(div().truncate().text_color(left_color).child(left))
                    .when_some(right, |row, right| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_color(color(theme::SUBTLE))
                                .child(right),
                        )
                    }),
            )
            .when_some(meter, |item, fraction| item.child(meter_bar(fraction)))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() == 2
                    && let Source::Subscription(id) = &source
                {
                    this.start_rename(Renaming::Subscription(id.clone()), window, cx);
                    return;
                }
                this.source = source.clone();
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, {
                let subscription = s.clone();
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let entries = this.subscription_menu(&subscription);
                    this.show_menu(event.position, entries, cx);
                })
            })
            .into_any_element()
    }

    fn show_failed_toggle(&self, count: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.show_failed;
        div()
            .id("show-failed")
            .flex()
            .items_center()
            .gap(px(8.))
            .mt(px(6.))
            .mb(px(if open { 6. } else { 0. }))
            .h(px(34.))
            .px(px(10.))
            .rounded(px(8.))
            .bg(color(theme::SURFACE))
            .border_1()
            .border_color(color(theme::BORDER))
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(color(theme::MUTED))
            .hover(|s| {
                s.bg(color(theme::RAISED))
                    .border_color(color(theme::BORDER_STRONG))
                    .text_color(color(theme::TEXT))
            })
            .child(div().flex_1().child(if open { "Hide failed" } else { "Show failed" }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_color(color(theme::DANGER))
                    .child(icon(Icon::Alert, 12.).text_color(color(theme::DANGER)))
                    .child(
                        div()
                            .font_family(theme::MONO)
                            .text_size(px(10.5))
                            .child(count.to_string()),
                    ),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.show_failed = !this.show_failed;
                cx.notify();
            }))
    }
}

// Main pane

impl AstryxApp {
    fn render_main(&self, columns: u16, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .when(matches!(self.source, Source::Rules(_)), |main| {
                main.child(self.render_rules_editor(cx))
            })
            .when_some(
                match self.source {
                    Source::Tool(tool) => Some(tool),
                    _ => None,
                },
                |main, tool| main.child(self.render_tool(tool, cx)),
            )
            .when(self.source == Source::Settings, |main| main.child(self.render_settings(cx)))
            .when(self.has_sources() && !matches!(self.source, Source::Rules(_) | Source::Tool(_) | Source::Settings), |main| {
                main.child(self.render_header(cx))
                    .when_some(self.notice.clone(), |main, notice| {
                        main.child(self.render_notice(notice, cx))
                    })
                    .child(self.render_servers(columns, cx))
            })
            .when(!self.has_sources() && !matches!(self.source, Source::Rules(_) | Source::Tool(_) | Source::Settings), |main| {
                main.child(self.render_welcome(cx))
            })
            .when(self.store.dev_mode, |main| main.child(self.render_logs(cx)))
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut actions: Vec<AnyElement> = Vec::new();
        let mut stats: Vec<AnyElement> = Vec::new();
        let mut meter = None;
        let (title, meta): (String, Option<String>) = match &self.source {
            Source::All => {
                if !self.store.subscriptions.is_empty() {
                    let updating = !self.updating.is_empty();
                    actions.push(
                        icon_text_button(
                            "update-all",
                            Icon::Refresh,
                            if updating { "Updating…" } else { "Update all" },
                            ButtonKind::Secondary,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.update_all(cx)))
                        .into_any_element(),
                    );
                }
                ("All servers".into(), None)
            }
            Source::Favorites => (
                "Favourites".into(),
                Some("Servers you starred, from every source".into()),
            ),
            Source::Manual => {
                actions.push(
                    icon_text_button("add-manual", Icon::Plus, "Add servers", ButtonKind::Secondary)
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_add(window, cx)
                        }))
                        .into_any_element(),
                );
                ("Manual".into(), Some("Servers added from share links".into()))
            }
            Source::Rules(_) | Source::Tool(_) | Source::Settings => return div().into_any_element(),
            Source::Subscription(id) => {
                let Some(s) = self.store.subscription(id) else {
                    return div().into_any_element();
                };
                let updating = self.updating.contains(id);
                let update_id = id.clone();
                let remove_id = id.clone();
                actions.push(
                    icon_text_button(
                        "update-subscription",
                        Icon::Refresh,
                        if updating { "Updating…" } else { "Update" },
                        ButtonKind::Secondary,
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.update_subscription(update_id.clone(), cx)
                    }))
                    .into_any_element(),
                );
                actions.push(
                    icon_text_button("remove-subscription", Icon::Trash, "Remove", ButtonKind::Danger)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.remove_subscription(&remove_id, cx)
                        }))
                        .into_any_element(),
                );

                let usage = s.usage.as_ref();
                let traffic = match usage {
                    Some(u) if u.total > 0 => {
                        format!("{} / {}", format_bytes(u.used()), format_bytes(u.total))
                    }
                    Some(u) if u.used() > 0 => format!("{} · unlimited", format_bytes(u.used())),
                    Some(_) => "unlimited".into(),
                    None => "—".into(),
                };
                let expires = match usage.and_then(|u| u.expire) {
                    Some(expire) => expiry(expire),
                    None if usage.is_some() => "never".into(),
                    None => "—".into(),
                };
                let updated = match s.updated_at {
                    Some(updated) => ago(updated),
                    None => "never".into(),
                };
                stats.push(stat(Icon::Activity, "Traffic", traffic));
                stats.push(stat(Icon::Clock, "Expires", expires));
                stats.push(stat(Icon::History, "Updated", updated));
                meter = usage
                    .filter(|u| u.total > 0)
                    .map(|u| (u.used() as f64 / u.total as f64).min(1.0) as f32);
                (s.name.clone(), Some(host_of(&s.url)))
            }
        };

        div()
            .id("page-header")
            .on_click(titlebar_double_click)
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(18.))
            .px(px(CONTENT_PADDING))
            .pt(px(24.))
            .pb(px(20.))
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(5.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(21.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .when_some(meta, |column, meta| {
                                column.child(
                                    div()
                                        .truncate()
                                        .font_family(theme::MONO)
                                        .text_size(px(11.))
                                        .text_color(color(theme::MUTED))
                                        .child(meta),
                                )
                            }),
                    )
                    .child(div().flex().gap_2().children(actions)),
            )
            .when(!stats.is_empty(), |header| {
                header.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .child(div().grid().grid_cols(3).gap(px(10.)).children(stats))
                        .when_some(meter, |stats, fraction| stats.child(meter_bar(fraction))),
                )
            })
            .into_any_element()
    }

    fn render_notice(&self, notice: String, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .mx(px(CONTENT_PADDING))
            .mt(px(14.))
            .child(banner(notice).child(
                button("dismiss-notice", "Dismiss", ButtonKind::Ghost)
                    .h(px(22.))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.notice = None;
                        cx.notify();
                    })),
            ))
    }

    fn render_servers(&self, columns: u16, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body: Vec<AnyElement> = Vec::new();

        match &self.source {
            Source::All => {
                if !self.store.manual.is_empty() {
                    let content = self.server_grid(&self.store.manual, true, columns, cx);
                    body.push(section(Icon::Link, "Manual", None, content));
                }
                for s in &self.store.subscriptions {
                    if self.is_failed(s) {
                        continue;
                    }
                    let content = if s.connections.is_empty() {
                        empty_state(if self.updating.contains(&s.id) {
                            "Fetching servers…"
                        } else {
                            "No servers in this subscription."
                        })
                    } else {
                        self.server_grid(&s.connections, false, columns, cx)
                    };
                    let id = s.id.clone();
                    let update = icon_button(SharedString::from(format!("update-{}", s.id)), Icon::Refresh)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.update_subscription(id.clone(), cx)
                        }))
                        .into_any_element();
                    body.push(section(Icon::Cloud, &s.name, Some(update), content));
                }
            }
            Source::Favorites => {
                let favorites = self.favorite_servers();
                if favorites.is_empty() {
                    body.push(empty_state("No favourites yet. Hover a server and click its star."));
                } else {
                    body.push(self.server_grid(&favorites, false, columns, cx));
                }
            }
            Source::Manual => {
                if self.store.manual.is_empty() {
                    body.push(empty_state("No manual servers. Press ⌘N and paste share links."));
                } else {
                    body.push(self.server_grid(&self.store.manual, true, columns, cx));
                }
            }
            Source::Rules(_) | Source::Tool(_) | Source::Settings => {}
            Source::Subscription(id) => {
                if let Some(s) = self.store.subscription(id) {
                    if let Some(error) = self.errors.get(id) {
                        body.push(banner(format!("Last update failed: {error}")).into_any_element());
                    }
                    if s.connections.is_empty() {
                        body.push(empty_state(if self.updating.contains(id) {
                            "Fetching servers…"
                        } else if self.errors.contains_key(id) {
                            "No servers yet. Try updating again."
                        } else {
                            "This subscription has no servers."
                        }));
                    } else {
                        body.push(self.server_grid(&s.connections, false, columns, cx));
                    }
                }
            }
        }

        div()
            .id("servers")
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let entries = this.general_menu();
                    this.show_menu(event.position, entries, cx);
                }),
            )
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(CONTENT_PADDING))
            .pt(px(20.))
            .pb(px(CONTENT_PADDING))
            .flex()
            .flex_col()
            .gap(px(28.))
            .children(body)
    }

    /// The servers as a grid; ones whose host doesn't exist go behind a
    /// "Show unavailable" toggle, dimmed.
    fn server_grid(&self, servers: &[Connection], removable: bool, columns: u16, cx: &mut Context<Self>) -> AnyElement {
        let grid = |cards: Vec<AnyElement>| {
            div()
                .grid()
                .grid_cols(columns)
                .gap(px(CARD_GAP))
                .children(cards)
                .into_any_element()
        };
        let (mut available, unavailable): (Vec<&Connection>, Vec<&Connection>) =
            servers.iter().partition(|c| !self.unavailable_hosts.contains(&c.host));
        // Favourites first, the rest in their own order.
        available.sort_by_key(|c| !self.is_favorite(&c.id));
        let cards: Vec<AnyElement> = available
            .into_iter()
            .map(|server| self.server_card(server, removable, cx).into_any_element())
            .collect();
        if unavailable.is_empty() {
            return grid(cards);
        }
        let count = unavailable.len();
        let open = self.show_unavailable;
        let hidden: Vec<AnyElement> = if open {
            unavailable
                .into_iter()
                .map(|server| div().opacity(0.4).child(self.server_card(server, removable, cx)).into_any_element())
                .collect()
        } else {
            Vec::new()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(!cards.is_empty(), |column| column.child(grid(cards)))
            .child(
                div()
                    .id(SharedString::from(format!("unavailable-{}", servers.first().map(|c| c.id.as_str()).unwrap_or_default())))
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
                    .child(caption("NO DNS RECORD: PLACEHOLDERS FROM THE PROVIDER"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.show_unavailable = !this.show_unavailable;
                        cx.notify();
                    })),
            )
            .when(open, |column| column.child(grid(hidden)))
            .into_any_element()
    }

    /// Looks up every server's hostname in the background; the ones with no
    /// DNS record are marked unavailable. If DNS itself isn't answering
    /// (offline), nothing is marked.
    fn check_hosts(&mut self, cx: &mut Context<Self>) {
        use std::net::{IpAddr, ToSocketAddrs};
        let hosts: HashSet<String> = self
            .store
            .manual
            .iter()
            .chain(self.store.subscriptions.iter().flat_map(|s| &s.connections))
            .map(|c| c.host.clone())
            .filter(|h| h.parse::<IpAddr>().is_err())
            .collect();
        let task = cx.background_executor().spawn(async move {
            let resolves = |host: &str| (host, 443).to_socket_addrs().is_ok_and(|mut a| a.next().is_some());
            if !resolves("one.one.one.one") {
                return None;
            }
            Some(hosts.into_iter().filter(|h| !resolves(h)).collect::<HashSet<String>>())
        });
        cx.spawn(async move |this, cx| {
            let Some(unavailable) = task.await else {
                return;
            };
            this.update(cx, |this, cx| {
                if !unavailable.is_empty() {
                    let mut names: Vec<&String> = unavailable.iter().collect();
                    names.sort();
                    log::info(
                        "store",
                        format!(
                            "{} server hosts have no DNS record: {}",
                            names.len(),
                            names.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
                        ),
                    );
                }
                this.unavailable_hosts = unavailable;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn is_favorite(&self, id: &str) -> bool {
        self.store.favorites.iter().any(|f| f == id)
    }

    fn toggle_favorite(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.is_favorite(id) {
            self.store.favorites.retain(|f| f != id);
        } else {
            self.store.favorites.push(id.to_string());
        }
        self.save();
        cx.notify();
    }

    /// The star in a card's corner: shown on hover, and always (green) once
    /// the server is a favourite.
    fn favorite_star(
        &self,
        server: &Connection,
        card_selected: bool,
        secondary: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let favorite = self.is_favorite(&server.id);
        // On the lime (connected) card, green wouldn't show: dark instead.
        let on = if card_selected { color(theme::ON_ACCENT) } else { color(theme::ACCENT) };
        let id = server.id.clone();
        div()
            .id(SharedString::from(format!("star-{}", server.id)))
            .flex()
            .items_center()
            .justify_center()
            .size(px(24.))
            .rounded_full()
            .cursor_pointer()
            .when(!favorite, |star| star.opacity(0.).group_hover("card", |s| s.opacity(1.)))
            .hover(|s| s.bg(color(theme::ACCENT).opacity(0.14)))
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

    fn server_card(
        &self,
        server: &Connection,
        removable: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        // Only the server in use is highlighted: filled once connected,
        // lifted while connecting.
        let in_use = self.tunnel.server.as_ref().is_some_and(|s| s.id == server.id);
        let selected = in_use && self.is_connected();
        let connecting = in_use && self.tunnel.status == footer::Status::Connecting;
        let (flag, name) = split_flag(&server.name);
        let name = display_name(name, server);
        let (fg, secondary) = if selected {
            (color(theme::ON_ACCENT), color(theme::ON_ACCENT).opacity(0.62))
        } else {
            (color(theme::TEXT), color(theme::MUTED))
        };
        let select_id = server.id.clone();
        let remove_id = server.id.clone();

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
            .h(px(108.))
            .flex()
            .flex_col()
            .justify_between()
            .p(px(14.))
            .rounded(px(12.))
            .cursor_pointer()
            .when(selected, |card| card.bg(color(theme::ACCENT)))
            .when(connecting, |card| card.bg(color(theme::HOVER)))
            .when(!selected && !connecting, |card| {
                card.bg(color(theme::SURFACE))
                    .hover(|s| s.bg(color(theme::RAISED)))
            })
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(2.))
                    .child(mark)
                    .child(div().flex_1())
                    .when(removable, |top| {
                        top.child(
                            div()
                                .id(SharedString::from(format!("remove-{}", server.id)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(22.))
                                .rounded_full()
                                .text_color(secondary)
                                .opacity(0.)
                                .group_hover("card", |s| s.opacity(1.))
                                .hover(|s| {
                                    s.bg(color(theme::DANGER).opacity(0.18))
                                        .text_color(color(theme::DANGER))
                                })
                                .child(icon(Icon::X, 13.).text_color(secondary))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.store.remove_manual(&remove_id);
                                    this.save();
                                    cx.notify();
                                })),
                        )
                    })
                    .child(self.favorite_star(server, selected, secondary, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(fg)
                            .child(name),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(secondary)
                            .child(describe(server)),
                    ),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.select_server(select_id.clone(), cx)
            }))
            .on_mouse_down(MouseButton::Right, {
                let server = server.clone();
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let entries = this.server_menu(&server, removable);
                    this.show_menu(event.position, entries, cx);
                })
            })
    }

    /// With nothing added yet, the main pane is the add form itself.
    fn render_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .px(px(40.))
            .child(
                div()
                    .w_full()
                    .max_w(px(500.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Add a source"),
                            )
                            .child(div().text_color(color(theme::MUTED)).child(
                                "Paste the subscription URL from your provider, or links to individual servers. Subscriptions keep themselves up to date.",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(self.input.clone()))
                            .child(
                                icon_text_button("welcome-add", Icon::Plus, "Add", ButtonKind::Primary)
                                    .h(px(38.))
                                    .pr_4()
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.submit_add(window, cx)
                                    })),
                            ),
                    )
                    .when_some(self.add_error.clone(), |form, error| form.child(error_text(error)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                button("welcome-paste", "Paste from clipboard", ButtonKind::Secondary)
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.paste_and_add(window, cx)
                                    })),
                            )
                            .child(caption(SCHEMES).truncate()),
                    ),
            )
    }
}

// Add dialog

impl AstryxApp {
    fn render_add_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                    .w(px(520.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .p(px(20.))
                    .rounded(px(12.))
                    .bg(color(theme::SIDEBAR))
                    .border_1()
                    .border_color(color(theme::BORDER_STRONG))
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Add a source"),
                            )
                            .child(div().text_color(color(theme::MUTED)).child(
                                "A subscription URL stays in sync with your provider. Server links are added as they are; paste several at once to add them all.",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(self.input.clone())
                            .child(match self.add_error.clone() {
                                Some(error) => error_text(error),
                                None => caption(SCHEMES),
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                button("paste-add", "Paste from clipboard", ButtonKind::Ghost)
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.paste_and_add(window, cx)
                                    })),
                            )
                            .child(div().flex_1())
                            .child(button("cancel-add", "Cancel", ButtonKind::Secondary).on_click(
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.close_add(window, cx)
                                }),
                            ))
                            .child(
                                icon_text_button("confirm-add", Icon::Plus, "Add", ButtonKind::Primary)
                                    .pr_4()
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.submit_add(window, cx)
                                    })),
                            ),
                    ),
            )
    }
}

// Pieces

/// Double-clicking the top of the window does what macOS is set to do
/// (zoom by default), as a title bar would.
pub(super) fn titlebar_double_click(event: &ClickEvent, window: &mut Window, _: &mut App) {
    if event.click_count() == 2 {
        window.titlebar_double_click();
    }
}

/// A sidebar heading that folds its section away.
pub(super) fn section_header(
    id: &'static str,
    title: &'static str,
    collapsed: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .pt(px(18.))
        .pb(px(6.))
        .child(
            div()
                .id(id)
                .group("section-header")
                .flex_1()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(24.))
                .pl(px(8.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(
                    icon(if collapsed { Icon::ChevronRight } else { Icon::ChevronDown }, 12.)
                        .text_color(color(theme::SUBTLE))
                        .group_hover("section-header", |s| s.text_color(color(theme::MUTED))),
                )
                .child(caption(title))
                .on_click(toggle),
        )
}

/// A group of cards in "All servers": icon, name and a rule, then the cards.
fn section(glyph: Icon, name: &str, action: Option<AnyElement>, content: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(24.))
                .child(icon(glyph, 14.).text_color(color(theme::MUTED)))
                .child(
                    div()
                        .flex_shrink_0()
                        .max_w(px(360.))
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name.to_string()),
                )
                .child(div().flex_1().h(px(1.)).bg(color(theme::BORDER)))
                .children(action),
        )
        .child(content)
        .into_any_element()
}

fn spinner(key: &str, size: f32) -> impl IntoElement + use<> {
    icon(Icon::Refresh, size)
        .text_color(color(theme::ACCENT))
        .with_animation(
            ElementId::Name(format!("spin-{key}").into()),
            Animation::new(Duration::from_millis(900)).repeat(),
            |svg, t| svg.with_transformation(Transformation::rotate(percentage(t))),
        )
}

/// A small card: what it is, then its value, left-aligned.
fn stat(glyph: Icon, label: &str, value: String) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .min_w_0()
        .px(px(14.))
        .py(px(12.))
        .rounded(px(10.))
        .bg(color(theme::SURFACE))
        .border_1()
        .border_color(color(theme::BORDER))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(color(theme::SUBTLE))
                .child(icon(glyph, 12.))
                .child(caption(label.to_uppercase())),
        )
        .child(
            div()
                .truncate()
                .font_family(theme::MONO)
                .text_size(px(13.))
                .child(value),
        )
        .into_any_element()
}

fn meter_bar(fraction: f32) -> impl IntoElement {
    let fill = if fraction >= 0.9 { theme::DANGER } else { theme::ACCENT };
    div()
        .h(px(2.))
        .w_full()
        .rounded_full()
        .bg(color(theme::BORDER))
        .child(
            div()
                .h_full()
                .rounded_full()
                .w(relative(fraction.max(0.01)))
                .bg(color(fill)),
        )
}

fn banner(text: String) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(color(theme::DANGER).opacity(0.3))
        .bg(color(theme::DANGER).opacity(0.06))
        .text_size(px(12.))
        .text_color(color(theme::DANGER))
        .child(icon(Icon::Alert, 14.).text_color(color(theme::DANGER)))
        .child(div().flex_1().min_w_0().child(text))
}

fn empty_state(text: &str) -> AnyElement {
    div()
        .py(px(32.))
        .flex()
        .justify_center()
        .text_color(color(theme::SUBTLE))
        .child(text.to_string())
        .into_any_element()
}

fn error_text(text: String) -> gpui::Div {
    div()
        .text_size(px(12.))
        .text_color(color(theme::DANGER))
        .child(text)
}

/// A leading flag emoji, with its country code, and the rest of the name.
fn split_flag(name: &str) -> (Option<(String, String)>, &str) {
    let is_indicator = |c: char| ('\u{1F1E6}'..='\u{1F1FF}').contains(&c);
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(a), Some(b)) if is_indicator(a) && is_indicator(b) => {
            let code = [a, b]
                .iter()
                .map(|c| char::from(b'A' + (*c as u32 - 0x1F1E6) as u8))
                .collect();
            let rest = name[a.len_utf8() + b.len_utf8()..].trim_start();
            (Some((format!("{a}{b}"), code)), rest)
        }
        _ => (None, name),
    }
}

fn display_name(name: &str, server: &Connection) -> String {
    if name.is_empty() {
        server.endpoint()
    } else {
        name.to_string()
    }
}

/// "VLESS · Reality · TCP": the protocol, then how it's carried.
fn describe(server: &Connection) -> String {
    use crate::proxy::link::Protocol;
    let protocol = match server.protocol {
        Protocol::Vless => "VLESS",
        Protocol::Vmess => "VMess",
        Protocol::Trojan => "Trojan",
        Protocol::Shadowsocks => "Shadowsocks",
        Protocol::Hysteria2 => "Hysteria 2",
        Protocol::Tuic => "TUIC",
        Protocol::Socks => "SOCKS5",
        Protocol::Http => "HTTP proxy",
        Protocol::Https => "HTTPS proxy",
    };
    let pretty = |value: &str| match value {
        "tls" => "TLS".to_string(),
        "reality" => "Reality".to_string(),
        "tcp" | "raw" => "TCP".to_string(),
        "ws" => "WebSocket".to_string(),
        "grpc" => "gRPC".to_string(),
        "xhttp" => "XHTTP".to_string(),
        "httpupgrade" => "HTTPUpgrade".to_string(),
        "h2" | "http" => "HTTP/2".to_string(),
        "kcp" | "mkcp" => "mKCP".to_string(),
        "quic" => "QUIC".to_string(),
        other => other.to_string(),
    };
    let mut parts = vec![protocol.to_string()];
    // A Shadowsocks cipher is too long and technical for the card.
    if server.protocol != Protocol::Shadowsocks {
        parts.extend(server.security.as_deref().map(pretty));
    }
    parts.extend(server.transport.as_deref().map(pretty));
    parts.join(" · ")
}

fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| {
            let host = u.host_str()?;
            Some(match u.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            })
        })
        .unwrap_or_else(|| url.to_string())
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    match unit {
        0 => format!("{bytes} B"),
        _ if value >= 100. => format!("{value:.0} {}", UNITS[unit]),
        _ => format!("{value:.1} {}", UNITS[unit]),
    }
}

fn ago(timestamp: u64) -> String {
    let seconds = store::now().saturating_sub(timestamp);
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86400 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86400),
    }
}

fn days_left(timestamp: u64) -> Option<u64> {
    timestamp.checked_sub(store::now()).filter(|s| *s > 0).map(|s| s / 86400)
}

fn expiry(timestamp: u64) -> String {
    match days_left(timestamp) {
        None => "expired".into(),
        Some(0) => "today".into(),
        Some(1) => "tomorrow".into(),
        Some(days) => format!("in {days} days"),
    }
}

fn expiry_short(timestamp: u64) -> String {
    match days_left(timestamp) {
        None => "expired".into(),
        Some(days) => format!("{days}d left"),
    }
}
