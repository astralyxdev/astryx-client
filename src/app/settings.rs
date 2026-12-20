//! Settings: how traffic is captured (TUN or system proxy), the network
//! helper, the local proxy, server overrides, DNS and TUN details, and the
//! developer options. Opened from the button at the bottom of the sidebar.

use gpui::{AnyElement, ClickEvent, Context, Entity, FontWeight, Window, div, prelude::*, px};

use super::rules::segmented;
use super::{AstryxApp, Source, layout};
use crate::log;
use crate::proxy::settings::{CoreSettings, LogLevel, Override, parse_list};
use crate::proxy::xcore;
use crate::startup::{self, Request, Status};
use gpui_kit::controls::switch;
use crate::theme::{self, color};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{ButtonKind, Icon, button, caption, icon, icon_text_button};

pub(super) enum LoginStatus {
    Checking,
    Ready(Status),
    Failed(Request, String),
}

/// The text fields of the Settings page.
pub struct SettingsForm {
    port: Entity<TextInput>,
    dns: Entity<TextInput>,
    fake_ip_filter: Entity<TextInput>,
    mtu: Entity<TextInput>,
    /// Why the last typed value wasn't taken, per field.
    error: Option<(Field, String)>,
    /// Installed Xray version (`None`: not installed or not checked yet).
    xray_version: Option<String>,
    xray_busy: Option<&'static str>,
    xray_note: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Port,
    Dns,
    FakeIpFilter,
    Mtu,
}

impl SettingsForm {
    pub fn new(settings: &CoreSettings, window: &mut Window, cx: &mut Context<AstryxApp>) -> Self {
        let field = |placeholder: &str, text: String, which: Field, cx: &mut Context<AstryxApp>| {
            let input = cx.new(|cx| {
                let mut input = TextInput::new(placeholder.to_string(), cx);
                input.set_text(&text, cx);
                input
            });
            cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Changed => this.settings_field_changed(which, cx),
                InputEvent::Submit | InputEvent::Cancel => window.focus(&this.focus_handle),
                InputEvent::ContextMenu(position) => this.input_menu(input.clone(), *position, cx),
            })
            .detach();
            input
        };
        SettingsForm {
            port: field(
                "Auto",
                settings.port.map(|p| p.to_string()).unwrap_or_default(),
                Field::Port,
                cx,
            ),
            dns: field("1.1.1.1, https://1.1.1.1/dns-query", settings.dns.join(", "), Field::Dns, cx),
            fake_ip_filter: field("*.local, *.lan", settings.fake_ip_filter.join(", "), Field::FakeIpFilter, cx),
            mtu: field("1500", settings.mtu.to_string(), Field::Mtu, cx),
            error: None,
            xray_version: None,
            xray_busy: None,
            xray_note: None,
        }
    }
}

