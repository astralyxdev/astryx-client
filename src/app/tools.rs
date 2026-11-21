//! Tools in the sidebar. The first: Check my IP, which asks an IP service
//! what it sees, once directly and once through Astryx.

use std::time::{Duration, Instant};

use gpui::{AnyElement, ClickEvent, Context, FontWeight, SharedString, div, prelude::*, px};
use serde::Deserialize;

use super::{AstryxApp, CONTENT_PADDING, Source};
use crate::log;
use crate::theme::{self, color};
use crate::ui::{ButtonKind, Icon, caption, icon, icon_text_button};

#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    MyIp,
    BlockCheck,
}

impl Tool {
    pub const ALL: [Tool; 2] = [Tool::MyIp, Tool::BlockCheck];

    pub fn label(self) -> &'static str {
        match self {
            Tool::MyIp => "Check my IP",
            Tool::BlockCheck => "Block checker",
        }
    }

    fn glyph(self) -> Icon {
        match self {
            Tool::MyIp => Icon::Globe,
            Tool::BlockCheck => Icon::Search,
        }
    }
}

/// What an IP service saw.
#[derive(Clone, Debug, Deserialize)]
pub struct IpInfo {
    pub ip: String,
    pub city: Option<String>,
    pub region: Option<String>,
    pub country: Option<String>,
    /// The network's owner, e.g. "AS13335 Cloudflare, Inc.".
    pub org: Option<String>,
    #[serde(skip)]
    pub millis: u128,
}

#[derive(Default)]
pub struct MyIp {
    pub checking: bool,
    /// Checked while TUN carried everything: no direct check was possible.
    pub tun: bool,
    pub direct: Option<Result<IpInfo, String>>,
    /// None while not connected.
    pub through: Option<Result<IpInfo, String>>,
}

/// Blocking: asks ipinfo.io, directly or through the local proxy port.
pub(super) fn lookup(proxy_port: Option<u16>) -> Result<IpInfo, String> {
    let mut config = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(12)));
    config = match proxy_port {
        Some(port) => config.proxy(Some(
            ureq::Proxy::new(&format!("http://127.0.0.1:{port}")).map_err(|e| e.to_string())?,
        )),
        None => config.proxy(None),
    };
    let agent: ureq::Agent = config.build().into();
    let started = Instant::now();
    let mut response = agent
        .get("https://ipinfo.io/json")
        .header("Accept", "application/json")
        .call()
        .map_err(|e| e.to_string())?;
    let body = response.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let mut info: IpInfo = serde_json::from_str(&body).map_err(|_| "unexpected answer".to_string())?;
    info.millis = started.elapsed().as_millis();
    Ok(info)
}

/// 🇳🇱 for "NL".
fn flag(country: &str) -> String {
    country
        .chars()
        .filter(char::is_ascii_alphabetic)
        .filter_map(|c| char::from_u32(0x1F1E6 + (c.to_ascii_uppercase() as u32 - 'A' as u32)))
        .collect()
}

