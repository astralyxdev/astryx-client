//! Block checker: asks cheburcheck.ru whether a domain or IP is on the
//! blocklists (its free `/check` method), for something typed, your own
//! address, the address you leave from when connected, or the server.

use std::time::Duration;

use gpui::{AnyElement, ClickEvent, Context, Entity, FontWeight, Hsla, Window, div, prelude::*, px};
use serde_json::Value;

use super::AstryxApp;
use super::tools::lookup;
use crate::log;
use crate::theme::{self, color};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{ButtonKind, Icon, button, caption, icon, icon_text_button};

const API: &str = "https://cheburcheck.ru/api/v1/check";

pub struct BlockCheck {
    pub input: Entity<TextInput>,
    pub checking: Option<String>,
    /// What was checked (as asked), and what came back.
    pub result: Option<(String, Result<Value, String>)>,
}

impl BlockCheck {
    pub fn new(window: &mut Window, cx: &mut Context<AstryxApp>) -> Self {
        let input = cx.new(|cx| TextInput::new("Domain or IP, e.g. youtube.com or 1.2.3.4", cx));
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| match event {
            InputEvent::Submit => {
                let target = input.read(cx).text().trim().to_string();
                this.check_blocked(Target::Typed(target), cx);
            }
            InputEvent::ContextMenu(position) => this.input_menu(input.clone(), *position, cx),
            _ => {}
        })
        .detach();
        BlockCheck {
            input,
            checking: None,
            result: None,
        }
    }
}

#[derive(Clone)]
pub enum Target {
    Typed(String),
    /// Your own address (asked of the IP service directly).
    MyIp,
    /// The address you leave from, through Astryx.
    ConnectionIp,
    /// The server's own address.
    Server(String),
}

/// Blocking: cheburcheck's verdict for a domain, IP, CIDR or ASN.
fn check(target: &str) -> Result<Value, String> {
    let mut url = url::Url::parse(API).map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("target", target);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into();
    let mut response = agent
        .get(url.as_str())
        .header("Accept", "application/json")
        .header("User-Agent", concat!("Astryx/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|e| e.to_string())?;
    let body = response.body_mut().read_to_string().map_err(|e| e.to_string())?;
    serde_json::from_str(&body).map_err(|_| "cheburcheck answered something unexpected".to_string())
}

impl AstryxApp {
    pub(super) fn check_blocked(&mut self, target: Target, cx: &mut Context<Self>) {
        if self.block_check.checking.is_some() {
            return;
        }
        let port = self.is_connected().then(|| self.proxy_port()).flatten();
        let tun = self.connected_via_tun();
        let label = match &target {
            Target::Typed(t) if t.is_empty() => return,
            Target::Typed(t) => t.clone(),
            Target::MyIp => "your IP".into(),
            Target::ConnectionIp => "your connection's IP".into(),
            Target::Server(host) => host.clone(),
        };
        self.block_check.checking = Some(label.clone());
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            // Which address to check: typed, or found out first.
            let address = match target {
                Target::Typed(t) | Target::Server(t) => t,
                Target::MyIp if tun => {
                    return Err("While TUN is on, every request goes through Astryx: disconnect to see your own IP.".into());
                }
                Target::MyIp => lookup(None)?.ip,
                Target::ConnectionIp => match port {
                    Some(port) => lookup(Some(port))?.ip,
                    None => return Err("Not connected".into()),
                },
            };
            check(&address).map(|value| (address, value))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                let (asked, result) = match result {
                    Ok((address, value)) => {
                        let blocked = value.get("blocked").and_then(Value::as_bool).unwrap_or(false);
                        log::info("tools", format!("block check {address}: {}", if blocked { "blocked" } else { "not blocked" }));
                        (address, Ok(value))
                    }
                    Err(e) => (label, Err(e)),
                };
                this.block_check.checking = None;
                this.block_check.result = Some((asked, result));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_block_check(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.block_check;
        let connected = self.is_connected();
        let server = self
            .tunnel
            .server
            .clone()
            .filter(|_| connected)
            .or_else(|| self.selected_server().cloned());
        let busy = state.checking.is_some();
        let quick = |id: &'static str, label: String, glyph: Icon, target: Option<Target>, cx: &mut Context<Self>| {
            let enabled = target.is_some() && !busy;
            let button = icon_text_button(id, glyph, label, ButtonKind::Secondary);
            match target {
                Some(target) if enabled => button
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.check_blocked(target.clone(), cx)))
                    .into_any_element(),
                _ => button.opacity(0.4).cursor_default().into_any_element(),
            }
        };
        let quick_buttons = vec![
            quick("check-my-ip", "My IP".into(), Icon::Globe, Some(Target::MyIp), cx),
            quick(
                "check-connection-ip",
                "Connection IP".into(),
                Icon::Zap,
                connected.then_some(Target::ConnectionIp),
                cx,
            ),
            quick(
                "check-server",
                match &server {
                    Some(s) => format!("Server {}", s.host),
                    None => "Server".into(),
                },
                Icon::Server,
                server.map(|s| Target::Server(s.host)),
                cx,
            ),
        ];

        let header = div()
            .id("block-check-header")
            .on_click(super::titlebar_double_click)
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .px(px(super::CONTENT_PADDING))
            .pt(px(24.))
            .pb(px(20.))
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(div().text_size(px(21.)).font_weight(FontWeight::SEMIBOLD).child("Block checker"))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(color(theme::MUTED))
                    .child("Is a domain or IP on Russia's blocklists? Checked with cheburcheck.ru."),
            );

        let result = match (&state.checking, &state.result) {
            (Some(what), _) => div()
                .text_color(color(theme::MUTED))
                .child(format!("Checking {what}…"))
                .into_any_element(),
            (None, Some((asked, Ok(value)))) => render_verdict(asked, value),
            (None, Some((asked, Err(error)))) => div()
                .px(px(14.))
                .py(px(12.))
                .rounded(px(10.))
                .border_1()
                .border_color(color(theme::DANGER).opacity(0.35))
                .bg(color(theme::DANGER).opacity(0.06))
                .text_size(px(12.5))
                .text_color(color(theme::DANGER))
                .child(format!("Couldn't check {asked}: {error}"))
                .into_any_element(),
            (None, None) => div()
                .text_color(color(theme::SUBTLE))
                .child("Type a domain or IP, or pick one of the addresses above.")
                .into_any_element(),
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("block-check")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(super::CONTENT_PADDING))
                    .pt(px(22.))
                    .pb(px(super::CONTENT_PADDING))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().child(state.input.clone()))
                            .child({
                                let check = button("block-check-go", "Check", ButtonKind::Primary).h(px(38.)).px_4();
                                if busy {
                                    check.opacity(0.4).cursor_default()
                                } else {
                                    check.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        let target = this.block_check.input.read(cx).text().trim().to_string();
                                        this.check_blocked(Target::Typed(target), cx);
                                    }))
                                }
                            }),
                    )
                    .child(div().flex().flex_wrap().gap(px(6.)).children(quick_buttons))
                    .child(result),
            )
            .into_any_element()
    }
}