impl AstryxApp {
    pub(super) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.source = Source::Settings;
        self.refresh_login(cx);
        self.check_helper(cx);
        self.refresh_xray_version(cx);
        cx.notify();
    }

    pub(super) fn refresh_login(&mut self, cx: &mut Context<Self>) {
        if matches!(self.login_status, LoginStatus::Ready(_)) {
            self.update_login(Request::Refresh, cx);
        }
    }

    pub(super) fn update_login(&mut self, request: Request, cx: &mut Context<Self>) {
        self.login_status = LoginStatus::Checking;
        let task = cx.background_executor().spawn(async move { startup::update(request) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.login_status = match result {
                    Ok(status) => {
                        let enabled = status == Status::Enabled;
                        if status != Status::Unavailable && this.store.open_at_login != Some(enabled) {
                            this.store.open_at_login = Some(enabled);
                            this.save();
                        }
                        LoginStatus::Ready(status)
                    }
                    Err(error) => {
                        log::warn("startup", &error);
                        LoginStatus::Failed(request, error)
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn startup_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let title = "Open at login";
        let control = match &self.login_status {
            LoginStatus::Checking => row(
                title,
                "Checking your login settings…",
                gpui_kit::controls::spinner("startup", 16.).into_any_element(),
            ),
            LoginStatus::Ready(Status::Unavailable) => row(
                title,
                "Open the installed version of Astryx to change this setting.",
                caption("Unavailable").into_any_element(),
            ),
            #[cfg(target_os = "macos")]
            LoginStatus::Ready(Status::NeedsApproval) => row(
                title,
                "Allow Astryx in System Settings to open it at login.",
                button("login-items", "Login Items", ButtonKind::Secondary)
                    .on_click(|_, _, _| startup::open_login_settings())
                    .into_any_element(),
            ),
            LoginStatus::Ready(status) => {
                let enabled = *status == Status::Enabled;
                switch_row(
                    "open-at-login",
                    title,
                    "Open Astryx when you sign in to this computer.",
                    enabled,
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.update_login(Request::Set(!enabled), cx)),
                )
            }
            LoginStatus::Failed(request, error) => {
                let retry = *request;
                row_owned(
                    title,
                    format!("Couldn't update the login item. {error}"),
                    button("retry-startup", "Retry", ButtonKind::Secondary)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.update_login(retry, cx)))
                        .into_any_element(),
                )
            }
        };
        section("Startup", "You choose when to connect to a server.", vec![control])
    }

    fn refresh_xray_version(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async { xcore::installed_version() });
        cx.spawn(async move |this, cx| {
            let version = task.await;
            this.update(cx, |this, cx| {
                this.settings_form.xray_version = version;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Installs the newest Xray release (or the pinned one if none is there).
    fn update_xray(&mut self, cx: &mut Context<Self>) {
        if self.settings_form.xray_busy.is_some() {
            return;
        }
        self.settings_form.xray_busy = Some("Checking…");
        self.settings_form.xray_note = None;
        cx.notify();
        let installed = self.settings_form.xray_version.clone();
        let task = cx.background_executor().spawn(async move {
            let latest = xcore::latest_tag()?;
            if installed.as_deref().is_some_and(|v| latest.trim_start_matches('v') == v) {
                return Ok(format!("Xray {} is the latest", latest.trim_start_matches('v')));
            }
            xcore::install(&latest).map(|v| format!("Updated to Xray {v}. Reconnect to use it."))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.settings_form.xray_busy = None;
                this.settings_form.xray_note = Some(match result {
                    Ok(note) => note,
                    Err(e) => {
                        log::error("xray", e.clone());
                        format!("Couldn't update: {e}")
                    }
                });
                this.refresh_xray_version(cx);
            })
            .ok();
        })
        .detach();
    }

    fn settings_field_changed(&mut self, which: Field, cx: &mut Context<Self>) {
        let form = &self.settings_form;
        let input = match which {
            Field::Port => &form.port,
            Field::Dns => &form.dns,
            Field::FakeIpFilter => &form.fake_ip_filter,
            Field::Mtu => &form.mtu,
        };
        let text = input.read(cx).text().trim().to_string();
        let mut core = self.store.core.clone();
        let result: Result<(), String> = match which {
            Field::Port if text.is_empty() || text.eq_ignore_ascii_case("auto") => {
                core.port = None;
                Ok(())
            }
            Field::Port => match text.parse::<u16>() {
                Ok(port) if port >= 1024 => {
                    core.port = Some(port);
                    Ok(())
                }
                _ => Err("A port from 1024 to 65535, or empty for Auto".into()),
            },
            Field::Dns => {
                let servers = parse_list(&text);
                if servers.is_empty() {
                    Err("At least one DNS server".into())
                } else {
                    core.dns = servers;
                    Ok(())
                }
            }
            Field::FakeIpFilter => {
                core.fake_ip_filter = parse_list(&text);
                Ok(())
            }
            Field::Mtu => match text.parse::<u16>() {
                Ok(mtu) if (576..=9000).contains(&mtu) => {
                    core.mtu = mtu;
                    Ok(())
                }
                _ => Err("From 576 to 9000".into()),
            },
        };
        match result {
            Ok(()) => {
                if self.settings_form.error.as_ref().is_some_and(|(f, _)| *f == which) {
                    self.settings_form.error = None;
                }
                self.set_core(core, cx);
            }
            Err(e) => {
                self.settings_form.error = Some((which, e));
                cx.notify();
            }
        }
    }

    /// Keeps new core settings; a connection picks them up on reconnect.
    fn set_core(&mut self, core: CoreSettings, cx: &mut Context<Self>) {
        if self.store.core != core {
            self.store.core = core;
            self.save();
        }
        cx.notify();
    }

    fn update_core(&mut self, change: impl FnOnce(&mut CoreSettings), cx: &mut Context<Self>) {
        let mut core = self.store.core.clone();
        change(&mut core);
        self.set_core(core, cx);
    }

    fn reset_core(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        log::info("app", "settings reset to defaults");
        let defaults = CoreSettings::default();
        self.settings_form = SettingsForm::new(&defaults, window, cx);
        self.set_core(defaults, cx);
    }

    /// Connected with settings other than the saved ones.
    fn settings_pending(&self) -> bool {
        self.is_connected()
            && (self.tunnel.session.as_ref().is_some_and(|s| s.settings() != &self.store.core)
                || self.connected_via_tun() != self.uses_tun())
    }

    /// The button at the bottom of the sidebar.
    pub(super) fn render_settings_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.source == Source::Settings;
        let (_, dot, _) = self.helper_summary();
        // The dot only when the helper needs a look.
        let attention = self.store.tun_mode
            && matches!(
                self.tunnel.helper,
                Some(crate::proxy::helper::Status::Missing | crate::proxy::helper::Status::Stopped | crate::proxy::helper::Status::Outdated)
            );
        div()
            .flex_shrink_0()
            .p(px(10.))
            .border_t_1()
            .border_color(color(theme::BORDER))
            .child(
                layout::sidebar_row("settings-button", Icon::Settings, selected)
                    .child(div().flex_1().child("Settings"))
                    .child(caption(if self.displayed_tun() { "TUN" } else { "PROXY" }))
                    .when(attention, |row| {
                        row.child(div().size(px(7.)).rounded_full().bg(dot))
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_settings(cx))),
            )
    }

    fn tint_picker(&self, app_icon: bool, cx: &mut Context<Self>) -> AnyElement {
        let appearance = self.store.appearance;
        let current = if app_icon { appearance.icon } else { appearance.accent };
        let id = if app_icon { "app-icon" } else { "accent" };
        div()
            .flex()
            .gap(px(6.))
            .children(theme::Tint::ALL.into_iter().enumerate().map(|(i, tint)| {
                let active = current == tint;
                div()
                    .id((id, i))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .h(px(if app_icon { 46. } else { 36. }))
                    .px(px(10.))
                    .border_1()
                    .rounded(px(9.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .when(active, |s| s.bg(color(theme::accent()).opacity(0.06))
                        .border_color(color(theme::accent()).opacity(0.75)))
                    .when(!active, |s| s.border_color(color(theme::BORDER_STRONG))
                        .cursor_pointer().hover(|s| s.bg(color(theme::HOVER))))
                    .child(if app_icon {
                        div().size(px(30.)).rounded(px(7.)).bg(color(theme::BACKGROUND))
                            .flex().items_center().justify_center()
                            .child(icon(Icon::ShieldBolt, 21.).text_color(color(tint.rgb())))
                    } else {
                        div().w(px(30.)).flex().justify_center().child(div().size(px(12.)).rounded_full().bg(color(tint.rgb())))
                    })
                    .child(tint.label())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if active {
                            return;
                        }
                        if app_icon {
                            this.store.appearance.icon = tint;
                            crate::platform::apply_app_icon(tint);
                        } else {
                            this.store.appearance.accent = tint;
                            theme::set_accent(tint.rgb());
                            this.tunnel.repaint(std::time::Duration::from_millis(180));
                            window.refresh();
                        }
                        this.save();
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    fn appearance_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let icon_hint = if cfg!(target_os = "macos") {
            "Dock icon while Astryx is running."
        } else {
            "Window icon while Astryx is running."
        };
        section(
            "Appearance",
            "Choose the interface and app icon colours independently.",
            vec![
                row("Accent colour", "Buttons, selections and connection status.", self.tint_picker(false, cx)),
                row("App icon", icon_hint, self.tint_picker(true, cx)),
            ],
        )
    }

    pub(super) fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let core = &self.store.core;
        let tun = self.store.tun_mode;
        let form = &self.settings_form;
        let error_for = |which: Field| form.error.as_ref().filter(|(f, _)| *f == which).map(|(_, e)| e.clone());

        let header = layout::header(
            "Settings",
            "Saved automatically. Reconnect for network changes.",
            button("settings-reset", "Reset network", ButtonKind::Secondary)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.reset_core(window, cx))),
        );

        let pending = self.settings_pending().then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(color(theme::accent()).opacity(0.08))
                .border_1()
                .border_color(color(theme::accent()).opacity(0.35))
                .child(icon(Icon::Refresh, 14.).text_color(color(theme::accent())))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .child("The connection still uses the previous settings."),
                )
                .child(
                    icon_text_button("settings-reconnect", Icon::Refresh, "Reconnect now", ButtonKind::Primary)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.restart_session(cx))),
                )
        });

        let mode = section(
            "Traffic capture",
            "Choose which apps send traffic through Astryx.",
            vec![
                row(
                    "Mode",
                    if tun {
                        "Route all apps, including UDP traffic."
                    } else {
                        "Route apps that use the system proxy."
                    },
                    div()
                        .w(px(260.)).max_w_full()
                        .child(segmented(
                            "settings-mode",
                            [("TUN", true), ("System proxy", false)]
                                .into_iter()
                                .map(|(label, on)| {
                                    (
                                        label,
                                        tun == on,
                                        cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                                            this.set_tun_mode(on, cx)
                                        }),
                                    )
                                })
                                .collect(),
                        ))
                        .into_any_element(),
                ),
                div().child(self.render_helper_card(cx)).into_any_element(),
            ],
        );

        let local = section(
            "Local proxy",
            "Configure HTTP and SOCKS5 access on this computer.",
            vec![
                field_row(
                    "Port",
                    "Leave blank to choose a free port automatically.",
                    form.port.clone(),
                    error_for(Field::Port),
                    140.,
                ),
                switch_row(
                    "allow-lan",
                    "Allow other devices",
                    "Phones and computers on your network can use this computer's port.",
                    core.allow_lan,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.update_core(|c| c.allow_lan = !c.allow_lan, cx)),
                ),
                switch_row(
                    "bypass-lan",
                    "Keep local traffic local",
                    "Private networks (192.168.x, 10.x, printers, routers) never go through the server.",
                    core.bypass_lan,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.update_core(|c| c.bypass_lan = !c.bypass_lan, cx)),
                ),
                switch_row(
                    "ipv6",
                    "IPv6",
                    "Connect to IPv6 addresses. Turn off if your server or network has no IPv6.",
                    core.ipv6,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.update_core(|c| c.ipv6 = !c.ipv6, cx)),
                ),
            ],
        );

        let override_control = |id: &'static str,
                                labels: [&'static str; 3],
                                value: Override,
                                set: fn(&mut CoreSettings, Override),
                                cx: &mut Context<Self>| {
            div().w(px(260.)).max_w_full().child(segmented(
                id,
                [Override::Link, Override::On, Override::Off]
                    .into_iter()
                    .zip(labels)
                    .map(|(option, label)| {
                        (
                            label,
                            value == option,
                            cx.listener(move |this, _: &ClickEvent, _, cx| this.update_core(|c| set(c, option), cx)),
                        )
                    })
                    .collect(),
            ))
            .into_any_element()
        };
        let servers = section(
            "Servers",
            "Override connection settings for all servers.",
            vec![
                row(
                    "UDP",
                    "Games, calls and QUIC through the server. Off if your server drops UDP.",
                    override_control("settings-udp", ["From link", "On", "Off"], core.udp, |c, v| c.udp = v, cx),
                ),
                row(
                    "Certificates",
                    "Skip only for servers with self-signed certificates you trust.",
                    override_control(
                        "settings-cert",
                        ["From link", "Skip check", "Verify"],
                        core.skip_cert_verify,
                        |c, v| c.skip_cert_verify = v,
                        cx,
                    ),
                ),
            ],
        );

        let xray_about: String = match &form.xray_version {
            Some(v) => format!("Xray {v} carries supported servers and is required for provider-defined automatic groups."),
            None => "Required for provider-defined automatic groups. Xray downloads from GitHub on first connect.".into(),
        };
        let xray_button = {
            let label = form.xray_busy.unwrap_or(if form.xray_version.is_some() { "Check for update" } else { "Download now" });
            let b = button("xray-update", label, ButtonKind::Secondary);
            if form.xray_busy.is_some() {
                b.opacity(0.5).cursor_default().into_any_element()
            } else {
                b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.update_xray(cx))).into_any_element()
            }
        };
        let core_section = section(
            "Proxy core",
            "Clash handles TUN, DNS and traffic rules. Xray handles supported connections.",
            vec![
                switch_row_owned(
                    "use-xray",
                    "Use Xray for servers",
                    xray_about,
                    core.use_xray,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.update_core(|c| c.use_xray = !c.use_xray, cx)),
                ),
                row_owned(
                    "Xray version",
                    form.xray_note.clone().unwrap_or_else(|| format!("Astryx installs the official release ({}) from github.com/XTLS/Xray-core and checks its SHA-256.", xcore::PINNED)),
                    xray_button,
                ),
            ],
        );

        let dns = section(
            "DNS and TUN",
            "Configure name resolution and packet size in TUN mode.",
            vec![
                field_row(
                    "DNS servers",
                    "Addresses, https:// (DoH) or tls:// (DoT), separated by commas.",
                    form.dns.clone(),
                    error_for(Field::Dns),
                    320.,
                ),
                field_row(
                    "Real-address domains",
                    "Answered with real addresses instead of stand-ins (*.local, games, corporate names).",
                    form.fake_ip_filter.clone(),
                    error_for(Field::FakeIpFilter),
                    320.,
                ),
                field_row(
                    "MTU",
                    "Lower it (1400, 1280) if large pages or downloads stall.",
                    form.mtu.clone(),
                    error_for(Field::Mtu),
                    100.,
                ),
            ],
        );

        let developer = section(
            "Developer",
            "Inspect connection events and errors.",
            vec![
                switch_row(
                    "dev-mode",
                    "Show logs",
                    "The log panel under the main view (Developer Mode).",
                    self.store.dev_mode,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.set_dev_mode(!this.store.dev_mode, cx)),
                ),
                row(
                    "Core log level",
                    "How much the proxy core writes to the logs.",
                    div().w(px(320.)).max_w_full().child(segmented(
                        "settings-log-level",
                        LogLevel::ALL
                            .into_iter()
                            .map(|level| {
                                (
                                    level.label(),
                                    core.log_level == level,
                                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.update_core(|c| c.log_level = level, cx)
                                    }),
                                )
                            })
                            .collect(),
                    ))
                    .into_any_element(),
                ),
            ],
        );

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(
                layout::scroll_body("settings")
                    .child(
                        div()
                            .w_full()
                            .max_w(px(760.))
                            .flex()
                            .flex_col()
                            .gap(px(24.))
                            .children(pending)
                            .child(self.appearance_section(cx))
                            .child(self.startup_section(cx))
                            .child(mode)
                            .child(local)
                            .child(servers)
                            .child(core_section)
                            .child(dns)
                            .child(developer),
                    ),
            )
            .into_any_element()
    }
}

