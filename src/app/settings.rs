//! Settings: how traffic is captured (TUN or system proxy), the network
//! helper, the local proxy, server overrides, DNS and TUN details, and the
//! developer options. Opened from the button at the bottom of the sidebar.

use gpui::{AnyElement, ClickEvent, Context, Entity, FontWeight, Window, div, prelude::*, px};

use super::rules::segmented;
use super::{AstryxApp, CONTENT_PADDING, Source};
use crate::log;
use crate::proxy::settings::{CoreSettings, LogLevel, Override, parse_list};
use crate::theme::{self, color};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{ButtonKind, Icon, button, caption, icon, icon_text_button};

/// The text fields of the Settings page.
pub struct SettingsForm {
    port: Entity<TextInput>,
    dns: Entity<TextInput>,
    fake_ip_filter: Entity<TextInput>,
    mtu: Entity<TextInput>,
    /// Why the last typed value wasn't taken, per field.
    error: Option<(Field, String)>,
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
        }
    }
}

impl AstryxApp {
    pub(super) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.source = Source::Settings;
        self.check_helper(cx);
        cx.notify();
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
                div()
                    .id("settings-button")
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(selected, |item| item.bg(color(theme::RAISED)))
                    .when(!selected, |item| item.hover(|s| s.bg(color(theme::HOVER))))
                    .child(icon(Icon::Settings, 15.).text_color(if selected {
                        color(theme::ACCENT)
                    } else {
                        color(theme::MUTED)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .text_color(if selected {
                                color(theme::TEXT)
                            } else {
                                color(theme::TEXT).opacity(0.72)
                            })
                            .child("Settings"),
                    )
                    .child(
                        div()
                            .font_family(theme::MONO)
                            .text_size(px(10.))
                            .text_color(color(theme::SUBTLE))
                            .child(if self.uses_tun() { "TUN" } else { "PROXY" }),
                    )
                    .when(attention, |row| {
                        row.child(div().size(px(7.)).rounded_full().bg(dot))
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_settings(cx))),
            )
    }

    pub(super) fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let core = &self.store.core;
        let tun = self.store.tun_mode;
        let form = &self.settings_form;
        let error_for = |which: Field| form.error.as_ref().filter(|(f, _)| *f == which).map(|(_, e)| e.clone());

        let header = div()
            .id("settings-header")
            .on_click(super::titlebar_double_click)
            .flex_shrink_0()
            .flex()
            .items_end()
            .gap(px(12.))
            .px(px(CONTENT_PADDING))
            .pt(px(24.))
            .pb(px(20.))
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(div().text_size(px(21.)).font_weight(FontWeight::SEMIBOLD).child("Settings"))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color(theme::MUTED))
                            .child("Saved as you change them. A connection picks them up when it reconnects."),
                    ),
            )
            .child(
                button("settings-reset", "Reset to defaults", ButtonKind::Secondary)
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
                .bg(color(theme::ACCENT).opacity(0.08))
                .border_1()
                .border_color(color(theme::ACCENT).opacity(0.35))
                .child(icon(Icon::Refresh, 14.).text_color(color(theme::ACCENT)))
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
            "How Astryx takes traffic from your apps.",
            vec![
                row(
                    "Mode",
                    if tun {
                        "TUN: every app, UDP included, through the network helper."
                    } else {
                        "System proxy: apps that follow macOS proxy settings."
                    },
                    div()
                        .w(px(260.))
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
            "The HTTP and SOCKS5 port the core opens on this Mac.",
            vec![
                field_row(
                    "Port",
                    "Empty picks a free port each time. Set one to point other apps at it.",
                    form.port.clone(),
                    error_for(Field::Port),
                    140.,
                ),
                switch_row(
                    "allow-lan",
                    "Allow other devices",
                    "Phones and computers on your network can use this Mac's port.",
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
            div().w(px(260.)).child(segmented(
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
            "Applied to every server, over what its link says.",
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

        let dns = section(
            "DNS and TUN",
            "Used while TUN is on: the core answers every app's DNS.",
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
            "For finding out why something doesn't connect.",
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
                    div().w(px(320.)).child(segmented(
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
                div()
                    .id("settings")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(CONTENT_PADDING))
                    .pt(px(22.))
                    .pb(px(CONTENT_PADDING))
                    .child(
                        div()
                            .max_w(px(760.))
                            .flex()
                            .flex_col()
                            .gap(px(26.))
                            .children(pending)
                            .child(mode)
                            .child(local)
                            .child(servers)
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
                .child(caption(title.to_uppercase()))
                .child(div().text_size(px(12.)).text_color(color(theme::SUBTLE)).child(about)),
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

/// A label and explanation on the left, a control on the right.
fn row(title: &'static str, about: &'static str, control: AnyElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(20.))
        .px(px(16.))
        .py(px(13.))
        .child(
            div()
                .flex_1()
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
        .child(div().flex_shrink_0().child(control))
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
    row(
        title,
        about,
        div()
            .id(id)
            .w(px(38.))
            .h(px(22.))
            .p(px(3.))
            .rounded_full()
            .cursor_pointer()
            .flex()
            .when(on, |s| s.justify_end().bg(color(theme::ACCENT)))
            .when(!on, |s| s.bg(color(theme::BORDER_STRONG)))
            .child(
                div()
                    .size(px(16.))
                    .rounded_full()
                    .bg(if on { color(theme::ON_ACCENT) } else { color(theme::TEXT) }),
            )
            .on_click(listener)
            .into_any_element(),
    )
}
