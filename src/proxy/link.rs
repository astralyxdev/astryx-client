//! Share links (`vless://`, `vmess://`, `ss://`, …): parsed into a
//! `Connection` that keeps the original link for the protocol engines.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Vless,
    Vmess,
    Trojan,
    Shadowsocks,
    Hysteria2,
    Tuic,
    Socks,
    Http,
    Https,
    WireGuard,
    AmneziaWg,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Protocol::Vless => "VLESS",
            Protocol::Vmess => "VMess",
            Protocol::Trojan => "Trojan",
            Protocol::Shadowsocks => "SS",
            Protocol::Hysteria2 => "HY2",
            Protocol::Tuic => "TUIC",
            Protocol::Socks => "SOCKS",
            Protocol::Http => "HTTP",
            Protocol::Https => "HTTPS",
            Protocol::WireGuard => "WG",
            Protocol::AmneziaWg => "AWG",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    /// Transport (`ws`, `grpc`, `xhttp`…) or, for Shadowsocks, the plugin.
    pub transport: Option<String>,
    /// `tls` / `reality`, or the cipher for Shadowsocks.
    pub security: Option<String>,
    pub uri: String,
    /// Share links for a group's selectable members, not its fallback.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    /// Native provider settings, absent on share links and older saved profiles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xray: Option<Box<super::xray_profile::Profile>>,
}

impl Connection {
    pub fn is_group(&self) -> bool {
        !self.members.is_empty()
    }

    pub fn endpoint(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// An `http(s)://` link is a subscription, unless it names nothing but a
/// server (credentials or a `#name`, and no path or query): then it's an
/// HTTP(S) proxy.
pub fn is_subscription_url(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")) && !is_http_proxy(token)
}

fn is_http_proxy(token: &str) -> bool {
    let Ok(url) = Url::parse(token.trim()) else {
        return false;
    };
    matches!(url.path(), "" | "/")
        && url.query().is_none()
        && (!url.username().is_empty() || url.fragment().is_some())
}

pub fn parse_link(link: &str) -> Result<Connection, String> {
    let link = link.trim();
    let (scheme, rest) = link.split_once("://").ok_or("not a link")?;
    let scheme = scheme.to_ascii_lowercase();
    let link = format!("{scheme}://{rest}");
    match scheme.as_str() {
        "vless" => standard(&link, Protocol::Vless),
        "trojan" => standard(&link, Protocol::Trojan),
        "hysteria2" | "hy2" => standard(&link, Protocol::Hysteria2),
        "tuic" => standard(&link, Protocol::Tuic),
        "socks" | "socks5" => standard(&link, Protocol::Socks),
        "http" => standard(&link, Protocol::Http),
        "https" => standard(&link, Protocol::Https),
        "vmess" => vmess(&link, rest),
        "ss" => shadowsocks(&link, rest),
        "wireguard" | "wg" => {
            let config = super::wireguard::Config::from_link(&link)?;
            let protocol = if config.is_amnezia() { Protocol::AmneziaWg } else { Protocol::WireGuard };
            let name = config.name.clone();
            Ok(connection(protocol, name, config.host.clone(), config.port, None, None, &config.to_link()))
        }
        other => Err(format!("unsupported protocol “{other}”")),
    }
}

/// Splits pasted text or a subscription body into links. Names in some
/// subscriptions contain raw spaces, so a piece without `://` belongs to
/// the link before it. Lines starting with `#` are metadata.
pub fn split_links(text: &str) -> Vec<String> {
    let text = text.trim();
    let decoded;
    let text = if !text.contains("://")
        && let Some(plain) = decode_base64(text)
    {
        decoded = plain;
        decoded.as_str()
    } else {
        text
    };
    let mut links: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let mut current: Option<String> = None;
        for token in line.split_whitespace() {
            if token.contains("://") {
                links.extend(current.take());
                current = Some(token.to_string());
            } else if let Some(link) = current.as_mut() {
                link.push(' ');
                link.push_str(token);
            }
        }
        links.extend(current);
    }
    links
}

pub fn decode_base64(text: &str) -> Option<String> {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let compact = compact.trim_end_matches('=');
    if compact.is_empty() {
        return None;
    }
    let bytes = STANDARD_NO_PAD
        .decode(compact)
        .or_else(|_| URL_SAFE_NO_PAD.decode(compact))
        .ok()?;
    String::from_utf8(bytes).ok()
}

fn decode_name(fragment: &str) -> String {
    percent_decode_str(fragment).decode_utf8_lossy().trim().to_string()
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "none")
        .map(str::to_ascii_lowercase)
}

