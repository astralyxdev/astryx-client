//! Build a normal client link from a provider's connection details.
//! This form never uses the address for SSH.
use gpui::{AnyElement, ClickEvent, Context, Entity, Focusable, FontWeight, Window, div, prelude::*, px};
use gpui_kit::controls::segmented;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use super::{AstryxApp, layout};
use crate::proxy::link::{self, Connection, Protocol};
use crate::ui::text_input::{InputEvent, TextInput};

const TYPES: [(Protocol, &str); 5] = [
    (Protocol::Socks, "SOCKS5"),
    (Protocol::Http, "HTTP"),
    (Protocol::Https, "HTTPS"),
    (Protocol::Vless, "VLESS"),
    (Protocol::Trojan, "Trojan"),
];

pub(super) struct Details {
    pub active: bool,
    kind: Protocol,
    name: Entity<TextInput>,
    pub host: Entity<TextInput>,
    port: Entity<TextInput>,
    username: Entity<TextInput>,
    secret: Entity<TextInput>,
    sni: Entity<TextInput>,
}

impl Details {
    pub fn new(window: &mut Window, cx: &mut Context<AstryxApp>) -> Self {
        let mut field = |hint: &'static str, password: bool| {
            let input = cx.new(|cx| {
                let input = TextInput::new(hint, cx).tab_stop();
                if password { input.password() } else { input }
            });
            cx.subscribe_in(
                &input,
                window,
                |app, input, event: &InputEvent, window, cx| match event {
                    InputEvent::Changed => {
                        app.add_error = None;
                        cx.notify();
                    }
                    InputEvent::Submit => window.focus_next(),
                    InputEvent::Cancel => app.close_add(window, cx),
                    InputEvent::ContextMenu(position) => app.input_menu(input.clone(), *position, cx),
                },
            )
            .detach();
            input
        };
        Self {
            active: false,
            kind: Protocol::Socks,
            name: field("Optional", false),
            host: field("vpn.example.org", false),
            port: field("1080", false),
            username: field("Optional", false),
            secret: field("Optional", true),
            sni: field("Same as hostname", false),
        }
    }

    pub fn clear(&mut self, cx: &mut Context<AstryxApp>) {
        self.active = false;
        for input in [
            &self.name,
            &self.host,
            &self.port,
            &self.username,
            &self.secret,
            &self.sni,
        ] {
            input.update(cx, |f, cx| f.clear(cx));
        }
    }

    pub fn connection(&self, cx: &Context<AstryxApp>) -> Result<Connection, String> {
        let text = |e: &Entity<TextInput>| e.read(cx).text().trim().to_owned();
        let kind = self.kind;
        let port = text(&self.port);
        let port = if port.is_empty() {
            default_port(kind)
        } else {
            port.parse::<u16>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("Enter a port from 1 to 65535.")?
        };
        let host = address(&text(&self.host))?;
        let secret = self.secret.read(cx).text();
        let user = text(&self.username);
        let sni = text(&self.sni);
        let name = text(&self.name);
        client_link(kind, &host, port, &user, secret, &sni, &name)
    }
}

fn default_port(kind: Protocol) -> u16 {
    match kind {
        Protocol::Socks => 1080,
        Protocol::Http => 8080,
        _ => 443,
    }
}

fn address(text: &str) -> Result<String, String> {
    let bad = "Enter a hostname or IP address without a scheme, port or path.";
    if let Ok(ip) = text.parse::<std::net::Ipv6Addr>() {
        return Ok(format!("[{ip}]"));
    }
    if text.contains('%') || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(bad.into());
    }
    let host = url::Host::parse(text).map_err(|_| bad)?;
    if let url::Host::Domain(domain) = &host
        && (domain.len() > 253
            || domain.trim_end_matches('.').split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }))
    {
        return Err(bad.into());
    }
    Ok(host.to_string())
}

fn client_link(
    kind: Protocol,
    host: &str,
    port: u16,
    user: &str,
    secret: &str,
    sni: &str,
    name: &str,
) -> Result<Connection, String> {
    let encode = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    let scheme = kind.label().to_ascii_lowercase();
    let mut query = String::new();
    if secret.chars().any(char::is_control) {
        return Err("The credential contains a line break or control character.".into());
    }
    let auth = match kind {
        Protocol::Vless | Protocol::Trojan => {
            if kind == Protocol::Vless && uuid::Uuid::parse_str(secret).is_err() {
                return Err("Enter a valid VLESS user ID (UUID).".into());
            }
            if secret.is_empty() {
                return Err("Enter the server password.".into());
            }
            query.push_str("?type=tcp&security=tls");
            if !sni.is_empty() {
                query.push_str("&sni=");
                query.push_str(&address(sni)?);
            }
            format!("{}@", encode(secret))
        }
        Protocol::Socks | Protocol::Http | Protocol::Https => {
            if user.is_empty() && secret.is_empty() {
                String::new()
            } else if user.is_empty() || secret.is_empty() {
                return Err("Enter both username and password, or leave both empty.".into());
            } else {
                format!("{}:{}@", encode(user), encode(secret))
            }
        }
        _ => return Err("Use a share link for this protocol.".into()),
    };
    // A fragment also distinguishes an unauthenticated HTTP proxy from a subscription.
    let name = if name.is_empty() {
        format!("{host}:{port}")
    } else {
        name.into()
    };
    link::parse_link(&format!("{scheme}://{auth}{host}:{port}{query}#{}", encode(&name)))
}

