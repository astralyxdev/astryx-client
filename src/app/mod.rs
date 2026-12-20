//! The main window: sources in the sidebar (everything, servers added by
//! hand, each subscription), the chosen source’s servers on the
//! right, and the dialog for adding links and subscriptions.

use gpui_kit::controls::spinner;

mod add_dialog;
mod admin;
mod app_picker;
mod block_check;
mod canvas;
mod footer;
mod helper_panel;
mod library;
mod logs;
mod manual;
mod menu;
mod launch;
mod layout;
mod welcome;
mod hosts;
mod menus;
mod rename;
mod settings;
mod rules;
mod rule_server;
mod tools;

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle,
    Focusable, FontWeight, KeyBinding, MouseButton, MouseDownEvent, ScrollHandle, SharedString, Task,
    Window, actions, div, prelude::*, px, relative,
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
use settings::{LoginStatus, SettingsForm};
use rules::RulesEditor;
use tools::{MyIp, Tool};

actions!(astryx_app, [AddSource, CreateServer, NextField, PreviousField, ToggleDevMode, Dismiss, DeleteNode, ReloadAll, FindServer]);

/// Height of the strip that holds the traffic lights.
/// Room at the top for macOS' traffic lights (Windows has its own title bar).
pub const TITLEBAR_HEIGHT: f32 = if cfg!(target_os = "macos") { 40. } else { 10. };
const SIDEBAR_WIDTH: f32 = 240.;
const CONTENT_PADDING: f32 = 24.;
const CARD_MIN_WIDTH: f32 = 200.;
const CARD_GAP: f32 = 12.;
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-n", AddSource, None),
        KeyBinding::new("secondary-shift-n", CreateServer, None),
        KeyBinding::new("tab", NextField, Some("ServerSetup")),
        KeyBinding::new("shift-tab", PreviousField, Some("ServerSetup")),
        KeyBinding::new("cmd-alt-i", ToggleDevMode, None),
        KeyBinding::new("secondary-r", ReloadAll, None),
        KeyBinding::new("secondary-f", FindServer, Some("Astryx")),
        KeyBinding::new("escape", Dismiss, Some("Astryx")),
        KeyBinding::new("backspace", DeleteNode, Some("RulesCanvas")),
        KeyBinding::new("delete", DeleteNode, Some("RulesCanvas")),
    ]);
}

#[derive(Clone, PartialEq)]
enum Source {
    Welcome,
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
    writer: Option<store::Writer>,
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
    admin: admin::ServerAdmin,
    settings_form: SettingsForm,
    login_status: LoginStatus,
    menu: Option<ContextMenu>,
    /// What's being renamed in the sidebar, and the field for it.
    renaming: Option<Renaming>,
    home_scroll: ScrollHandle,
    server_search: Entity<TextInput>,
    // Save successful refreshes together, even if the last provider fails.
    refresh_dirty: bool,
    host_checks: hosts::HostChecks,
    /// The helper prompt was answered with "Not now" (this launch).
    helper_prompt_dismissed: bool,
    /// The name under the pointer and since when (it slides if it's long).
    name_hover: Option<(SharedString, std::time::Instant)>,
    rename_input: Entity<TextInput>,
    app_icons: AppIcons,
    canvas: CanvasView,
    adding: bool,
    details: manual::Details,
    add_error: Option<String>,
    /// What the add dialog's text would add.
    add_preview: add_dialog::Preview,
    notice: Option<String>,
    input: Entity<TextInput>,
    focus_handle: FocusHandle,
    tunnel: Tunnel,
    rules_editor: RulesEditor,
    logs_scroll: ScrollHandle,
    logs_seen: u64,
    logs_debug: bool,
    log_poll: Option<Task<()>>,
    #[cfg(any(target_os = "macos", windows))]
    tray: Option<crate::tray::Tray>,
}