fn connection(
    protocol: Protocol,
    name: String,
    host: String,
    port: u16,
    transport: Option<String>,
    security: Option<String>,
    uri: &str,
) -> Connection {
    let name = if name.is_empty() {
        format!("{host}:{port}")
    } else {
        name
    };
    Connection {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        protocol,
        host,
        port,
        transport,
        security,
        uri: uri.to_string(),
        members: Vec::new(),
        xray: None,
    }
}

/// A group of servers under one name. It looks like its first member
/// (protocol, host); its link is every member's, one per line.
pub fn group(name: &str, links: Vec<String>) -> Option<Connection> {
    let members: Vec<(String, Connection)> = links
        .into_iter()
        .filter_map(|l| parse_link(&l).ok().map(|c| (l, c)))
        .collect();
    let (_, first) = members.first()?;
    let mut connection = first.clone();
    connection.name = name.to_string();
    connection.uri = members.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>().join("\n");
    connection.members = members.into_iter().map(|(l, _)| l).collect();
    Some(connection)
}

fn standard(link: &str, protocol: Protocol) -> Result<Connection, String> {
    let url = Url::parse(link).map_err(|e| format!("invalid link: {e}"))?;
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or("missing server address")?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let port = url.port_or_known_default().ok_or("missing port")?;
    let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let transport = non_empty(query.get("type").map(String::as_str));
    let security = non_empty(query.get("security").map(String::as_str))
        .or_else(|| matches!(protocol, Protocol::Trojan | Protocol::Https).then(|| "tls".to_string()));
    let name = url.fragment().map(decode_name).unwrap_or_default();
    Ok(connection(protocol, name, host, port, transport, security, link))
}