impl AstryxApp {
    pub(super) fn set_entry_mode(&mut self, manual: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.details.active = manual;
        self.add_error = None;
        let field = if manual { &self.details.host } else { &self.input };
        window.focus(&field.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn render_details(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let details = &self.details;
        let kind = details.kind;
        let tls = matches!(kind, Protocol::Vless | Protocol::Trojan);
        let options = TYPES
            .into_iter()
            .map(|(protocol, label)| {
                (
                    label,
                    kind == protocol,
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.details.kind == protocol {
                            return;
                        }
                        this.details.kind = protocol;
                        this.details.secret.update(cx, |f, cx| {
                            f.clear(cx);
                            f.set_placeholder(
                                match protocol {
                                    Protocol::Vless => "UUID",
                                    Protocol::Trojan => "Password",
                                    _ => "Optional",
                                },
                                cx,
                            );
                        });
                        this.details
                            .port
                            .update(cx, |f, cx| f.set_placeholder(default_port(protocol).to_string(), cx));
                        this.add_error = None;
                        cx.notify();
                    }),
                )
            })
            .collect();
        let field = |label: &'static str, input: &Entity<TextInput>| {
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(6.))
                .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).child(label))
                .child(input.clone())
        };
        div()
            .flex()
            .flex_col()
            .gap(px(if compact { 8. } else { 14. }))
            .child(segmented("protocol", options))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(field("Hostname or IP", &details.host).flex_1())
                    .child(field("Port", &details.port).w(px(90.)))
                    .when(compact, |s| s.child(field("Display name", &details.name).w(px(148.)))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .when(!tls, |s| s.child(field("Username", &details.username).flex_1()))
                    .child(
                        field(
                            if kind == Protocol::Vless { "User ID" } else { "Password" },
                            &details.secret,
                        )
                        .flex_1(),
                    )
                    .when(tls, |s| s.child(field("Server name (SNI)", &details.sni).flex_1())),
            )
            .when(!compact, |s| s.child(field("Display name", &details.name)))
            .child(layout::hint(if tls {
                "Uses TCP with TLS. For REALITY or other transports, import a share link or Xray client file."
            } else {
                "Leave both credentials empty if your proxy does not require authentication."
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::outbound::{Outbound, outbound};

    #[test]
    fn manual_addresses_cannot_inject_url_components() {
        for bad in [
            "",
            "http://example.org",
            "x:99",
            "a@b",
            "x?y",
            "x#abc",
            "x%2fy",
            "a b",
            "a\tb",
        ] {
            assert!(address(bad).is_err(), "{bad}");
        }
        assert_eq!(address("2001:db8::1").unwrap(), "[2001:db8::1]");
        assert_eq!(address("VPN.Example.org").unwrap(), "vpn.example.org");
    }

    #[test]
    fn tls_clients_keep_their_user_id_password_and_server_name() {
        for (kind, secret) in [
            (Protocol::Vless, "d32ee5df-04ac-48fd-8060-5ee7229bdc44"),
            (Protocol::Trojan, "p@ss%:? #"),
        ] {
            let client = client_link(kind, "192.0.2.1", 443, "", secret, "vpn.example", "Remote").unwrap();
            let config = crate::proxy::xcore_config::outbound(&client.uri, "proxy").unwrap();
            assert_eq!(config["streamSettings"]["security"], "tls");
            assert_eq!(config["streamSettings"]["tlsSettings"]["serverName"], "vpn.example");
            let field = if kind == Protocol::Vless {
                &config["settings"]["vnext"][0]["users"][0]["id"]
            } else {
                &config["settings"]["servers"][0]["password"]
            };
            assert_eq!(field, secret);
        }
    }

    #[test]
    fn proxy_credentials_and_name_round_trip() {
        for kind in [Protocol::Http, Protocol::Https, Protocol::Socks] {
            let c = client_link(kind, "[2001:db8::1]", 443, "us@r", "p% #/?:é", "", "Work #1").unwrap();
            assert!(!link::is_subscription_url(&c.uri));
            assert_eq!(c.name, "Work #1");
            assert_eq!(c.endpoint(), "[2001:db8::1]:443");
            match outbound(&c).unwrap() {
                Outbound::Http(h) => {
                    assert_eq!(h.username.as_deref(), Some("us@r"));
                    assert_eq!(h.password.as_deref(), Some("p% #/?:é"));
                }
                Outbound::Core(v) => assert_eq!(v["password"], "p% #/?:é"),
                _ => panic!(),
            }
        }
        let http = client_link(Protocol::Http, "vpn.example", 80, "", "", "", "").unwrap();
        assert!(!link::is_subscription_url(&http.uri));
        assert!(client_link(Protocol::Vless, "vpn.example", 443, "", "bad", "", "").is_err());
    }
}