fn section(title: &'static str, about: &'static str, rows: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(layout::hint(about)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(px(12.))
                .bg(color(theme::SURFACE))
                .border_1()
                .border_color(color(theme::BORDER))
                .children(rows.into_iter().enumerate().map(|(i, row)| {
                    div()
                        .when(i > 0, |r| r.border_t_1().border_color(color(theme::BORDER)))
                        .child(row)
                })),
        )
        .into_any_element()
}

fn row_owned(title: &'static str, about: String, control: AnyElement) -> AnyElement {
    row_inner(title, about.into(), control)
}

fn switch_row_owned(
    id: &'static str,
    title: &'static str,
    about: String,
    on: bool,
    listener: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    row_owned(title, about, switch(id, on, listener))
}

/// A label and explanation on the left, a control on the right.
fn row(title: &'static str, about: &'static str, control: AnyElement) -> AnyElement {
    row_inner(title, about.into(), control)
}

/// When the window is too narrow for both side by side, the control wraps
/// under the text (left-aligned) instead of squeezing it.
fn row_inner(title: &'static str, about: gpui::SharedString, control: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(20.))
        .gap_y(px(10.))
        .px(px(16.))
        .py(px(14.))
        .child(
            div()
                .flex_grow()
                .flex_shrink()
                .flex_basis(px(260.))
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(title))
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(color(theme::MUTED))
                        .child(about),
                ),
        )
        .child(div().flex_shrink_0().max_w_full().child(control))
        .into_any_element()
}

fn field_row(
    title: &'static str,
    about: &'static str,
    input: Entity<TextInput>,
    error: Option<String>,
    width: f32,
) -> AnyElement {
    row(
        title,
        about,
        div()
            .w(px(width))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(input)
            .when_some(error, |f, e| {
                f.child(div().text_size(px(11.5)).text_color(color(theme::DANGER)).child(e))
            })
            .into_any_element(),
    )
}

fn switch_row(
    id: &'static str,
    title: &'static str,
    about: &'static str,
    on: bool,
    listener: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    row(title, about, switch(id, on, listener))
}
