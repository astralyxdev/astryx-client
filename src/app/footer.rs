//! The bar along the bottom of the window. It's only there while a
//! connection is active: it slides in on connect (clicking a server card),
//! turns red on hover, and a click disconnects. A failed attempt shows the
//! reason in red for a few seconds.

use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, ElementId, FontWeight, Hsla, Rgba,
    div, ease_out_quint, prelude::*, pulsating_between, px, relative,
};

use super::AstryxApp;
use crate::log;
use crate::proxy::Connection;
use crate::proxy::tunnel::Session;
use crate::theme::{self, color};
use crate::ui::{Icon, icon};

const HEIGHT: f32 = 58.;
const SLIDE: Duration = Duration::from_millis(260);
const HOVER_TRANSITION: Duration = Duration::from_millis(160);
/// Gray (connecting) to the accent (connected).
const STATUS_TRANSITION: Duration = Duration::from_millis(420);
const FAILURE_SHOWN_FOR: Duration = Duration::from_secs(4);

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
    /// Connected, but macOS no longer sends traffic to Astryx.
    ProxyOff,
}

/// What the bar shows once there's no connection, before it's gone.
enum Notice {
    Failed(String),
    /// Sliding away, with its last colour and words.
    Closing { label: String, fill: Hsla },
}

/// The bar's background, animated from the last colour to the new one.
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
    /// The name of the rule set it uses, if any.
    rules: Option<String>,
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
    hovered: bool,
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
        let accent = color(theme::ACCENT);
        Tunnel {
            status: Status::Disconnected,
            server: None,
            session: None,
            rules: None,
            as_admin: false,
            warning: None,
            helper: None,
            helper_busy: None,
            helper_error: None,
            attention: None,
            hovered: false,
            fill: Fill {
                from: accent,
                to: accent,
                duration: HOVER_TRANSITION,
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
        // The bar comes and goes under a still pointer, and then never hears
        // that the pointer left: start every bar unhovered.
        if appearing || !status.is_active() {
            self.hovered = false;
        }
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

    fn set_hovered(&mut self, hovered: bool) {
        self.hovered = hovered;
        if self.status.is_active() {
            self.repaint(HOVER_TRANSITION);
        }
    }

    /// Gray while connecting, the accent once connected, red under the pointer.
    fn target_fill(&self) -> Hsla {
        match (self.status, self.hovered) {
            (Status::Disconnected, _) => color(theme::SIDEBAR),
            (_, true) => color(theme::DANGER),
            (Status::Connecting, false) => color(theme::HOVER),
            (Status::Connected(_), false) => color(theme::ACCENT),
        }
    }

    fn repaint(&mut self, duration: Duration) {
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
        self.open_session(server, cx);
    }

    /// Restarts the connection (same server), e.g. when its rules change.
    pub(super) fn reconnect(&mut self, cx: &mut Context<Self>) {
        if !self.tunnel.status.is_active() {
            return;
        }
        if let Some(server) = self.tunnel.server.clone() {
            log::info("tunnel", "reconnecting to apply the new rules");
            self.open_session(server, cx);
        }
    }

    /// Opens a session for `server`. A connection already running stays up
    /// until the new one works (so traffic never falls back to direct
    /// meanwhile), and stays if the new one fails.
    fn open_session(&mut self, server: Connection, cx: &mut Context<Self>) {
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
        let previous_rules = self.tunnel.rules.clone();
        let rules = self.store.active_rule_set().cloned();
        self.tunnel.rules = rules.as_ref().map(|r| r.name.clone());
        // New rules on the same server apply in an instant: the bar stays as it is.
        let rules_only = previous.is_some() && self.tunnel.server.as_ref().is_some_and(|s| s.id == server.id);
        self.tunnel.server = Some(server.clone());
        self.tunnel.warning = None;
        if !rules_only {
            self.tunnel.set_status(Status::Connecting);
        }
        cx.notify();

        let as_admin = self.tunnel.as_admin;
        let tun = self.uses_tun();
        let settings = self.store.core.clone();
        let task = cx.background_executor().spawn(async move {
            match previous {
                // A running session switches live: same core and port.
                Some(mut session) => match session.switch(&server, rules.as_ref()) {
                    Ok(()) => Ok(session),
                    Err(message) => Err((message.into(), Some(session))),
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
                        this.tunnel.session = Some(session);
                        this.tunnel.attention = None;
                        // A live switch keeps the connection's running time.
                        let since = fallback.as_ref().map(|(_, since)| *since).unwrap_or_else(Instant::now);
                        if this.tunnel.status != Status::Connected(since) {
                            this.tunnel.set_status(Status::Connected(since));
                        }
                    }
                    Err((error, Some(previous))) if fallback.is_some() => {
                        let (server, since) = fallback.expect("checked");
                        log::warn("tunnel", format!("staying on {}: {}", server.name, error.message));
                        this.tunnel.session = Some(previous);
                        this.tunnel.server = Some(server);
                        this.tunnel.rules = previous_rules;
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
                cx.notify();
            })
            .ok();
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
        let fill = self.tunnel.fill.to;
        self.tunnel.set_status(Status::Disconnected);
        self.slide_away("Disconnected".into(), fill, cx);
    }

    /// The sidebar banner was clicked: ask for permission and connect again,
    /// or point the system back at Astryx.
    pub(super) fn resolve_attention(&mut self, cx: &mut Context<Self>) {
        match self.tunnel.attention {

            Some(Attention::NeedsPermission) => {
                self.tunnel.as_admin = true;
                self.tunnel.attention = None;
                if let Some(server) = self.tunnel.server.clone() {
                    self.open_session(server, cx);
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

    /// While connected, checks every few seconds that macOS still sends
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
                        if this.proxy_port() != Some(port) {
                            return;
                        }
                        let now = (!applied).then_some(Attention::ProxyOff);
                        if this.tunnel.attention != now && this.tunnel.attention != Some(Attention::NeedsPermission) {
                            if now.is_some() {
                                log::warn("system-proxy", "macOS no longer sends traffic to Astryx");
                            }
                            this.tunnel.attention = now;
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
                .border_color(color(0xe8b04a).opacity(0.45))
                .bg(color(0xe8b04a).opacity(0.08))
                .cursor_pointer()
                .hover(|s| s.bg(color(0xe8b04a).opacity(0.14)))
                .child(icon(Icon::Alert, 15.).text_color(color(0xe8b04a)))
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

    #[cfg(target_os = "macos")]
    pub(super) fn tray_state(&self) -> crate::tray::TrayState {
        use crate::tray::{TrayServer, TrayState, TrayStatus};
        let status = match self.tunnel.status {
            Status::Disconnected => TrayStatus::Off,
            Status::Connecting => TrayStatus::Connecting,
            Status::Connected(_) => TrayStatus::Connected,
        };
        let name = self.tunnel.server.as_ref().map(|s| s.name.clone()).unwrap_or_default();
        let summary = match status {
            TrayStatus::Off => "Not connected".to_string(),
            TrayStatus::Connecting => format!("Connecting to {name}…"),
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
        let available = |c: &&Connection| !self.unavailable_hosts.contains(&c.host);
        let mut groups = Vec::new();
        let favorites: Vec<TrayServer> = self.favorite_servers().iter().filter(|c| available(c)).map(entry).collect();
        if !favorites.is_empty() {
            groups.push(("★ Favourites".to_string(), favorites));
        }
        if !self.store.manual.is_empty() {
            groups.push(("Manual".to_string(), self.store.manual.iter().filter(|c| available(c)).map(entry).collect()));
        }
        for s in &self.store.subscriptions {
            groups.push((s.name.clone(), s.connections.iter().filter(|c| available(c)).map(entry).collect()));
        }
        let rule_sets = self
            .store
            .rule_sets
            .iter()
            .map(|r| (r.id.clone(), r.name.clone(), self.store.active_rules.as_deref() == Some(r.id.as_str())))
            .collect();
        TrayState {
            status,
            summary,
            groups,
            rule_sets,
            tun: self.store.tun_mode,
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn tray_command(&mut self, command: crate::tray::TrayCommand, cx: &mut Context<Self>) {
        use crate::tray::TrayCommand;
        match command {
            TrayCommand::Connect(id) => self.select_server(id, cx),
            TrayCommand::Disconnect => self.disconnect(cx),
            TrayCommand::UseRules(id) => self.use_rule_set(id, cx),
            TrayCommand::SetTun(on) => self.set_tun_mode(on, cx),
            TrayCommand::Open => cx.activate(true),
            TrayCommand::Quit => cx.quit(),
        }
        cx.notify();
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
        if let Some(session) = self.tunnel.session.take() {
            cx.background_executor().spawn(async move { drop(session) }).detach();
        }
        self.open_session(server, cx);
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
                let name = tunnel.server.as_ref().map(|s| s.name.clone()).unwrap_or_default();
                let bar = bar_base("footer-failed", color(theme::DANGER))
                    .cursor_pointer()
                    .child(
                        label_row(gpui::white())
                            .child(icon(Icon::Alert, 15.).text_color(gpui::white()))
                            .child(format!("Couldn't connect to {name}"))
                            .child(
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(gpui::white().opacity(0.75))
                                    .child(error.clone()),
                            ),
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
                let text = if *fill == color(theme::ACCENT) {
                    color(theme::ON_ACCENT)
                } else {
                    gpui::white()
                };
                let bar = bar_base("footer-closing", *fill).child(label_row(text).child(label.clone()));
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
        let (from, to) = (tunnel.fill.from, tunnel.fill.to);
        bar_base("footer", to)
            .cursor_pointer()
            // Traffic flows across the bar only while it's green.
            .when(matches!(tunnel.status, Status::Connected(_)) && !tunnel.hovered, |bar| {
                bar.child(packets().with_animation(
                    ElementId::NamedInteger("packets-in".into(), tunnel.fill.generation),
                    Animation::new(Duration::from_millis(900)).with_easing(ease_out_quint()),
                    |layer, t| layer.opacity(t),
                ))
            })
            .child(self.render_label())
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.tunnel.set_hovered(*hovered);
                cx.notify();
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.disconnect(cx)))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let entries = this.footer_menu();
                    this.show_menu(event.position, entries, cx);
                }),
            )
            .with_animation(
                ElementId::NamedInteger("footer-fill".into(), tunnel.fill.generation),
                Animation::new(tunnel.fill.duration).with_easing(ease_out_quint()),
                move |bar, t| bar.bg(mix(from, to, t)),
            )
    }

    /// The centred text: what's happening, or (hovered) what a click does.
    fn render_label(&self) -> impl IntoElement {
        let tunnel = &self.tunnel;
        let hovered = tunnel.hovered;
        let name = tunnel.server.as_ref().map(|s| s.name.clone()).unwrap_or_default();
        let id = |key: &'static str| {
            ElementId::NamedInteger(key.into(), tunnel.status_generation * 2 + hovered as u64)
        };
        let fade = || Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint());
        let on_accent = color(theme::ON_ACCENT);

        match tunnel.status {
            Status::Connecting if hovered => label_row(gpui::white())
                .child(icon(Icon::X, 15.).text_color(gpui::white()))
                .child("Cancel")
                .with_animation(id("label-cancel"), fade(), |row, t| row.opacity(t))
                .into_any_element(),
            Status::Connected(_) if hovered => label_row(gpui::white())
                .child(icon(Icon::Unplug, 15.).text_color(gpui::white()))
                .child("Disconnect")
                .with_animation(id("label-disconnect"), fade(), |row, t| row.opacity(t))
                .into_any_element(),
            Status::Connecting => label_row(color(theme::MUTED))
                .child(icon(Icon::Zap, 15.).text_color(color(theme::MUTED)))
                .child(format!("Connecting to {name}"))
                .with_animation(
                    id("label-connecting"),
                    Animation::new(Duration::from_millis(1100))
                        .repeat()
                        .with_easing(pulsating_between(0.4, 1.0)),
                    |row, t| row.opacity(t),
                )
                .into_any_element(),
            Status::Connected(_) if tunnel.warning.is_some() => label_row(on_accent)
                .child(icon(Icon::Alert, 15.).text_color(on_accent))
                .child(
                    div()
                        .max_w(px(640.))
                        .truncate()
                        .child(tunnel.warning.clone().unwrap_or_default()),
                )
                .with_animation(id("label-warning"), fade(), |row, t| row.opacity(t))
                .into_any_element(),
            Status::Connected(since) => label_row(on_accent)
                .child(icon(Icon::Zap, 15.).text_color(on_accent))
                .child(format!("Connected to {name}"))
                .child(
                    div()
                        .font_family(theme::MONO)
                        .font_weight(FontWeight::NORMAL)
                        .text_size(px(12.))
                        .text_color(on_accent.opacity(0.6))
                        .child({
                            let mut parts = vec![format_elapsed(since.elapsed())];
                            if let Some(exit) = tunnel.session.as_ref().map(|s| &s.exit) {
                                parts.push(match &exit.country {
                                    Some(country) => format!("{} {country}", exit.ip),
                                    None => exit.ip.clone(),
                                });
                            }
                            if let Some(session) = &tunnel.session {
                                parts.push(if session.uses_system_proxy() { "Proxy" } else { "TUN" }.into());
                            }
                            parts.extend(tunnel.rules.clone());
                            parts.join(" · ")
                        }),
                )
                .with_animation(id("label-connected"), fade(), |row, t| row.opacity(t))
                .into_any_element(),
            Status::Disconnected => div().into_any_element(),
        }
    }
}

fn bar_base(id: &'static str, fill: Hsla) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .h(px(HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .bg(fill)
}

fn label_row(text: Hsla) -> gpui::Div {
    div()
        .relative()
        .flex()
        .items_center()
        .gap(px(9.))
        .text_size(px(13.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(text)
}

/// Wraps the bar so its height animates: growing in, or shrinking away.
fn slide(bar: AnyElement, id: ElementId, growing: bool) -> AnyElement {
    div()
        .flex_shrink_0()
        .h(px(HEIGHT))
        .overflow_hidden()
        .child(bar)
        .with_animation(
            id,
            Animation::new(SLIDE).with_easing(ease_out_quint()),
            move |wrapper, t| {
                let shown = if growing { t } else { 1. - t };
                wrapper.h(px(HEIGHT * shown))
            },
        )
        .into_any_element()
}

/// Packets streaming across the bar both ways: short dashes in lanes, each
/// at its own pace, easing in and out of view at the edges.
fn packets() -> gpui::Div {
    let ink = color(theme::ON_ACCENT);
    let lanes = [10., 17., 24., 31., 38., 45.];
    div().absolute().inset_0().children((0..18u64).map(move |i| {
        let random = |salt: u64| noise(i * 7 + salt);
        let top = lanes[i as usize % lanes.len()] + (random(1) - 0.5) * 3.;
        let length = 4. + random(2) * 14.;
        let seconds = 2.4 + random(3) * 2.8;
        let phase = random(4);
        let outgoing = i % 3 != 0;
        let strength = 0.10 + random(5) * 0.14;
        div()
            .absolute()
            .top(px(top))
            .h(px(2.))
            .w(px(length))
            .rounded_full()
            .bg(ink)
            .with_animation(
                ElementId::NamedInteger("packet".into(), i),
                Animation::new(Duration::from_secs_f32(seconds)).repeat(),
                move |packet, t| {
                    let progress = (t + phase) % 1.;
                    let x = if outgoing { progress } else { 1. - progress };
                    // Faint at the edges, fullest mid-bar.
                    let fade = (progress * std::f32::consts::PI).sin();
                    packet
                        .left(relative(x * 1.08 - 0.04))
                        .opacity(strength * fade)
                },
            )
    }))
}

/// A fixed pseudo-random number in 0..1, so packets keep their lanes
/// from frame to frame.
fn noise(seed: u64) -> f32 {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
    x ^= x >> 29;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 32;
    (x % 10_000) as f32 / 10_000.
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
