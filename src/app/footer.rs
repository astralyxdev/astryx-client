//! The live connection bar shows status and elapsed time. Only the
//! explicit button cancels or disconnects. Right-click for more actions.

use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, ElementId, FontWeight, Hsla, Rgba,
    div, ease_out_quint, linear_color_stop, linear_gradient, prelude::*, px, relative,
};

use super::AstryxApp;
use crate::log;
use crate::proxy::Connection;
use crate::proxy::tunnel::{Session, SwitchError};
use crate::theme::{self, color};
use crate::ui::{Icon, icon};

const HEIGHT: f32 = 66.;
pub(super) const PROXY_WARNING: u32 = 0xe8b04a;
const SLIDE: Duration = Duration::from_millis(260);
/// Gray (connecting) to the accent (connected).
const STATUS_TRANSITION: Duration = Duration::from_millis(420);
const FAILURE_SHOWN_FOR: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, PartialEq)]
pub enum Status {
    Disconnected,
    Connecting,
    Connected(Instant),
}

impl Status {
    fn is_active(self) -> bool {
        self != Status::Disconnected
    }
}

/// Something on the system that needs the user, shown as a sidebar banner.
#[derive(Clone, Copy, PartialEq)]
pub enum Attention {
    /// Setting the proxy needs an administrator's approval.
    NeedsPermission,
    /// The system proxy no longer sends traffic to Astryx.
    ProxyOff,
}

/// What the bar shows once there's no connection, before it's gone.
enum Notice {
    Failed(String),
    /// Sliding away, with its last colour and words.
    Closing { label: String, fill: Hsla },
}

/// The signal line, animated from the last colour to the new one.
struct Fill {
    from: Hsla,
    to: Hsla,
    duration: Duration,
    /// Bumps on every change, restarting the animation.
    generation: u64,
}

pub struct Tunnel {
    pub status: Status,
    /// The server being connected to.
    pub server: Option<Connection>,
    /// The running connection, once it's up.
    pub(super) session: Option<Session>,
    /// Current operation while the background worker holds the session.
    progress: String,
    /// Apply the latest edits once the worker returns the running session.
    rules_pending: bool,
    /// Set the proxy with an administrator's approval (once given).
    as_admin: bool,
    /// A passing message shown in the connected bar.
    warning: Option<String>,
    /// The network helper, once checked.
    pub helper: Option<crate::proxy::helper::Status>,
    /// What's being done to the helper right now ("Installing…").
    pub helper_busy: Option<&'static str>,
    /// Why the last thing done to the helper failed.
    pub helper_error: Option<String>,
    pub attention: Option<Attention>,
    fill: Fill,
    notice: Option<Notice>,
    /// Bumps whenever `notice` changes, so a stale timer leaves it alone.
    notice_generation: u64,
    /// Bumps on every connect and disconnect, so a late result is ignored.
    attempt: u64,
    /// Bumps on every status change: restarts the text's fade-in.
    status_generation: u64,
    /// Bumps when the bar appears: restarts the slide-in.
    enter_generation: u64,
}

impl Tunnel {
    pub fn new() -> Self {
        let accent = color(theme::accent());
        Tunnel {
            status: Status::Disconnected,
            server: None,
            session: None,
            progress: String::new(),
            rules_pending: false,
            as_admin: false,
            warning: None,
            helper: None,
            helper_busy: None,
            helper_error: None,
            attention: None,
            fill: Fill {
                from: accent,
                to: accent,
                duration: STATUS_TRANSITION,
                generation: 0,
            },
            notice: None,
            notice_generation: 0,
            attempt: 0,
            status_generation: 0,
            enter_generation: 0,
        }
    }

    fn set_status(&mut self, status: Status) {
        let appearing = status.is_active() && !self.status.is_active();
        self.status = status;
        self.status_generation += 1;
        if appearing {
            // The bar slides in already in its colour.
            self.enter_generation += 1;
            self.set_notice(None);
            let fill = self.target_fill();
            self.fill.from = fill;
            self.fill.to = fill;
        } else if status.is_active() {
            self.repaint(STATUS_TRANSITION);
        }
    }