/// The verdict card: blocked or not, and what cheburcheck knows.
fn render_verdict(asked: &str, value: &Value) -> AnyElement {
    let blocked = value.get("blocked").and_then(Value::as_bool).unwrap_or(false);
    let target = value.get("target").and_then(Value::as_str).unwrap_or(asked);
    let kind = value.get("target_type").and_then(Value::as_str).unwrap_or_default();
    let tint: Hsla = if blocked { color(theme::DANGER) } else { color(theme::ACCENT) };

    let mut facts: Vec<(&str, String)> = Vec::new();
    let list = |key: &str| -> Option<String> {
        let items: Vec<String> = value.get(key)?.as_array()?.iter().map(short).filter(|s| !s.is_empty()).collect();
        (!items.is_empty()).then(|| items.join(", "))
    };
    if let Some(ips) = list("ips") {
        facts.push(("Addresses", ips));
    }
    if let Some(names) = list("reverse_lookup") {
        facts.push(("Reverse DNS", names));
    }
    if let Some(subnets) = list("blocked_subnets") {
        facts.push(("Blocked subnets", subnets));
    }
    if let Some(entry) = value.get("rkn_domain").filter(|v| !v.is_null()) {
        facts.push(("Registry entry", short(entry)));
    }
    if let Some(location) = value.pointer("/geo/location").and_then(Value::as_str) {
        facts.push(("Location", location.to_string()));
    }
    let owner: Vec<&str> = ["/geo/organisation", "/geo/asn"]
        .iter()
        .filter_map(|p| value.pointer(p).and_then(Value::as_str))
        .collect();
    if !owner.is_empty() {
        facts.push(("Network", owner.join(" · ")));
    } else if let Some(asn) = value.get("asn_info").filter(|v| !v.is_null()) {
        facts.push(("Network", short(asn)));
    }
    if let Some(cdn) = value.get("cdn_providers").and_then(Value::as_object).filter(|m| !m.is_empty()) {
        facts.push(("CDN", cdn.keys().cloned().collect::<Vec<_>>().join(", ")));
    }
    if let Some(whitelist) = value.get("whitelist").filter(|v| !v.is_null() && v.as_bool() != Some(false)) {
        facts.push(("Exception", short(whitelist)));
    }
    let complaints: u64 = value
        .get("complaints")
        .and_then(Value::as_array)
        .map(|days| days.iter().filter_map(|d| d.get("count").and_then(Value::as_u64)).sum())
        .unwrap_or(0);
    if complaints > 0 {
        facts.push(("Complaints", format!("{complaints} recently reported as not working")));
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .p(px(16.))
        .rounded(px(12.))
        .bg(color(theme::SURFACE))
        .border_1()
        .border_color(tint.opacity(0.45))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(icon(if blocked { Icon::Alert } else { Icon::Check }, 18.).text_color(tint))
                .child(
                    div()
                        .text_size(px(17.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tint)
                        .child(if blocked { "Blocked" } else { "Not blocked" }),
                )
                .child(div().flex_1())
                .child(caption(kind.to_uppercase())),
        )
        .child(
            div()
                .font_family(theme::MONO)
                .text_size(px(14.))
                .child(target.to_string()),
        )
        .children(facts.into_iter().map(|(label, text)| {
            div()
                .flex()
                .gap(px(12.))
                .child(
                    div()
                        .w(px(120.))
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(color(theme::SUBTLE))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .line_height(px(18.))
                        .child(text),
                )
        }))
        .into_any_element()
}

/// A JSON value in a few words.
fn short(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Object(map) => map
            .iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| format!("{k}: {}", short(v)))
            .collect::<Vec<_>>()
            .join(" · "),
        Value::Array(items) => items.iter().map(short).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}