impl AstryxApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("Subscription URL, server links or config", cx).preserve_lines());
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::Changed => {
                if this.add_error.take().is_some() {
                    cx.notify();
                }
                this.refresh_add_preview(cx);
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

        let server_search = cx.new(|cx| TextInput::new("Search by name, host or protocol", cx).search());
        cx.subscribe_in(&server_search, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::Changed => cx.notify(),
            InputEvent::Submit => window.focus(&this.focus_handle),
            InputEvent::Cancel => {
                input.update(cx, |input, cx| input.clear(cx));
                window.focus(&this.focus_handle);
            }
            InputEvent::ContextMenu(position) => this.input_menu(input.clone(), *position, cx),
        })
        .detach();

        let store = Store::load();
        theme::set_accent(store.appearance.accent.rgb());
        crate::platform::remember_window(window);
        crate::platform::apply_app_icon(store.appearance.icon);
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
            if this.refresh_dirty {
                this.save();
                this.refresh_dirty = false;
            }
            // Flush pending saves before the process exits.
            drop(this.writer.take());
            let session = this.take_session();
            async move { drop(session) }
        })
        .detach();

        let mut app = AstryxApp {
            store,
            writer: store::Writer::start()
                .inspect_err(|e| log::warn("store", format!("using synchronous saves: {e}")))
                .ok(),
            source: Source::Welcome,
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
            admin: admin::ServerAdmin::new(window, cx),
            settings_form,
            login_status: LoginStatus::Checking,
            menu: None,
            renaming: None,
            home_scroll: ScrollHandle::new(),
            server_search,
            refresh_dirty: false,
            host_checks: hosts::HostChecks::default(),
            helper_prompt_dismissed: false,
            name_hover: None,
            rename_input,
            app_icons: AppIcons::default(),
            canvas: CanvasView::new(cx.focus_handle()),
            adding: false,
            details: manual::Details::new(window, cx),
            add_error: None,
            add_preview: add_dialog::Preview::default(),
            notice: None,
            input,
            focus_handle,
            tunnel: Tunnel::new(),
            rules_editor,
            logs_scroll: ScrollHandle::new(),
            logs_seen: 0,
            logs_debug: true,
            log_poll: None,
            #[cfg(any(target_os = "macos", windows))]
            tray: None,
        };
        #[cfg(any(target_os = "macos", windows))]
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
        app.update_login(crate::startup::Request::Launch(app.store.open_at_login), cx);
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.source == Source::Settings {
                this.refresh_login(cx);
            }
        })
        .detach();
        app.watch_system_proxy(cx);
        app.check_helper(cx);
        // Render saved profiles immediately. The last refresh schedules DNS once.
        app.update_all(cx);
        if app.updating.is_empty() {
            app.check_hosts(cx);
        }
        app
    }

    fn save(&self) {
        if self.writer.as_ref().is_some_and(|writer| writer.queue(&self.store)) {
            return;
        }
        if let Err(error) = self.store.save() {
            log::error("store", format!("can't save: {error}"));
        }
    }

    fn has_sources(&self) -> bool {
        !self.store.manual.is_empty() || !self.store.subscriptions.is_empty()
    }

    fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.adding {
            self.set_entry_mode(false, window, cx);
            return;
        }
        self.adding = true;
        self.add_error = None;
        self.input.update(cx, |input, cx| input.clear(cx));
        self.add_preview = add_dialog::Preview::default();
        window.focus(&self.input.focus_handle(cx));
        cx.notify();
    }

    fn close_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.adding {
            self.details.clear(cx);
            self.input.update(cx, |f, cx| f.clear(cx));
            self.add_preview = add_dialog::Preview::default();
        }
        self.adding = false;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    /// The clipboard into the add field, to check the preview first.
    fn paste_into_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            self.add_error = Some("The clipboard has no text".into());
            cx.notify();
            return;
        };
        self.input.update(cx, |input, cx| input.set_text(text.trim(), cx));
        self.refresh_add_preview(cx);
        window.focus(&self.input.focus_handle(cx));
    }

    fn submit_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.details.active {
            match self.details.connection(cx) {
                Ok(server) => self.add_sources(vec![], vec![server], vec![], window, cx),
                Err(message) => {
                    self.add_error = Some(message);
                    cx.notify();
                }
            }
            return;
        }
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() {
            self.add_error = Some("Paste a subscription URL or a server link".into());
            cx.notify();
            return;
        }

        let (urls, connections, errors) = read_sources(&text, "WireGuard");
        self.add_sources(urls, connections, errors, window, cx);
    }

    /// "Import file…": WireGuard / AmneziaWG `.conf` files, or text files
    /// of links and `vpn://` keys.
    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update_in(cx, |this, window, cx| this.import_files(paths, window, cx)).ok();
            }
        })
        .detach();
    }

    fn import_files(&mut self, paths: Vec<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let (mut urls, mut connections, mut errors) = (Vec::new(), Vec::new(), Vec::new());
        for path in &paths {
            let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::read(path) {
                Ok(bytes) if bytes.len() <= 4 * 1024 * 1024 => {
                    let text = String::from_utf8_lossy(&bytes);
                    let (u, c, e) = read_sources(&text, &name);
                    if u.is_empty() && c.is_empty() && e.is_empty() {
                        errors.push(format!("{name}: nothing Astryx can read"));
                    }
                    urls.extend(u);
                    connections.extend(c);
                    errors.extend(e.into_iter().map(|e| format!("{name}: {e}")));
                }
                Ok(_) => errors.push(format!("{name}: too large for a config")),
                Err(e) => errors.push(format!("{name}: {e}")),
            }
        }
        log::info("app", format!("imported {} files", paths.len()));
        if urls.is_empty() && connections.is_empty() && !self.adding {
            // Show why in the add dialog.
            self.open_add(window, cx);
        }
        self.add_sources(urls, connections, errors, window, cx);
    }

    fn add_sources(
        &mut self,
        urls: Vec<String>,
        connections: Vec<Connection>,
        errors: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let added_links = !connections.is_empty();
        let duplicates = self.store.add_manual(connections);
        if added_links && self.updating.is_empty() {
            self.check_hosts(cx);
        }
        self.server_search.update(cx, |input, cx| input.clear(cx));

        self.source = match last_subscription {
            Some(id) if !added_links => Source::Subscription(id),
            Some(_) => Source::All,
            None => Source::Manual,
        };
        self.notice = match errors.len() {
            0 if duplicates == 1 => Some("One server was already in Manual.".into()),
            0 if duplicates > 1 => Some(format!("{duplicates} servers were already in Manual.")),
            0 => None,
            1 => Some(format!("1 link was skipped: {}", errors[0])),
            n => Some(format!("{n} links were skipped. First: {}", errors[0])),
        };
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
                // The subscription may have been removed while the request ran.
                if !this.updating.remove(&id) {
                    return;
                }
                match result {
                    Ok(fetched) => {
                        this.edit_servers(|store| store.apply(&id, fetched), cx);
                        this.refresh_dirty = true;
                    }
                    Err(error) => {
                        this.errors.insert(id, error);
                    }
                }
                if this.updating.is_empty() {
                    if std::mem::take(&mut this.refresh_dirty) {
                        this.save();
                    }
                    this.check_hosts(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn update_all(&mut self, cx: &mut Context<Self>) {
        if !self.updating.is_empty() {
            return;
        }
        let ids: Vec<String> = self.store.subscriptions.iter().map(|s| s.id.clone()).collect();
        for id in ids {
            self.update_subscription(id, cx);
        }
    }

    fn remove_subscription(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(s) = self.store.subscription(id) {
            log::info("app", format!("removed subscription “{}”", s.name));
        }
        self.edit_servers(|store| store.remove_subscription(id), cx);
        self.errors.remove(id);
        if self.updating.remove(id) && self.updating.is_empty() {
            self.refresh_dirty = false;
            self.check_hosts(cx);
        }
        if self.source == Source::Subscription(id.to_string()) {
            self.source = Source::All;
        }
        self.save();
        cx.notify();
    }

    /// Use the selected row or card as a connection toggle.
    fn select_server(&mut self, id: String, cx: &mut Context<Self>) {
        // The current server offers Cancel or Disconnect.
        let in_use = self.tunnel.server.as_ref().is_some_and(|s| s.id == id);
        if in_use && self.tunnel.status != footer::Status::Disconnected {
            self.disconnect(cx);
            return;
        }
        self.connect_saved(id, cx);
    }

    fn connect_saved(&mut self, id: String, cx: &mut Context<Self>) {
        let saved = self.store.servers().find(|s| s.id == id).cloned();
        if let Some(server) = saved {
            self.store.selected = Some(id);
            self.save();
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
    fn favorite_servers(&self) -> impl Iterator<Item = &Connection> {
        self.store.servers().filter(|c| self.is_favorite(&c.id))
    }

    fn selected_server(&self) -> Option<&Connection> {
        let id = self.store.selected.as_deref()?;
        self.store.servers().find(|c| c.id == id)
    }

    /// A DNS failure isn't evidence that a running connection has stopped.
    fn available(&self, server: &Connection) -> bool {
        server.is_group()
            || !self.unavailable_hosts.contains(&server.host)
            || (self.tunnel.status != footer::Status::Disconnected
                && self.tunnel.server.as_ref().is_some_and(|s| s.id == server.id))
    }

    /// Its last update failed and it has nothing to show.
    fn is_failed(&self, s: &Subscription) -> bool {
        s.connections.is_empty() && self.errors.contains_key(&s.id) && !self.updating.contains(&s.id)
    }
}

impl Render for AstryxApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let sidebar = if width < 860. { 216. } else { SIDEBAR_WIDTH };
        let available = width - sidebar - CONTENT_PADDING * 2.;
        let columns = ((available + CARD_GAP) / (CARD_MIN_WIDTH + CARD_GAP)).floor().clamp(1., 6.) as u16;
        if self.store.dev_mode {
            self.follow_logs();
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            let state = self.tray_state();
            if let Some(tray) = self.tray.as_mut() {
                tray.update(state);
            }
        }
        div()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &AddSource, window, cx| this.open_add(window, cx)))
            .on_action(cx.listener(|this, _: &CreateServer, window, cx| this.open_admin(window, cx)))
            // Configs dropped anywhere on the window are imported.
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                this.import_files(paths.paths().to_vec(), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleDevMode, _, cx| {
                this.set_dev_mode(!this.store.dev_mode, cx)
            }))
            .on_action(cx.listener(|this, _: &FindServer, window, cx| {
                if (this.has_sources() || !matches!(this.source, Source::All | Source::Welcome)) && !this.adding && this.renaming.is_none()
                    && matches!(this.source, Source::Welcome | Source::All | Source::Manual | Source::Favorites | Source::Subscription(_))
                {
                    if this.source == Source::Welcome {
                        this.source = Source::All;
                        cx.notify();
                    }
                    window.focus(&this.server_search.focus_handle(cx));
                    this.server_search.update(cx, |input, cx| input.select_everything(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ReloadAll, _, cx| {
                log::info("app", "updating all subscriptions");
                this.update_all(cx);
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if this.menu.is_some() {
                    this.close_menu(cx);
                } else if this.rules_editor.server_picker.is_some() {
                    this.close_rule_picker(window, cx);
                } else if this.adding {
                    this.close_add(window, cx);
                } else if this.source == Source::Tool(Tool::Admin) {
                    this.back_from_admin(window, cx);
                } else if matches!(this.source, Source::Rules(_))
                    && (this.canvas.selected.is_some() || this.canvas.selected_edge.is_some()) {
                    this.select_node(None, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteNode, window, cx| {
                if this.rules_editor.server_picker.is_some() {
                    return;
                }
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
                    .child(self.render_sidebar(sidebar, window.is_fullscreen(), cx))
                    .child(self.render_main(columns, f32::from(window.viewport_size().height), cx)),
            )
            .children(self.render_footer(cx))
            .when(self.adding, |root| root.child(self.render_add_dialog(f32::from(window.viewport_size().height) < 585., cx)))
            .children(self.render_rule_picker(cx))
            .children(self.render_menu(cx))
            .children(self.render_helper_prompt(cx))
    }
}

// Sidebar

impl AstryxApp {
    fn render_sidebar(&self, width: f32, fullscreen: bool, cx: &mut Context<Self>) -> impl IntoElement {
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
            .w(px(width))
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
                    .flex_shrink_0()
                    .gap(px(8.))
                    .pl(px(18.))
                    .pr(px(14.))
                    .pb(px(16.))
                    .child(div().id("welcome-logo").flex_1().min_w_0().flex().items_center()
                        .gap(px(8.)).h(px(32.)).rounded(px(7.)).cursor_pointer()
                        .hover(|s| s.text_color(color(theme::accent())))
                        .child(icon(Icon::ShieldBolt, 22.).text_color(color(theme::accent())))
                        .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child("Astryx"))
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_welcome(window, cx))))
                    .child(icon_text_button("add-source", Icon::Plus, "Add", ButtonKind::Secondary)
                        .h(px(28.))
                        .px(px(9.))
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_add(window, cx)))),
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
                                self.store.favorites.len(),
                                cx,
                            ))
                            .child(self.nav_item(
                                Source::Manual,
                                Icon::Link,
                                "Manual",
                                self.store.manual.len(),
                                cx,
                            ))
                            .child(self.manage_server_row(cx)),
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
                        list.child(layout::sidebar_row("import-subscription", Icon::Plus, false)
                            .text_color(color(theme::MUTED))
                            .child("Import subscription")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_add(window, cx))))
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
        layout::sidebar_row(id, glyph, selected)
            .child(div().flex_1().child(title))
            .when(count > 0, |row| row.child(caption(count.to_string())))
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
            spinner(&s.id, 16.).into_any_element()
        } else if failed {
            icon(Icon::Alert, 16.).text_color(color(theme::DANGER)).into_any_element()
        } else {
            icon(Icon::Cloud, 16.)
                .text_color(if selected { color(theme::accent()) } else { color(theme::MUTED) })
                .into_any_element()
        };
        let (left, left_color) = if updating {
            ("Updating…".to_string(), color(theme::accent()))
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
            .flex_shrink_0()
            .h(px(if meter.is_some() { 74. } else { 62. }))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(7.))
            .px(px(9.))
            .on_hover(self.name_hover_listener(format!("sub-{}", s.id), cx))
            .rounded(px(8.))
            .border_1()
            .cursor_pointer()
            .when(selected, |item| {
                item.bg(color(theme::RAISED))
                    .border_color(color(theme::accent()).opacity(0.5))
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
                    .gap(px(10.))
                    .child(status_icon)
                    .child(
                        self.rename_field(&Renaming::Subscription(s.id.clone())).unwrap_or_else(|| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .font_weight(FontWeight::MEDIUM)
                                .child(self.sliding_name(format!("sub-{}", s.id), s.name.clone()))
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
    fn render_main(&self, columns: u16, height: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let main = div().flex_1().min_w_0().h_full().flex().flex_col();
        let main = match self.source {
            Source::Rules(_) => main.child(self.render_rules_editor(cx)),
            Source::Tool(tool) => main.child(self.render_tool(tool, cx)),
            Source::Settings => main.child(self.render_settings(cx)),
            Source::Welcome | Source::All if !self.has_sources() => main.child(self.render_welcome(height, cx)),
            Source::Welcome => main.child(self.render_servers(columns, cx)),
            _ => main.child(self.render_header(cx))
                .when_some(self.notice.clone(), |main, notice| {
                    main.child(self.render_notice(notice, cx))
                })
                .child(self.render_servers(columns, cx)),
        };
        main.when(self.store.dev_mode, |main| main.child(self.render_logs(cx)))
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut actions: Vec<AnyElement> = Vec::new();
        let mut stats: Vec<AnyElement> = Vec::new();
        let mut meter = None;
        let (title, meta): (String, String) = match &self.source {
            Source::All => {
                let total = self.total_servers();
                let mut summary = format!("{total} {}", if total == 1 { "server" } else { "servers" });
                if !self.updating.is_empty() {
                    summary.push_str(&format!(" · {} updating", self.updating.len()));
                }
                if !self.errors.is_empty() {
                    summary.push_str(&format!(" · {} failed", self.errors.len()));
                }
                actions.push(self.library_actions(cx).into_any_element());
                ("All servers".into(), summary)
            }
            Source::Favorites => (
                "Favourites".into(),
                "Starred servers from every source".into(),
            ),
            Source::Manual => {
                actions.push(self.library_actions(cx).into_any_element());
                ("Manual".into(), "Imported and self-hosted servers".into())
            }
            Source::Welcome | Source::Rules(_) | Source::Tool(_) | Source::Settings => return div().into_any_element(),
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
                    .when(updating, |b| b.opacity(0.6).cursor_default())
                    .when(!updating, |b| b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.update_subscription(update_id.clone(), cx)
                    })))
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
                (s.name.clone(), host_of(&s.url))
            }
        };

        layout::header(title, meta, div().flex().items_center().gap(px(8.)).children(actions))
            .child(self.library_controls(cx))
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
        let query = self.server_search.read(cx).text().trim().to_lowercase();
        let matches = |server: &&Connection| matches_server(server, &query);

        match &self.source {
            Source::Welcome | Source::All | Source::Subscription(_) => {
                let all = matches!(self.source, Source::Welcome | Source::All);
                if all {
                    let manual: Vec<_> = self.store.manual.iter().filter(matches).collect();
                    if !manual.is_empty() {
                        body.push(section(Icon::Link, "Manual", None, self.server_collection(manual, true, columns, cx)));
                    }
                }
                for s in &self.store.subscriptions {
                    if let Source::Subscription(id) = &self.source
                        && id != &s.id
                    {
                        continue;
                    }
                    let servers: Vec<_> = s.connections.iter().filter(matches).collect();
                    if servers.is_empty() && !query.is_empty() {
                        continue;
                    }
                    let updating = self.updating.contains(&s.id);
                    let mut content = div().flex().flex_col().gap(px(12.));
                    if let Some(error) = self.errors.get(&s.id) {
                        let message = if servers.is_empty() {
                            "Update failed. No saved servers."
                        } else {
                            "Update failed. Showing saved servers."
                        };
                        let id = s.id.clone();
                        let warning = if all { message.to_string() } else { format!("{message} {error}") };
                        content = content.child(banner(warning).child(
                            button(SharedString::from(format!("retry-{id}")), "Retry", ButtonKind::Ghost)
                                .h(px(24.))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.update_subscription(id.clone(), cx)
                                })),
                        ));
                    } else if servers.is_empty() {
                        content = content.child(empty_state(if updating {
                            "Fetching servers…"
                        } else {
                            "No servers in this subscription."
                        }));
                    }
                    if !servers.is_empty() {
                        content = content.child(self.server_collection(servers, false, columns, cx));
                    }
                    let content = content.into_any_element();
                    if all {
                        let id = s.id.clone();
                        let action = if updating {
                            Some(spinner(&format!("section-{id}"), 14.).into_any_element())
                        } else if self.errors.contains_key(&id) {
                            None
                        } else {
                            Some(icon_button(SharedString::from(format!("update-{id}")), Icon::Refresh)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.update_subscription(id.clone(), cx)
                                }))
                                .into_any_element())
                        };
                        body.push(section(Icon::Cloud, &s.name, action, content));
                    } else {
                        body.push(content);
                    }
                }
            }
            Source::Favorites | Source::Manual => {
                let manual = self.source == Source::Manual;
                let servers: Vec<_> = if manual {
                    self.store.manual.iter().filter(matches).collect()
                } else {
                    self.favorite_servers().filter(matches).collect()
                };
                if !servers.is_empty() {
                    body.push(self.server_collection(servers, manual, columns, cx));
                } else if query.is_empty() {
                    body.push(if manual {
                        library_hint(Icon::Link, "No manual servers", "Import a link or set up your own Linux VPS.")
                            .into_any_element()
                    } else {
                        library_hint(Icon::Star, "No favourites yet", "Click the star on a server to keep it here.")
                            .child(button("browse-servers", "Browse all servers", ButtonKind::Secondary)
                                .mt(px(8.))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.source = Source::All;
                                    cx.notify();
                                })))
                            .into_any_element()
                    });
                }
            }
            Source::Rules(_) | Source::Tool(_) | Source::Settings => {}
        }
        if body.is_empty() && !query.is_empty() {
            body.push(library_hint(Icon::Search, "No matching servers", "Try another name, host or protocol.")
                .child(button("reset-filter", "Clear search", ButtonKind::Secondary)
                    .mt(px(8.))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.server_search.update(cx, |input, cx| input.clear(cx));
                        window.focus(&this.server_search.focus_handle(cx));
                    })))
                .into_any_element());
        }

        let home = self.source == Source::Welcome;
        layout::scroll_body(if home { "home-servers" } else { "servers" })
            .when(home, |s| s.track_scroll(&self.home_scroll))
            .min_w_0()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let entries = this.general_menu();
                    this.show_menu(event.position, entries, cx);
                }),
            )
            .flex()
            .flex_col()
            .gap(px(20.))
            .when(home, |s| s.child(self.welcome_library(columns >= 3, cx)))
            .children(body)
    }

    /// Remembers which name the pointer is over (for `sliding_name`).
    pub(super) fn name_hover_listener(
        &self,
        key: String,
        cx: &mut Context<Self>,
    ) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let key = SharedString::from(key);
        cx.listener(move |this, hovered: &bool, _, cx| {
            if *hovered {
                this.name_hover = Some((key.clone(), std::time::Instant::now()));
                cx.notify();
            } else if this.name_hover.as_ref().is_some_and(|(k, _)| *k == key) {
                this.name_hover = None;
                cx.notify();
            }
        })
    }

    /// A name that slides to show its end while its row is hovered.
    pub(super) fn sliding_name(&self, key: String, text: impl Into<SharedString>) -> AnyElement {
        let key = SharedString::from(key);
        let since = self.name_hover.as_ref().filter(|(k, _)| *k == key).map(|(_, t)| *t);
        crate::ui::marquee::marquee(key, text, since)
    }

    fn is_favorite(&self, id: &str) -> bool {
        self.store.favorites.contains(id)
    }

    fn toggle_favorite(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.store.favorites.remove(id) {
            self.store.favorites.insert(id.to_string());
        }
        self.save();
        cx.notify();
    }
}