    fn target_fill(&self) -> Hsla {
        match self.status {
            Status::Disconnected => color(theme::SIDEBAR),
            Status::Connecting => color(theme::HOVER),
            Status::Connected(_) if self.attention == Some(Attention::ProxyOff) => color(PROXY_WARNING),
            Status::Connected(_) => color(theme::accent()),
        }
    }

    pub(super) fn repaint(&mut self, duration: Duration) {
        let to = self.target_fill();
        if to != self.fill.to {
            self.fill.from = self.fill.to;
            self.fill.to = to;
            self.fill.duration = duration;
            self.fill.generation += 1;
        }
    }

    fn set_notice(&mut self, notice: Option<Notice>) -> u64 {
        self.notice = notice;
        self.notice_generation += 1;
        self.notice_generation
    }
}

impl AstryxApp {
    /// Connects to a server, switching over if another one is connected.
    pub(super) fn connect(&mut self, server: Connection, cx: &mut Context<Self>) {
        let same = self.tunnel.server.as_ref().is_some_and(|s| s.id == server.id);
        if same && self.tunnel.status.is_active() {
            return;
        }
        self.open_session(server, false, cx);
    }

    /// Reapply pins when a subscription changes transport or loses a server.
    /// A refresh that only reorders or updates unrelated servers stays live.
    pub(super) fn edit_servers(&mut self, edit: impl FnOnce(&mut crate::proxy::store::Store), cx: &mut Context<Self>) {
        let before = self.store.active_rule_set()
            .filter(|set| self.tunnel.status.is_active() && set.has_server_actions())
            .map(|set| self.store.rule_servers(set));
        edit(&mut self.store);
        if let (Some(before), Some(set)) = (before, self.store.active_rule_set())
            && before != self.store.rule_servers(set)
        {
            self.reconnect(cx);
        }
    }

    /// Restarts the connection (same server), e.g. when its rules change.
    pub(super) fn reconnect(&mut self, cx: &mut Context<Self>) {
        if !self.tunnel.status.is_active() {
            return;
        }
        if self.tunnel.status == Status::Connecting {
            self.tunnel.rules_pending = true;
            return;
        }
        if let Some(server) = self.tunnel.server.clone() {
            log::info("tunnel", "reconnecting to apply the new rules");
            self.open_session(server, false, cx);
        }
    }