impl AstryxApp {
    pub(super) fn open_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.source = Source::Tool(tool);
        if tool == Tool::MyIp && !self.my_ip.checking {
            self.check_my_ip(cx);
        }
        cx.notify();
    }

    pub(super) fn check_my_ip(&mut self, cx: &mut Context<Self>) {
        self.my_ip.checking = true;
        let port = self.is_connected().then(|| self.proxy_port()).flatten();
        // Under TUN even a "direct" request is captured, so it would only
        // repeat the other check.
        let tun = self.connected_via_tun();
        self.my_ip.tun = tun;
        cx.notify();
        let direct = cx.background_executor().spawn(async move {
            if tun {
                Err("TUN sends every request through Astryx, so a direct check isn't possible while connected.".to_string())
            } else {
                lookup(None)
            }
        });
        let through = cx.background_executor().spawn(async move { port.map(|p| lookup(Some(p))) });
        cx.spawn(async move |this, cx| {
            let (direct, through) = (direct.await, through.await);
            this.update(cx, |this, cx| {
                match (&direct, &through) {
                    (Ok(d), Some(Ok(t))) => log::info("tools", format!("my IP: {} directly, {} through Astryx", d.ip, t.ip)),
                    (Ok(d), None) => log::info("tools", format!("my IP: {} (not connected)", d.ip)),
                    _ => log::warn("tools", "my IP check didn't fully succeed"),
                }
                this.my_ip = MyIp {
                    checking: false,
                    tun,
                    direct: Some(direct),
                    through,
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_tools_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items: Vec<AnyElement> = if self.collapsed_tools {
            Vec::new()
        } else {
            Tool::ALL
                .into_iter()
                .map(|tool| {
                    let selected = self.source == Source::Tool(tool);
                    div()
                        .id(SharedString::from(format!("tool-{}", tool.label())))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(32.))
                        .px(px(10.))
                        .rounded(px(7.))
                        .cursor_pointer()
                        .when(selected, |item| item.bg(color(theme::RAISED)))
                        .when(!selected, |item| item.hover(|s| s.bg(color(theme::HOVER))))
                        .child(icon(tool.glyph(), 15.).text_color(if selected {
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
                                .child(tool.label()),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_tool(tool, cx)))
                        .into_any_element()
                })
                .collect()
        };
        div()
            .flex()
            .flex_col()
            .child(super::section_header(
                "tools-heading",
                "TOOLS",
                self.collapsed_tools,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.collapsed_tools = !this.collapsed_tools;
                    cx.notify();
                }),
            ))
            .child(div().flex().flex_col().gap(px(2.)).children(items))
    }

    pub(super) fn render_tool(&self, tool: Tool, cx: &mut Context<Self>) -> AnyElement {
        match tool {
            Tool::MyIp => self.render_my_ip(cx),
            Tool::BlockCheck => self.render_block_check(cx),
        }
    }

    fn render_my_ip(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.my_ip;
        let connected = self.is_connected();
        let verdict = match (&state.direct, &state.through) {
            (_, Some(Ok(t))) if state.tun => Some((
                true,
                format!("Every app's traffic goes through Astryx (TUN). Websites see {}.", t.ip),
            )),
            (Some(Ok(d)), Some(Ok(t))) if d.ip != t.ip => Some((
                true,
                format!("Through Astryx, websites see {} instead of your own address.", t.ip),
            )),
            (Some(Ok(_)), Some(Ok(_))) => Some((
                false,
                "Both checks see the same address: traffic isn't leaving through the server.".to_string(),
            )),
            _ => None,
        };
        let header = div()
            .id("tool-header")
            .on_click(super::titlebar_double_click)
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_4()
            .px(px(CONTENT_PADDING))
            .pt(px(24.))
            .pb(px(20.))
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(div().text_size(px(21.)).font_weight(FontWeight::SEMIBOLD).child("Check my IP"))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color(theme::MUTED))
                            .child("What websites see, asked of ipinfo.io: directly, and through Astryx."),
                    ),
            )
            .child(
                icon_text_button(
                    "check-again",
                    Icon::Refresh,
                    if state.checking { "Checking…" } else { "Check again" },
                    ButtonKind::Secondary,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if !this.my_ip.checking {
                        this.check_my_ip(cx);
                    }
                })),
            );

        let through = if connected || state.through.is_some() {
            state.through.as_ref()
        } else {
            None
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("my-ip")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(CONTENT_PADDING))
                    .pt(px(22.))
                    .pb(px(CONTENT_PADDING))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(
                        div()
                            .grid()
                            .grid_cols(2)
                            .gap(px(12.))
                            .child(ip_card("Without Astryx", Icon::Globe, state.direct.as_ref(), state.checking, None))
                            .child(ip_card(
                                "Through Astryx",
                                Icon::Zap,
                                through,
                                state.checking && connected,
                                (!connected && through.is_none()).then_some("Not connected. Connect to a server to compare."),
                            )),
                    )
                    .when_some(verdict, |page, (good, text)| {
                        page.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .px(px(14.))
                                .py(px(11.))
                                .rounded(px(10.))
                                .border_1()
                                .border_color(if good {
                                    color(theme::ACCENT).opacity(0.35)
                                } else {
                                    color(theme::DANGER).opacity(0.35)
                                })
                                .bg(if good {
                                    color(theme::ACCENT).opacity(0.06)
                                } else {
                                    color(theme::DANGER).opacity(0.06)
                                })
                                .child(
                                    icon(if good { Icon::Check } else { Icon::Alert }, 14.).text_color(if good {
                                        color(theme::ACCENT)
                                    } else {
                                        color(theme::DANGER)
                                    }),
                                )
                                .child(div().text_size(px(12.5)).child(text)),
                        )
                    })
                    .when(!state.tun, |page| {
                        page.child(caption(
                            "As a system proxy, browsers can still reveal your own address through WebRTC or QUIC. TUN mode covers that.",
                        ))
                    }),
            )
            .into_any_element()
    }
}

/// One side of the comparison.
fn ip_card(
    title: &'static str,
    glyph: Icon,
    result: Option<&Result<IpInfo, String>>,
    checking: bool,
    empty: Option<&'static str>,
) -> AnyElement {
    let body: AnyElement = match (result, checking) {
        (_, true) => div()
            .text_color(color(theme::MUTED))
            .child("Checking…")
            .into_any_element(),
        (Some(Ok(info)), false) => {
            let place: Vec<&str> = [info.city.as_deref(), info.region.as_deref(), info.country.as_deref()]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .collect();
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .when_some(info.country.as_deref().map(flag), |row, flag| {
                            row.child(div().text_size(px(22.)).child(flag))
                        })
                        .child(
                            div()
                                .font_family(theme::MONO)
                                .text_size(px(19.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(info.ip.clone()),
                        ),
                )
                .child(div().text_color(color(theme::MUTED)).child(place.join(", ")))
                .when_some(info.org.clone(), |col, org| {
                    col.child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(color(theme::SUBTLE))
                            .child(org),
                    )
                })
                .child(caption(format!("{} ms", info.millis)))
                .into_any_element()
        }
        (Some(Err(error)), false) => div()
            .text_size(px(12.5))
            .text_color(color(theme::DANGER))
            .child(format!("Couldn't check: {error}"))
            .into_any_element(),
        (None, false) => div()
            .text_color(color(theme::SUBTLE))
            .child(empty.unwrap_or("Not checked yet."))
            .into_any_element(),
    };
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .p(px(16.))
        .min_h(px(150.))
        .rounded(px(12.))
        .bg(color(theme::SURFACE))
        .border_1()
        .border_color(color(theme::BORDER))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(icon(glyph, 13.))
                .child(caption(title.to_uppercase())),
        )
        .child(body)
        .into_any_element()
}