/// `vmess://base64(json)`, as v2rayN writes it; the URL form falls back to
/// the standard parser.
fn vmess(link: &str, rest: &str) -> Result<Connection, String> {
    let payload = rest.split('#').next().unwrap_or_default();
    let Some(json) = decode_base64(payload) else {
        return standard(link, Protocol::Vmess);
    };
    let value: serde_json::Value =
        serde_json::from_str(&json).map_err(|_| "vmess link has invalid JSON")?;
    let text = |key: &str| value.get(key).and_then(|v| v.as_str()).unwrap_or_default();
    let host = text("add").trim().to_string();
    if host.is_empty() {
        return Err("missing server address".into());
    }
    let port = match value.get("port") {
        Some(serde_json::Value::Number(n)) => n.as_u64().and_then(|p| u16::try_from(p).ok()),
        Some(serde_json::Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
    .ok_or("missing port")?;
    Ok(connection(
        Protocol::Vmess,
        text("ps").trim().to_string(),
        host,
        port,
        non_empty(Some(text("net"))),
        non_empty(Some(text("tls"))),
        link,
    ))
}

/// SIP002 (`ss://userinfo@host:port/?plugin=…#name`, userinfo plain or
/// base64) and the legacy `ss://base64(method:password@host:port)#name`.
/// The parts of a Shadowsocks link: SIP002 (`ss://userinfo@host:port/?plugin=…#name`,
/// userinfo plain or base64) or the legacy `ss://base64(method:password@host:port)#name`.
pub struct ShadowsocksParts {
    pub name: String,
    pub method: String,
    pub password: String,
    pub host: String,
    pub port: u16,
    /// The SIP003 plugin string, e.g. `obfs-local;obfs=http;obfs-host=…`.
    pub plugin: Option<String>,
}

pub fn shadowsocks_parts(rest: &str) -> Result<ShadowsocksParts, String> {
    let (rest, name) = match rest.split_once('#') {
        Some((rest, fragment)) => (rest, decode_name(fragment)),
        None => (rest, String::new()),
    };
    let (main, query) = rest.split_once('?').unwrap_or((rest, ""));
    let main = main.trim_end_matches('/');
    let plugin = query.split('&').find_map(|pair| {
        let value = pair.strip_prefix("plugin=")?;
        let value = percent_decode_str(value).decode_utf8_lossy().trim().to_string();
        (!value.is_empty()).then_some(value)
    });

    let (userinfo, host_port) = if let Some((userinfo, host_port)) = main.rsplit_once('@') {
        let userinfo = percent_decode_str(userinfo).decode_utf8_lossy().to_string();
        let userinfo = match decode_base64(&userinfo) {
            Some(decoded) if decoded.contains(':') => decoded,
            _ => userinfo,
        };
        (userinfo, host_port.to_string())
    } else {
        let decoded = decode_base64(main).ok_or("shadowsocks link isn't valid")?;
        let (userinfo, host_port) = decoded
            .rsplit_once('@')
            .ok_or("shadowsocks link has no server")?;
        (userinfo.to_string(), host_port.to_string())
    };
    let (method, password) = userinfo
        .split_once(':')
        .ok_or("shadowsocks link has no password")?;
    let (host, port) = split_host_port(&host_port)?;
    Ok(ShadowsocksParts {
        name,
        method: method.to_string(),
        password: password.to_string(),
        host,
        port,
        plugin,
    })
}

fn shadowsocks(link: &str, rest: &str) -> Result<Connection, String> {
    let parts = shadowsocks_parts(rest)?;
    let plugin = parts
        .plugin
        .as_deref()
        .and_then(|p| non_empty(p.split(';').next()));
    Ok(connection(
        Protocol::Shadowsocks,
        parts.name,
        parts.host,
        parts.port,
        plugin,
        non_empty(Some(&parts.method)),
        link,
    ))
}

fn split_host_port(text: &str) -> Result<(String, u16), String> {
    let text = text.trim().trim_end_matches('/');
    let (host, port) = if let Some(rest) = text.strip_prefix('[') {
        let (host, port) = rest.split_once("]:").ok_or("invalid server address")?;
        (host, port)
    } else {
        text.rsplit_once(':').ok_or("missing port")?
    };
    let port = port.parse().map_err(|_| format!("invalid port “{port}”"))?;
    if host.is_empty() {
        return Err("missing server address".into());
    }
    Ok((host.to_string(), port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;

    #[test]
    fn vless_reality() {
        let c = parse_link(
            "vless://0d3c-uuid@example.com:443?type=tcp&security=reality&sni=x.com#My%20Server%20%F0%9F%87%A9%F0%9F%87%AA",
        )
        .unwrap();
        assert_eq!(c.protocol, Protocol::Vless);
        assert_eq!(c.endpoint(), "example.com:443");
        assert_eq!(c.security.as_deref(), Some("reality"));
        assert_eq!(c.transport.as_deref(), Some("tcp"));
        assert_eq!(c.name, "My Server 🇩🇪");
    }

    #[test]
    fn vmess_json() {
        let json = r#"{"v":"2","ps":"vm","add":"1.2.3.4","port":"8443","id":"x","net":"ws","tls":"tls"}"#;
        let c = parse_link(&format!("vmess://{}", STANDARD.encode(json))).unwrap();
        assert_eq!((c.name.as_str(), c.port), ("vm", 8443));
        assert_eq!(c.transport.as_deref(), Some("ws"));
    }

    #[test]
    fn shadowsocks_forms() {
        let sip002 = format!(
            "ss://{}@[2001:db8::1]:8388/?plugin=obfs-local%3Bobfs%3Dhttp#ss1",
            URL_SAFE_NO_PAD.encode("aes-256-gcm:pa:ss")
        );
        let c = parse_link(&sip002).unwrap();
        assert_eq!(c.endpoint(), "[2001:db8::1]:8388");
        assert_eq!(c.security.as_deref(), Some("aes-256-gcm"));
        assert_eq!(c.transport.as_deref(), Some("obfs-local"));

        let plain = parse_link("ss://2022-blake3-aes-128-gcm:key%3D@h.io:1#x").unwrap();
        assert_eq!(plain.security.as_deref(), Some("2022-blake3-aes-128-gcm"));

        let legacy = format!("ss://{}#old", STANDARD.encode("chacha20-ietf-poly1305:p@ss@h.io:9000"));
        let c = parse_link(&legacy).unwrap();
        assert_eq!((c.host.as_str(), c.port), ("h.io", 9000));
    }

    #[test]
    fn splits_base64_body_with_spaces_in_names() {
        let body = "#profile-title: Test\nvless://a@h:1#Name with spaces\ntrojan://p@h:2#t\n";
        let links = split_links(&STANDARD.encode(body));
        assert_eq!(links.len(), 2);
        assert_eq!(parse_link(&links[0]).unwrap().name, "Name with spaces");
        assert_eq!(parse_link(&links[1]).unwrap().security.as_deref(), Some("tls"));
    }
}