// Pieces

/// Subscription URLs, servers and errors in pasted or imported text: share
/// links, Amnezia `vpn://` keys, or a whole WireGuard `.conf` (named
/// `conf_name`).
fn read_sources(text: &str, conf_name: &str) -> (Vec<String>, Vec<Connection>, Vec<String>) {
    use crate::proxy::wireguard;
    let (mut urls, mut connections, mut errors) = (Vec::new(), Vec::new(), Vec::new());
    let add_config = |config: wireguard::Config, connections: &mut Vec<Connection>, errors: &mut Vec<String>| {
        match link::parse_link(&config.to_link()) {
            Ok(c) => connections.push(c),
            Err(e) => errors.push(e),
        }
    };
    if wireguard::looks_like_conf(text) {
        match wireguard::Config::from_conf(text, conf_name) {
            Ok(config) => add_config(config, &mut connections, &mut errors),
            Err(e) => errors.push(e),
        }
        return (urls, connections, errors);
    }
    if text.trim_start().starts_with(['{', '[']) {
        let clients = crate::proxy::xray::connections(text).unwrap_or_default();
        if clients.is_empty() {
            errors.push("No supported Xray client outbounds found.".into());
        }
        return (urls, clients, errors);
    }
    for token in link::split_links(text) {
        if token.starts_with("vpn://") {
            match wireguard::from_amnezia_export(&token) {
                Ok(configs) => configs.into_iter().for_each(|c| add_config(c, &mut connections, &mut errors)),
                Err(e) => errors.push(e),
            }
        } else if link::is_subscription_url(&token) {
            urls.push(token);
        } else {
            match link::parse_link(&token) {
                Ok(connection) => connections.push(connection),
                Err(error) => errors.push(error),
            }
        }
    }
    (urls, connections, errors)
}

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
        .pt(px(16.))
        .pb(px(4.))
        .child(
            div()
                .id(id)
                .group("section-header")
                .flex_1()
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(26.))
                .pl(px(10.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(
                    icon(if collapsed { Icon::ChevronRight } else { Icon::ChevronDown }, 16.)
                        .text_color(color(theme::SUBTLE))
                        .group_hover("section-header", |s| s.text_color(color(theme::MUTED))),
                )
                .child(caption(title).font_weight(FontWeight::MEDIUM))
                .on_click(toggle),
        )
}