    /// Live switches reuse the backend. A restart must finish closing it
    /// before the next session can bind the same port.
    fn open_session(&mut self, server: Connection, restart: bool, cx: &mut Context<Self>) {
        let switching = self.tunnel.server.as_ref().filter(|_| self.tunnel.status.is_active()).cloned();
        if let Some(previous) = &switching
            && previous.id != server.id
        {
            log::info("tunnel", format!("switching from {} to {}", previous.name, server.name));
        }
        self.tunnel.attempt += 1;
        let attempt = self.tunnel.attempt;
        let previous = self.tunnel.session.take();
        let fallback = previous.as_ref().and(switching).zip(match self.tunnel.status {
            Status::Connected(since) => Some(since),
            _ => None,
        });
        let rules = self.store.active_routes();
        self.tunnel.rules_pending = false;
        self.tunnel.progress = match &fallback {
            _ if restart => format!("Reconnecting to {}", server.name),
            Some((old, _)) if old.id == server.id => "Applying traffic rules".into(),
            Some(_) => format!("Switching to {}", server.name),
            None => format!("Connecting to {}", server.name),
        };
        let connected_id = server.id.clone();
        self.tunnel.server = Some(server.clone());
        self.tunnel.warning = None;
        self.tunnel.attention = None;
        self.tunnel.set_status(Status::Connecting);
        cx.notify();

        let as_admin = self.tunnel.as_admin;
        let tun = self.uses_tun();
        let settings = self.store.core.clone();
        let task = cx.background_executor().spawn(async move {
            let previous = if restart {
                drop(previous);
                None
            } else {
                previous
            };
            match previous {
                // A running session switches live: same core and port.
                Some(mut session) => match session.switch(&server, rules.as_ref()) {
                    Ok(()) => Ok(session),
                    Err(SwitchError::Kept(message)) => Err((message.into(), Some(session))),
                    Err(SwitchError::Lost(message)) => {
                        drop(session);
                        Err((message.into(), None))
                    }
                },
                None => Session::open(&server, rules.as_ref(), as_admin, tun, &settings).map_err(|e| (e, None)),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, move |this, cx| {
                if this.tunnel.attempt != attempt {
                    // Cancelled or replaced meanwhile: whatever is left goes.
                    let leftover = match result {
                        Ok(session) => Some(session),
                        Err((_, previous)) => previous,
                    };
                    if let Some(session) = leftover {
                        cx.background_executor().spawn(async move { drop(session) }).detach();
                    }
                    return;
                }
                match result {
                    Ok(session) => {
                        if this.store.record_connection(&connected_id) {
                            this.save();
                        }
                        this.tunnel.session = Some(session);
                        this.tunnel.attention = None;
                        // A live switch keeps the connection's running time.
                        let since = fallback.as_ref().filter(|_| !restart).map(|(_, since)| *since).unwrap_or_else(Instant::now);
                        if this.tunnel.status != Status::Connected(since) {
                            this.tunnel.set_status(Status::Connected(since));
                        }
                    }
                    Err((error, Some(previous))) if fallback.is_some() => {
                        let (server, since) = fallback.expect("checked");
                        log::warn("tunnel", format!("staying on {}: {}", server.name, error.message));
                        this.tunnel.session = Some(previous);
                        if this.store.selected.as_ref() != Some(&server.id) && this.store.servers().any(|c| c.id == server.id) {
                            this.store.selected = Some(server.id.clone());
                            this.save();
                        }
                        this.tunnel.server = Some(server);
                        this.tunnel.set_status(Status::Connected(since));
                        this.show_warning(format!("Couldn't switch: {}", error.message), cx);
                    }
                    Err((error, previous)) => {
                        if let Some(previous) = previous {
                            cx.background_executor().spawn(async move { drop(previous) }).detach();
                        }
                        if error.needs_permission {
                            this.tunnel.attention = Some(Attention::NeedsPermission);
                        }
                        this.tunnel.set_status(Status::Disconnected);
                        let generation = this.tunnel.set_notice(Some(Notice::Failed(error.message)));
                        this.close_notice_after(FAILURE_SHOWN_FOR, generation, cx);
                    }
                }
                if this.is_connected() {
                    // The helper or the user's preference may have changed mid-connect.
                    if this.connected_via_tun() != this.uses_tun() {
                        this.restart_session(cx);
                    } else if this.tunnel.rules_pending {
                        this.reconnect(cx);
                    } else if let Status::Connected(since) = this.tunnel.status {
                        this.start_elapsed_clock(since, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The success animation ends. Refresh only on elapsed-second boundaries,
    /// stopping when this attempt is cancelled or replaced by another server.
    fn start_elapsed_clock(&self, since: Instant, cx: &mut Context<Self>) {
        let attempt = self.tunnel.attempt;
        cx.spawn(async move |this, cx| {
            loop {
                let delay = Duration::from_secs(1) - Duration::from_nanos(since.elapsed().subsec_nanos().into());
                cx.background_executor().timer(delay).await;
                let active = this.update(cx, |this, cx| {
                    if this.tunnel.attempt != attempt || this.tunnel.status != Status::Connected(since) {
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Shows a message in the connected bar for a few seconds.
    fn show_warning(&mut self, message: String, cx: &mut Context<Self>) {
        self.tunnel.warning = Some(message.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FAILURE_SHOWN_FOR).await;
            this.update(cx, |this, cx| {
                if this.tunnel.warning.as_ref() == Some(&message) {
                    this.tunnel.warning = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.tunnel.attempt += 1;
        if self.tunnel.attention == Some(Attention::ProxyOff) {
            self.tunnel.attention = None;
        }
        match self.tunnel.status {
            Status::Connecting => log::info("tunnel", "cancelled"),
            Status::Connected(since) => log::info(
                "tunnel",
                format!("disconnected after {}", format_elapsed(since.elapsed())),
            ),
            Status::Disconnected => return,
        }
        if let Some(session) = self.tunnel.session.take() {
            cx.background_executor().spawn(async move { drop(session) }).detach();
        }
        let (label, fill) = if self.is_connected() {
            ("Disconnected", self.tunnel.fill.to)
        } else {
            ("Cancelled", color(theme::MUTED))
        };
        self.tunnel.set_status(Status::Disconnected);
        self.slide_away(label.into(), fill, cx);
    }

    /// The sidebar banner was clicked: ask for permission and connect again,
    /// or point the system back at Astryx.
    pub(super) fn resolve_attention(&mut self, cx: &mut Context<Self>) {
        match self.tunnel.attention {

            Some(Attention::NeedsPermission) => {
                self.tunnel.as_admin = true;
                self.tunnel.attention = None;
                if let Some(server) = self.tunnel.server.clone() {
                    self.open_session(server, false, cx);
                }
            }
            Some(Attention::ProxyOff) => {
                let Some(port) = self.proxy_port() else {
                    return;
                };
                let as_admin = self.tunnel.as_admin;
                let task = cx
                    .background_executor()
                    .spawn(async move { crate::proxy::tunnel::reapply(port, as_admin) });
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    this.update(cx, |this, cx| {
                        if this.proxy_port() != Some(port) || this.connected_via_tun() {
                            return;
                        }
                        this.tunnel.attention = match result {
                            Ok(()) => None,
                            Err(crate::proxy::system_proxy::ApplyError::Permission(_)) => {
                                this.tunnel.as_admin = true;
                                Some(Attention::ProxyOff)
                            }
                            Err(e) => {
                                log::error("system-proxy", e.to_string());
                                Some(Attention::ProxyOff)
                            }
                        };
                        this.tunnel.repaint(STATUS_TRANSITION);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            None => {}
        }
        cx.notify();
    }

    /// While connected, checks every few seconds that the system still sends
    /// traffic to Astryx (another app or the user may have changed it).
    pub(super) fn watch_system_proxy(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                let Ok(port) = this.update(cx, |this, _| {
                    this.tunnel
                        .session
                        .as_ref()
                        .filter(|s| s.uses_system_proxy() && this.is_connected())
                        .map(|s| s.port())
                }) else {
                    break;
                };
                let Some(port) = port else {
                    continue;
                };
                let applied = cx
                    .background_executor()
                    .spawn(async move { crate::proxy::system_proxy::points_at(port) })
                    .await;
                let alive = this
                    .update(cx, |this, cx| {
                        if this.proxy_port() != Some(port) || this.connected_via_tun() {
                            return;
                        }
                        let now = (!applied).then_some(Attention::ProxyOff);
                        if this.tunnel.attention != now && this.tunnel.attention != Some(Attention::NeedsPermission) {
                            if now.is_some() {
                                log::warn("system-proxy", "The system proxy no longer points at Astryx");
                            }
                            this.tunnel.attention = now;
                            this.tunnel.repaint(STATUS_TRANSITION);
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    /// The sidebar banner for something on the system that needs the user.
    pub(super) fn render_attention(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (title, detail) = match self.tunnel.attention? {
            Attention::NeedsPermission => (
                "Allow proxy settings",
                "macOS needs your approval before Astryx can route traffic. Click to allow.",
            ),
            Attention::ProxyOff => (
                "System proxy is off",
                "Apps aren't using Astryx: something changed the proxy settings. Click to turn it back on.",
            ),
        };
        Some(
            div()
                .id("attention")
                .mx(px(10.))
                .mb(px(10.))
                .p(px(10.))
                .flex()
                .gap(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(color(PROXY_WARNING).opacity(0.45))
                .bg(color(PROXY_WARNING).opacity(0.08))
                .cursor_pointer()
                .hover(|s| s.bg(color(PROXY_WARNING).opacity(0.14)))
                .child(icon(Icon::Alert, 15.).text_color(color(PROXY_WARNING)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(12.5)).child(title))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .line_height(px(16.))
                                .text_color(color(theme::MUTED))
                                .child(detail),
                        ),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.resolve_attention(cx)))
                .into_any_element(),
        )
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn tray_state(&self) -> crate::tray::TrayState {
        use crate::tray::{TrayServer, TrayState, TrayStatus};
        let status = match self.tunnel.status {
            Status::Disconnected => TrayStatus::Off,
            Status::Connecting => TrayStatus::Connecting,
            Status::Connected(_) if self.tunnel.attention == Some(Attention::ProxyOff) => TrayStatus::ProxyOff,
            Status::Connected(_) => TrayStatus::Connected,
        };
        let name = self.tunnel.server.as_ref().map(|s| s.name.clone()).unwrap_or_default();
        let summary = match status {
            TrayStatus::Off => "Not connected".to_string(),
            TrayStatus::Connecting => format!("{}…", self.tunnel.progress),
            TrayStatus::ProxyOff => format!("System proxy off · {name}"),
            TrayStatus::Connected => match self.tunnel.session.as_ref().map(|s| &s.exit) {
                Some(exit) => format!(
                    "Connected to {name} · {}{}",
                    exit.ip,
                    exit.country.as_ref().map(|c| format!(" {c}")).unwrap_or_default()
                ),
                None => format!("Connected to {name}"),
            },
        };
        let current = if status == TrayStatus::Off {
            self.store.selected.clone()
        } else {
            self.tunnel.server.as_ref().map(|s| s.id.clone())
        };
        let entry = |c: &Connection| TrayServer {
            id: c.id.clone(),
            name: c.name.clone(),
            current: current.as_deref() == Some(c.id.as_str()),
        };
        let available = |c: &&Connection| self.available(c);
        let mut groups = Vec::new();
        let favorites: Vec<TrayServer> = self.favorite_servers().filter(available).map(entry).collect();
        if !favorites.is_empty() {
            groups.push(("★ Favourites".to_string(), favorites));
        }
        if !self.store.manual.is_empty() {
            groups.push(("Manual".to_string(), self.store.manual.iter().filter(available).map(entry).collect()));
        }
        for s in &self.store.subscriptions {
            groups.push((s.name.clone(), s.connections.iter().filter(available).map(entry).collect()));
        }
        let rule_sets = self
            .store
            .rule_sets
            .iter()
            .map(|r| (r.id.clone(), r.name.clone(), self.displayed_rule_id() == Some(r.id.as_str())))
            .collect();
        TrayState {
            #[cfg(windows)]
            tint: self.store.appearance.icon,
            status,
            summary,
            groups,
            rule_sets,
            tun: self.displayed_tun(),
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn tray_command(&mut self, command: crate::tray::TrayCommand, cx: &mut Context<Self>) {
        use crate::tray::TrayCommand;
        match command {
            TrayCommand::Connect(id) => self.select_server(id, cx),
            TrayCommand::Disconnect => self.disconnect(cx),
            TrayCommand::UseRules(id) => self.use_rule_set(id, cx),
            TrayCommand::SetTun(on) => self.set_tun_mode(on, cx),
            TrayCommand::Open => {
                crate::platform::show_window();
                cx.activate(true);
            }
            TrayCommand::Quit => cx.quit(),
        }
        cx.notify();
    }

    /// A running session is authoritative, even after a failed rule change.
    /// No rule set on a running session means "everything", not the saved choice.
    pub(super) fn displayed_rule_id(&self) -> Option<&str> {
        match &self.tunnel.session {
            Some(session) => session.rules().map(|r| r.id.as_str()),
            None => self.store.active_rules.as_deref(),
        }
    }

    pub(super) fn displayed_tun(&self) -> bool {
        self.tunnel.session.as_ref().map_or_else(|| self.uses_tun(), |s| !s.uses_system_proxy())
    }

    /// Whether connections go through TUN: the setting is on and the helper ready.
    pub(super) fn uses_tun(&self) -> bool {
        self.store.tun_mode && self.tunnel.helper.is_some_and(|s| s.usable())
    }

    /// Asks the network helper whether it's there and current, then shows
    /// (or clears) the banner; a system-proxy connection moves to TUN once
    /// the helper is ready.
    pub(super) fn check_helper(&mut self, cx: &mut Context<Self>) {
        use crate::proxy::helper;
        let task = cx.background_executor().spawn(async { helper::status() });
        cx.spawn(async move |this, cx| {
            let status = task.await;
            this.update(cx, |this, cx| {
                log::debug("helper", format!("network helper: {status:?}"));
                this.tunnel.helper = Some(status);
                let on_proxy = this.tunnel.session.as_ref().is_some_and(|s| s.uses_system_proxy());
                if status.usable() && this.store.tun_mode && on_proxy && this.is_connected() {
                    this.restart_session(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// TUN or system proxy, from now on (a live connection moves over).
    pub(super) fn set_tun_mode(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.store.tun_mode == on {
            return;
        }
        self.store.tun_mode = on;
        self.save();
        log::info("tunnel", if on { "mode: TUN" } else { "mode: system proxy" });
        if self.is_connected() {
            self.restart_session(cx);
        }
        cx.notify();
    }

    /// Opens the connection again from scratch (to change how it's carried).
    pub(super) fn restart_session(&mut self, cx: &mut Context<Self>) {
        let Some(server) = self.tunnel.server.clone() else {
            return;
        };
        self.open_session(server, true, cx);
    }

    /// Connected through TUN (not the system proxy).
    pub(super) fn connected_via_tun(&self) -> bool {
        self.is_connected() && self.tunnel.session.as_ref().is_some_and(|s| !s.uses_system_proxy())
    }

    pub(super) fn is_connected(&self) -> bool {
        matches!(self.tunnel.status, Status::Connected(_))
    }

    pub(super) fn proxy_port(&self) -> Option<u16> {
        self.tunnel.session.as_ref().map(Session::port)
    }

    /// For quitting: the session, to close before the app exits.
    pub(super) fn take_session(&mut self) -> Option<Session> {
        self.tunnel.session.take()
    }

    /// After `delay`, slides the notice away, unless it has changed since.
    fn close_notice_after(&mut self, delay: Duration, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                if this.tunnel.notice_generation != generation {
                    return;
                }
                if let Some(Notice::Failed(error)) = this.tunnel.notice.take() {
                    this.slide_away(error, color(theme::DANGER), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn slide_away(&mut self, label: String, fill: Hsla, cx: &mut Context<Self>) {
        let generation = self.tunnel.set_notice(Some(Notice::Closing { label, fill }));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLIDE).await;
            this.update(cx, |this, cx| {
                if this.tunnel.notice_generation == generation {
                    this.tunnel.set_notice(None);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_footer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tunnel = &self.tunnel;
        if tunnel.status.is_active() {
            return Some(slide(
                self.render_active_bar(cx).into_any_element(),
                ElementId::NamedInteger("footer-enter".into(), tunnel.enter_generation),
                true,
            ));
        }
        match tunnel.notice.as_ref()? {
            Notice::Failed(error) => {
                let name = tunnel.server.as_ref().map(|s| s.name.as_str()).unwrap_or("server");
                let danger = color(theme::DANGER);
                let bar = bar_base("footer-failed")
                    .cursor_pointer()
                    .child(track(danger))
                    .child(status_icon(Icon::Alert, danger))
                    .child(status_text(
                        format!("Couldn't connect to {name}"),
                        error.clone(),
                        danger,
                    ))
                    .child(
                        crate::ui::icon_text_button(
                            "retry-connection",
                            Icon::Refresh,
                            "Retry",
                            crate::ui::ButtonKind::Secondary,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            if this.tunnel.attention == Some(Attention::NeedsPermission) {
                                this.resolve_attention(cx);
                            } else if let Some(server) = this.tunnel.server.clone() {
                                this.connect(server, cx);
                            }
                        })),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(Notice::Failed(error)) = this.tunnel.notice.take() {
                            this.slide_away(error, color(theme::DANGER), cx);
                        }
                    }));
                Some(slide(
                    bar.into_any_element(),
                    ElementId::NamedInteger("footer-failed".into(), tunnel.notice_generation),
                    true,
                ))
            }
            Notice::Closing { label, fill } => {
                let bar = bar_base("footer-closing")
                    .child(track(*fill))
                    .child(status_icon(
                        if *fill == color(theme::DANGER) {
                            Icon::Alert
                        } else {
                            Icon::Unplug
                        },
                        *fill,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label.clone()),
                    );
                Some(slide(
                    bar.into_any_element(),
                    ElementId::NamedInteger("footer-closing".into(), tunnel.notice_generation),
                    false,
                ))
            }
        }
    }

    fn render_active_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tunnel = &self.tunnel;
        let connecting = tunnel.status == Status::Connecting;
        let warning = tunnel.attention == Some(Attention::ProxyOff) || tunnel.warning.is_some();
        let accent = color(if warning { PROXY_WARNING } else { theme::accent() });
        let (glyph, title, detail) = if connecting {
            let mode = if self.uses_tun() { "TUN" } else { "System proxy" };
            let detail = tunnel
                .server
                .as_ref()
                .map(|s| format!("{mode}  ·  {}", super::describe(s)));
            (Icon::Zap, format!("{}…", tunnel.progress), detail.unwrap_or_default())
        } else if tunnel.attention == Some(Attention::ProxyOff) {
            (
                Icon::Alert,
                "System proxy off".into(),
                "Restore the system proxy from the sidebar.".into(),
            )
        } else if let Some(message) = &tunnel.warning {
            (Icon::Alert, "Connection notice".into(), message.clone())
        } else {
            let name = tunnel.server.as_ref().map(|s| s.name.as_str()).unwrap_or_default();
            let mut parts = Vec::new();
            if let Some(session) = &tunnel.session {
                parts.push(
                    if session.uses_system_proxy() {
                        "System proxy"
                    } else {
                        "TUN"
                    }
                    .to_owned(),
                );
                let exit = &session.exit;
                parts.push(match &exit.country {
                    Some(country) => format!("{} {country}", exit.ip),
                    None => exit.ip.clone(),
                });
                if let Some(rules) = session.rules() {
                    parts.push(rules.name.clone());
                }
            } else if let Some(server) = tunnel.server.as_ref() {
                parts.push(if self.uses_tun() { "TUN" } else { "System proxy" }.to_owned());
                parts.push(super::describe(server));
            }
            (Icon::ShieldBolt, format!("Connected to {name}"), parts.join("  ·  "))
        };

        let pulse = Animation::new(Duration::from_millis(if connecting { 1250 } else { 720 }));
        let generation = |key: &'static str| ElementId::NamedInteger(key.into(), tunnel.status_generation);
        bar_base("footer")
            .child(self.render_signal())
            .child(status_icon(glyph, accent).when(!warning, |circle| {
                circle.child(
                    div()
                        .absolute()
                        .rounded_full()
                        .border_1()
                        .border_color(accent)
                        .with_animation(
                            generation("signal-ring"),
                            if connecting { pulse.repeat() } else { pulse },
                            |ring, t| ring.inset(px(-10. * t)).opacity(0.65 * (1. - t)),
                        ),
                )
            }))
            .child(
                status_text(title, detail, if warning { accent } else { color(theme::TEXT) }).with_animation(
                    generation("connection-label"),
                    Animation::new(Duration::from_millis(250)).with_easing(ease_out_quint()),
                    |label, t| label.relative().top(px(5. * (1. - t))).opacity(t),
                ),
            )
            .when_some(
                match tunnel.status {
                    Status::Connected(since) => Some(since),
                    _ => None,
                },
                |bar, since| {
                    bar.child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .mr(px(5.))
                            .child(icon(Icon::Clock, 14.).text_color(color(theme::MUTED)))
                            .child(
                                div()
                                    .font_family(theme::MONO)
                                    .text_size(px(13.))
                                    .child(format_elapsed(since.elapsed())),
                            ),
                    )
                },
            )
            .child(
                crate::ui::icon_text_button(
                    "end-session",
                    if connecting { Icon::X } else { Icon::Unplug },
                    if connecting { "Cancel" } else { "Disconnect" },
                    crate::ui::ButtonKind::Secondary,
                )
                .h(px(34.))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.disconnect(cx))),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let entries = this.footer_menu();
                    this.show_menu(event.position, entries, cx);
                }),
            )
    }

    fn render_signal(&self) -> impl IntoElement {
        let tunnel = &self.tunnel;
        if tunnel.status == Status::Connecting {
            let accent = color(theme::accent());
            // A continuous sweep avoids suggesting a measured percentage.
            return track(color(theme::HOVER))
                .child(
                    div()
                        .absolute()
                        .h_full()
                        .w(relative(0.4))
                        .flex()
                        .child(gradient(accent, 0., 1.).w(relative(0.78)))
                        .child(gradient(accent, 1., 0.).flex_1())
                        .with_animation(
                            "connecting-sweep",
                            Animation::new(Duration::from_millis(1250)).repeat(),
                            |beam, t| beam.left(relative(t * 1.4 - 0.4)),
                        ),
                )
                .into_any_element();
        }
        let (from, to) = (tunnel.fill.from, tunnel.fill.to);
        track(to)
            .with_animation(
                ElementId::NamedInteger("footer-fill".into(), tunnel.fill.generation),
                Animation::new(tunnel.fill.duration).with_easing(ease_out_quint()),
                move |line, t| {
                    line.bg(mix(from, to, t))
                        .when(from == color(theme::HOVER), |s| s.w(relative(t)))
                },
            )
            .into_any_element()
    }
}

fn bar_base(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .h(px(HEIGHT))
        .px(px(20.))
        .flex()
        .items_center()
        .gap(px(14.))
        .overflow_hidden()
        .bg(color(theme::SIDEBAR))
        .text_color(color(theme::TEXT))
}

fn track(fill: Hsla) -> gpui::Div {
    div().absolute().left_0().top_0().w_full().h(px(2.)).bg(fill)
}

fn gradient(accent: Hsla, from: f32, to: f32) -> gpui::Div {
    div().h_full().bg(linear_gradient(
        90.,
        linear_color_stop(accent.opacity(from), 0.),
        linear_color_stop(accent.opacity(to), 1.),
    ))
}

fn status_icon(glyph: Icon, accent: Hsla) -> gpui::Div {
    div()
        .relative()
        .flex_shrink_0()
        .size(px(36.))
        .rounded_full()
        .bg(accent.opacity(0.11))
        .border_1()
        .border_color(accent.opacity(0.24))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(glyph, 19.).text_color(accent))
}

fn status_text(title: String, detail: String, ink: Hsla) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .truncate()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .child(title),
        )
        .child(
            div()
                .truncate()
                .text_size(px(12.))
                .text_color(color(theme::MUTED))
                .child(detail),
        )
}

/// Slide the whole bar up from the window edge. On exit, let the label
/// remain readable for a moment before the rest of the window expands.
fn slide(bar: AnyElement, id: ElementId, growing: bool) -> AnyElement {
    div()
        .flex_shrink_0()
        .h(px(HEIGHT))
        .overflow_hidden()
        .child(bar)
        .with_animation(id, Animation::new(SLIDE), move |wrapper, t| {
            let shown = if growing { ease_out_quint()(t) } else { 1. - t * t * t };
            wrapper.h(px(HEIGHT * shown)).opacity(shown)
        })
        .into_any_element()
}

fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let (a, b) = (Rgba::from(from), Rgba::from(to));
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
    .into()
}

fn format_elapsed(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_clock_keeps_minutes_and_seconds_aligned() {
        for (seconds, label) in [
            (0, "0:00"),
            (61, "1:01"),
            (3599, "59:59"),
            (3600, "1:00:00"),
            (90009, "25:00:09"),
        ] {
            assert_eq!(format_elapsed(Duration::from_secs(seconds)), label);
        }
    }

    #[test]
    fn switching_restarts_the_signal_without_reopening_the_footer() {
        let mut tunnel = Tunnel::new();
        tunnel.set_status(Status::Connecting);
        let entry = tunnel.enter_generation;
        let since = Instant::now();
        tunnel.set_status(Status::Connected(since));
        assert_eq!(tunnel.fill.from, color(theme::HOVER));
        assert_eq!(tunnel.fill.to, color(theme::accent()));
        let signal = tunnel.fill.generation;
        tunnel.set_status(Status::Connecting);
        tunnel.set_status(Status::Connected(since));
        assert_eq!(tunnel.enter_generation, entry);
        assert!(tunnel.fill.generation > signal);
        tunnel.set_status(Status::Disconnected);
        tunnel.set_status(Status::Connecting);
        assert!(tunnel.enter_generation > entry);
    }

    #[test]
    fn lost_system_proxy_does_not_use_connected_colour() {
        let mut tunnel = Tunnel::new();
        tunnel.set_status(Status::Connected(Instant::now()));
        assert_eq!(tunnel.target_fill(), color(theme::accent()));
        tunnel.attention = Some(Attention::ProxyOff);
        assert_eq!(tunnel.target_fill(), color(PROXY_WARNING));
    }
}