/// A group of cards in "All servers": icon, name and a rule, then the cards.
fn section(glyph: Icon, name: &str, action: Option<AnyElement>, content: AnyElement) -> AnyElement {
    div().flex_shrink_0()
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


/// Compact usage details share a baseline under search.
fn stat(glyph: Icon, label: &str, value: String) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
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
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .child(value),
        )
        .into_any_element()
}

fn meter_bar(fraction: f32) -> impl IntoElement {
    let fill = if fraction >= 0.9 { theme::DANGER } else { theme::accent() };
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

fn library_hint(glyph: Icon, title: &'static str, text: &'static str) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .py(px(36.))
        .child(icon(glyph, 24.).text_color(color(theme::accent())))
        .child(div().mt(px(6.)).text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(layout::hint(text).text_center())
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

/// The query is normalised once per render. Never search credentials or raw links.
fn matches_server(server: &Connection, query: &str) -> bool {
    query.is_empty()
        || server.name.to_lowercase().contains(query)
        || server.host.to_lowercase().contains(query)
        || server.protocol.label().to_ascii_lowercase().contains(query)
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
        Protocol::WireGuard => "WireGuard",
        Protocol::AmneziaWg => "AmneziaWG",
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
    if server.is_group() {
        let count = server.members.len();
        let noun = if count == 1 { "server" } else { "servers" };
        let strategy = server.xray.as_ref()
            .and_then(|profile| profile.balancer.as_ref())
            .map(|b| b.strategy.kind.label())
            .unwrap_or("Lowest latency");
        return format!("Auto · {count} {noun} · {strategy}");
    }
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
        Some(0) => "today".into(),
        Some(days) => format!("{days}d left"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_preview_keeps_config_lines_and_comments() {
        let config = "[Interface]\nPrivateKey = cHJpdmF0ZWtleXByaXZhdGVrZXlwcml2YXRla2V5MDA=\nAddress = 10.8.1.2/32\n[Peer]\nPublicKey = cHJpdmF0ZWtleXByaXZhdGVrZXlwcml2YXRla2V5MDA=\nEndpoint = 192.0.2.1:51820\n";
        let preview = add_dialog::Preview::of(config);
        assert!(preview.errors.is_empty());
        assert_eq!(preview.servers[0].endpoint(), "192.0.2.1:51820");
        let preview = add_dialog::Preview::of("# imported links\nsocks://192.0.2.1:1080\nsocks://192.0.2.2:1080");
        assert_eq!(preview.servers.len(), 2);
    }

    #[test]
    fn client_json_import_does_not_treat_embedded_urls_as_subscriptions() {
        let config = r#"{
            "remarks":"Remote",
            "dns":{"servers":["https://dns.example/query"]},
            "outbounds":[{"protocol":"vless","settings":{
                "address":"vpn.example","port":443,"id":"d32ee5df-04ac-48fd-8060-5ee7229bdc44"
            }}]
        }"#;
        let preview = add_dialog::Preview::of(config);
        assert!(preview.subscriptions.is_empty());
        assert_eq!(preview.servers.len(), 1);
        assert!(preview.servers[0].xray.is_some());
        assert_eq!(preview.servers[0].endpoint(), "vpn.example:443");
        let bad = add_dialog::Preview::of(r#"{"inbounds":[{"address":"https://example.org"}]}"#);
        assert!(bad.servers.is_empty() && bad.subscriptions.is_empty() && !bad.errors.is_empty());
    }

    #[test]
    fn search_matches_display_fields_not_the_secret_link() {
        let server = link::parse_link("socks://user:secret@edge.example:1080#Berlin").unwrap();
        for query in ["", "berlin", "edge.example", "socks"] {
            assert!(matches_server(&server, query));
        }
        assert!(!matches_server(&server, "secret"));
        assert!(!matches_server(&server, "paris"));
    }
}
