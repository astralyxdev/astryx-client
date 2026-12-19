//! A server's share link, fully read, as the proxy entry the core runs:
//! clash-rs' config format, built as JSON (which YAML accepts as is).
//! HTTP(S) proxies go through Astryx's own bridge instead (the core has no
//! HTTP outbound).

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use percent_encoding::percent_decode_str;
use serde_json::{Map, Value, json};
use url::Url;

use super::link::{self, Connection, Protocol};

/// The name the core's rules use for "through the server".
pub const PROXY: &str = "PROXY";

pub enum Outbound {
    /// A proxy entry for the core's `proxies:` list.
    Core(Value),
    /// An HTTP(S) proxy, reached through the local bridge.
    Http(HttpProxy),
    /// Several servers; the core uses the fastest that answers.
    Group(Vec<Value>),
}

#[derive(Clone, Debug)]
pub struct HttpProxy {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub username: Option<String>,
    pub password: Option<String>,
}

pub fn outbound(server: &Connection) -> Result<Outbound, String> {
    if server.is_group() {
        let mut entries = Vec::new();
        let mut first_error = None;
        for member in &server.members {
            match link::parse_link(member).and_then(|c| outbound(&c)) {
                Ok(Outbound::Core(entry)) => entries.push(entry),
                // HTTP(S) needs the bridge: not inside a group.
                Ok(_) => {}
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        if entries.is_empty() {
            return Err(first_error.unwrap_or_else(|| "the group has no usable servers".into()));
        }
        return Ok(Outbound::Group(entries));
    }
    let uri = server.uri.trim();
    let (_, rest) = uri.split_once("://").ok_or("not a link")?;
    let entry = match server.protocol {
        Protocol::Vless => vless(&Query::parse(uri)?)?,
        Protocol::Vmess => vmess(server, rest)?,
        Protocol::Trojan => trojan(&Query::parse(uri)?)?,
        Protocol::Shadowsocks => shadowsocks(rest)?,
        Protocol::Hysteria2 => hysteria2(&Query::parse(uri)?)?,
        Protocol::Tuic => tuic(&Query::parse(uri)?)?,
        Protocol::Socks => socks(&Query::parse(uri)?)?,
        Protocol::WireGuard => super::wireguard::Config::from_link(uri)?.clash_entry(PROXY),
        Protocol::AmneziaWg => return Err("AmneziaWG runs through mihomo".into()),
        Protocol::Http | Protocol::Https => {
            let link = Query::parse(uri)?;
            return Ok(Outbound::Http(HttpProxy {
                host: link.host.clone(),
                port: link.port,
                tls: server.protocol == Protocol::Https,
                username: link.user.clone(),
                password: link.password.clone(),
            }));
        }
    };
    Ok(Outbound::Core(entry))
}

/// A standard `scheme://user:password@host:port?query#name` link.
struct Query {
    host: String,
    port: u16,
    user: Option<String>,
    password: Option<String>,
    params: HashMap<String, String>,
}

impl Query {
    fn parse(uri: &str) -> Result<Query, String> {
        let url = Url::parse(uri).map_err(|e| format!("invalid link: {e}"))?;
        let host = url
            .host_str()
            .ok_or("missing server address")?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        let port = url.port_or_known_default().ok_or("missing port")?;
        let decode = |s: &str| percent_decode_str(s).decode_utf8_lossy().to_string();
        let user = Some(decode(url.username())).filter(|u| !u.is_empty());
        let password = url.password().map(decode);
        let params = url
            .query_pairs()
            .map(|(k, v)| (k.to_string(), v.trim().to_string()))
            .filter(|(_, v)| !v.is_empty())
            .collect();
        Ok(Query { host, port, user, password, params })
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.params.get(key).map(String::as_str)
    }

    fn first(&self, keys: &[&str]) -> Option<&str> {
        keys.iter().find_map(|k| self.get(k))
    }

    fn flag(&self, keys: &[&str]) -> bool {
        self.first(keys).is_some_and(|v| matches!(v, "1" | "true" | "yes"))
    }
}

fn base(kind: &str, host: &str, port: u16) -> Map<String, Value> {
    let mut entry = Map::new();
    entry.insert("name".into(), json!(PROXY));
    entry.insert("type".into(), json!(kind));
    entry.insert("server".into(), json!(host));
    entry.insert("port".into(), json!(port));
    entry
}

fn alpn(value: Option<&str>) -> Option<Value> {
    let list: Vec<&str> = value?.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    (!list.is_empty()).then(|| json!(list))
}

/// Adds the transport (`network` and its options) that a link's `type`
/// names; plain TCP needs nothing.
fn transport(
    entry: &mut Map<String, Value>,
    network: &str,
    path: Option<&str>,
    host: Option<&str>,
    service_name: Option<&str>,
    mode: Option<&str>,
) -> Result<(), String> {
    match network {
        "" | "tcp" | "raw" | "none" => {}
        "ws" => {
            let mut opts = Map::new();
            let mut path = path.unwrap_or("/").to_string();
            // `/path?ed=2048`: WebSocket early data, carried in a header.
            if let Some((plain, query)) = path.clone().split_once('?')
                && let Some(ed) = query
                    .split('&')
                    .find_map(|p| p.strip_prefix("ed="))
                    .and_then(|v| v.parse::<i32>().ok())
            {
                opts.insert("max-early-data".into(), json!(ed));
                opts.insert("early-data-header-name".into(), json!("Sec-WebSocket-Protocol"));
                path = plain.to_string();
            }
            opts.insert("path".into(), json!(path));
            if let Some(host) = host {
                opts.insert("headers".into(), json!({ "Host": host }));
            }
            entry.insert("network".into(), json!("ws"));
            entry.insert("ws-opts".into(), Value::Object(opts));
        }
        "grpc" => {
            entry.insert("network".into(), json!("grpc"));
            entry.insert(
                "grpc-opts".into(),
                json!({ "grpc-service-name": service_name.or(path).unwrap_or_default() }),
            );
        }
        "h2" | "http" => {
            let mut opts = Map::new();
            opts.insert("path".into(), json!(path.unwrap_or("/")));
            if let Some(host) = host {
                opts.insert("host".into(), json!([host]));
            }
            entry.insert("network".into(), json!("h2"));
            entry.insert("h2-opts".into(), Value::Object(opts));
        }
        "xhttp" | "splithttp" => {
            let mut opts = Map::new();
            opts.insert("path".into(), json!(path.unwrap_or("/")));
            if let Some(host) = host {
                opts.insert("host".into(), json!(host));
            }
            if let Some(mode) = mode {
                opts.insert("mode".into(), json!(mode));
            }
            entry.insert("network".into(), json!("xhttp"));
            entry.insert("xhttp-opts".into(), Value::Object(opts));
        }
        other => return Err(format!("the {other} transport isn't supported yet")),
    }
    Ok(())
}

fn vless(link: &Query) -> Result<Value, String> {
    let mut entry = base("vless", &link.host, link.port);
    entry.insert("uuid".into(), json!(link.user.as_deref().ok_or("missing user id")?));
    entry.insert("udp".into(), json!(true));
    let security = link.get("security").unwrap_or("none");
    if matches!(security, "tls" | "reality") {
        entry.insert("tls".into(), json!(true));
        if let Some(sni) = link.first(&["sni", "peer"]) {
            entry.insert("servername".into(), json!(sni));
        }
        entry.insert("skip-cert-verify".into(), json!(link.flag(&["allowInsecure", "insecure"])));
        if let Some(fp) = link.get("fp") {
            entry.insert("client-fingerprint".into(), json!(fp));
        }
    }
    if security == "reality" {
        let public_key = link.get("pbk").ok_or("REALITY link has no public key (pbk)")?;
        entry.insert(
            "reality-opts".into(),
            json!({ "public-key": public_key, "short-id": link.get("sid").unwrap_or_default() }),
        );
    }
    if let Some(flow) = link.get("flow") {
        entry.insert("flow".into(), json!(flow));
    }
    transport(
        &mut entry,
        link.get("type").unwrap_or("tcp"),
        link.get("path"),
        link.get("host"),
        link.get("serviceName"),
        link.get("mode"),
    )?;
    Ok(Value::Object(entry))
}

/// `vmess://base64(json)` as v2rayN writes it.
fn vmess(server: &Connection, rest: &str) -> Result<Value, String> {
    let payload = rest.split('#').next().unwrap_or_default();
    let Some(json) = link::decode_base64(payload) else {
        return Err("only base64 (v2rayN) VMess links are supported".into());
    };
    let v: Value = serde_json::from_str(&json).map_err(|_| "vmess link has invalid JSON")?;
    let text = |key: &str| {
        v.get(key)
            .and_then(|v| match v {
                Value::String(s) => Some(s.trim().to_string()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .filter(|s| !s.is_empty())
    };
    let mut entry = base("vmess", &server.host, server.port);
    entry.insert("uuid".into(), json!(text("id").ok_or("missing user id")?));
    entry.insert(
        "alterId".into(),
        json!(text("aid").and_then(|a| a.parse::<u16>().ok()).unwrap_or(0)),
    );
    entry.insert("cipher".into(), json!(text("scy").unwrap_or_else(|| "auto".into())));
    entry.insert("udp".into(), json!(true));
    if text("tls").as_deref() == Some("tls") {
        entry.insert("tls".into(), json!(true));
        if let Some(sni) = text("sni").or_else(|| text("host")) {
            entry.insert("servername".into(), json!(sni));
        }
        entry.insert("skip-cert-verify".into(), json!(false));
    }
    let network = text("net").unwrap_or_else(|| "tcp".into());
    if network == "tcp" && text("type").as_deref() == Some("http") {
        return Err("VMess over HTTP-obfuscated TCP isn't supported yet".into());
    }
    let path = text("path");
    transport(
        &mut entry,
        &network,
        path.as_deref(),
        text("host").as_deref(),
        path.as_deref(),
        text("mode").as_deref(),
    )?;
    Ok(Value::Object(entry))
}

fn trojan(link: &Query) -> Result<Value, String> {
    let mut entry = base("trojan", &link.host, link.port);
    entry.insert("password".into(), json!(link.user.as_deref().ok_or("missing password")?));
    entry.insert("udp".into(), json!(true));
    if let Some(sni) = link.first(&["sni", "peer"]) {
        entry.insert("sni".into(), json!(sni));
    }
    entry.insert("skip-cert-verify".into(), json!(link.flag(&["allowInsecure", "insecure"])));
    if let Some(alpn) = alpn(link.get("alpn")) {
        entry.insert("alpn".into(), alpn);
    }
    let network = link.get("type").unwrap_or("tcp");
    if !matches!(network, "tcp" | "raw" | "ws" | "grpc") {
        return Err(format!("Trojan over {network} isn't supported yet"));
    }
    transport(
        &mut entry,
        network,
        link.get("path"),
        link.get("host"),
        link.get("serviceName"),
        None,
    )?;
    Ok(Value::Object(entry))
}

fn shadowsocks(rest: &str) -> Result<Value, String> {
    let parts = link::shadowsocks_parts(rest)?;
    let mut entry = base("ss", &parts.host, parts.port);
    entry.insert("cipher".into(), json!(parts.method));
    entry.insert("password".into(), json!(parts.password));
    entry.insert("udp".into(), json!(true));
    if let Some(plugin) = parts.plugin.as_deref() {
        let mut pieces = plugin.split(';').map(str::trim);
        let name = pieces.next().unwrap_or_default();
        let options: HashMap<&str, &str> = pieces
            .map(|p| p.split_once('=').unwrap_or((p, "")))
            .collect();
        match name {
            "obfs-local" | "simple-obfs" | "obfs" => {
                let mode = options.get("obfs").copied().unwrap_or("http");
                let mut opts = Map::new();
                opts.insert("mode".into(), json!(mode));
                if let Some(host) = options.get("obfs-host") {
                    opts.insert("host".into(), json!(host));
                }
                entry.insert("plugin".into(), json!("obfs"));
                entry.insert("plugin-opts".into(), Value::Object(opts));
            }
            "v2ray-plugin" => {
                let mut opts = Map::new();
                opts.insert("mode".into(), json!("websocket"));
                opts.insert("tls".into(), json!(options.contains_key("tls")));
                if let Some(host) = options.get("host") {
                    opts.insert("host".into(), json!(host));
                }
                if let Some(path) = options.get("path") {
                    opts.insert("path".into(), json!(path));
                }
                entry.insert("plugin".into(), json!("v2ray-plugin"));
                entry.insert("plugin-opts".into(), Value::Object(opts));
            }
            "" | "none" => {}
            other => return Err(format!("the Shadowsocks plugin {other} isn't supported yet")),
        }
    }
    Ok(Value::Object(entry))
}

fn hysteria2(link: &Query) -> Result<Value, String> {
    let mut entry = base("hysteria2", &link.host, link.port);
    // `user:pass` links authenticate with the two joined.
    let password = match (&link.user, &link.password) {
        (Some(user), Some(pass)) => format!("{user}:{pass}"),
        (Some(user), None) => user.clone(),
        _ => return Err("missing password".into()),
    };
    entry.insert("password".into(), json!(password));
    if let Some(sni) = link.get("sni") {
        entry.insert("sni".into(), json!(sni));
    }
    entry.insert("skip-cert-verify".into(), json!(link.flag(&["insecure", "allowInsecure"])));
    if let Some(obfs) = link.get("obfs").filter(|o| *o != "none") {
        entry.insert("obfs".into(), json!(obfs));
        if let Some(password) = link.get("obfs-password") {
            entry.insert("obfs-password".into(), json!(password));
        }
    }
    if let Some(ports) = link.get("mport") {
        entry.insert("ports".into(), json!(ports));
    }
    if let Some(alpn) = alpn(link.get("alpn")) {
        entry.insert("alpn".into(), alpn);
    }
    Ok(Value::Object(entry))
}

fn tuic(link: &Query) -> Result<Value, String> {
    let mut entry = base("tuic", &link.host, link.port);
    entry.insert("uuid".into(), json!(link.user.as_deref().ok_or("missing user id")?));
    entry.insert("password".into(), json!(link.password.as_deref().ok_or("missing password")?));
    if let Some(sni) = link.get("sni") {
        entry.insert("sni".into(), json!(sni));
    }
    entry.insert(
        "skip-cert-verify".into(),
        json!(link.flag(&["allow_insecure", "insecure", "allowInsecure"])),
    );
    entry.insert("alpn".into(), alpn(link.get("alpn")).unwrap_or_else(|| json!(["h3"])));
    if let Some(cc) = link.first(&["congestion_control", "congestion-control"]) {
        entry.insert("congestion-controller".into(), json!(cc));
    }
    if let Some(mode) = link.first(&["udp_relay_mode", "udp-relay-mode"]) {
        entry.insert("udp-relay-mode".into(), json!(mode));
    }
    if link.flag(&["disable_sni"]) {
        entry.insert("disable-sni".into(), json!(true));
    }
    Ok(Value::Object(entry))
}

fn socks(link: &Query) -> Result<Value, String> {
    let mut entry = base("socks5", &link.host, link.port);
    // v2rayN writes `socks://base64(user:pass)@host:port`.
    let (user, password) = match (&link.user, &link.password) {
        (Some(user), None) => match STANDARD
            .decode(user.trim_end_matches('='))
            .ok()
            .or_else(|| link::decode_base64(user).map(String::into_bytes))
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|s| s.split_once(':').map(|(u, p)| (u.to_string(), p.to_string())))
        {
            Some((u, p)) => (Some(u), Some(p)),
            None => (Some(user.clone()), None),
        },
        (user, password) => (user.clone(), password.clone()),
    };
    if let Some(user) = user {
        entry.insert("username".into(), json!(user));
    }
    if let Some(password) = password {
        entry.insert("password".into(), json!(password));
    }
    entry.insert("udp".into(), json!(true));
    Ok(Value::Object(entry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::link::parse_link;

    fn core(link: &str) -> Value {
        match outbound(&parse_link(link).unwrap()).unwrap() {
            Outbound::Core(value) => value,
            _ => panic!("expected a core outbound"),
        }
    }

    #[test]
    fn vless_reality_vision() {
        let v = core(
            "vless://9b2a@1.2.3.4:443?type=tcp&security=reality&sni=www.microsoft.com&fp=chrome&pbk=PUBKEY&sid=ab12&flow=xtls-rprx-vision#R",
        );
        assert_eq!(v["type"], "vless");
        assert_eq!(v["uuid"], "9b2a");
        assert_eq!(v["tls"], true);
        assert_eq!(v["servername"], "www.microsoft.com");
        assert_eq!(v["reality-opts"]["public-key"], "PUBKEY");
        assert_eq!(v["reality-opts"]["short-id"], "ab12");
        assert_eq!(v["flow"], "xtls-rprx-vision");
        assert_eq!(v["client-fingerprint"], "chrome");
        assert!(v.get("network").is_none());
    }

    #[test]
    fn vless_ws_early_data() {
        let v = core("vless://id@h.io:443?type=ws&security=tls&path=%2Fws%3Fed%3D2048&host=cdn.h.io#w");
        assert_eq!(v["network"], "ws");
        assert_eq!(v["ws-opts"]["path"], "/ws");
        assert_eq!(v["ws-opts"]["max-early-data"], 2048);
        assert_eq!(v["ws-opts"]["headers"]["Host"], "cdn.h.io");
    }

    #[test]
    fn vmess_grpc() {
        let json = r#"{"v":"2","ps":"g","add":"h.io","port":443,"id":"u","aid":"0","net":"grpc","path":"svc","tls":"tls","sni":"s.io"}"#;
        let v = core(&format!("vmess://{}", STANDARD.encode(json)));
        assert_eq!(v["network"], "grpc");
        assert_eq!(v["grpc-opts"]["grpc-service-name"], "svc");
        assert_eq!(v["servername"], "s.io");
        assert_eq!(v["cipher"], "auto");
    }

    #[test]
    fn trojan_and_shadowsocks() {
        let t = core("trojan://pw@h.io:443?sni=s.io&allowInsecure=1#t");
        assert_eq!((t["password"].as_str(), t["sni"].as_str()), (Some("pw"), Some("s.io")));
        assert_eq!(t["skip-cert-verify"], true);

        let s = core(&format!(
            "ss://{}@h.io:8388/?plugin=obfs-local%3Bobfs%3Dtls%3Bobfs-host%3Dx.io#s",
            STANDARD.encode("aes-256-gcm:secret")
        ));
        assert_eq!(s["cipher"], "aes-256-gcm");
        assert_eq!(s["password"], "secret");
        assert_eq!(s["plugin"], "obfs");
        assert_eq!(s["plugin-opts"]["mode"], "tls");
    }

    #[test]
    fn quic_protocols() {
        let h = core("hysteria2://pass@h.io:443?sni=s.io&obfs=salamander&obfs-password=o&insecure=1#h");
        assert_eq!(h["password"], "pass");
        assert_eq!(h["obfs"], "salamander");
        assert_eq!(h["skip-cert-verify"], true);

        let t = core("tuic://uuid:pw@h.io:443?congestion_control=bbr&udp_relay_mode=native&alpn=h3#t");
        assert_eq!((t["uuid"].as_str(), t["password"].as_str()), (Some("uuid"), Some("pw")));
        assert_eq!(t["congestion-controller"], "bbr");
    }

    #[test]
    fn socks_and_http() {
        let s = core(&format!("socks://{}@h.io:1080#s", STANDARD.encode("user:pw")));
        assert_eq!((s["username"].as_str(), s["password"].as_str()), (Some("user"), Some("pw")));

        assert!(!link::is_subscription_url("https://user:pw@proxy.io:8443#Office"));
        assert!(link::is_subscription_url("https://panel.io/api/sub/abc123"));
        match outbound(&parse_link("https://user:pw@proxy.io:8443#Office").unwrap()).unwrap() {
            Outbound::Http(p) => {
                assert!(p.tls);
                assert_eq!((p.host.as_str(), p.port), ("proxy.io", 8443));
                assert_eq!(p.username.as_deref(), Some("user"));
            }
            _ => panic!("expected the HTTP bridge"),
        }
    }

    #[test]
    fn unsupported_transport_is_reported() {
        let error = match outbound(&parse_link("vless://id@h.io:443?type=kcp#k").unwrap()) {
            Err(error) => error,
            Ok(_) => panic!("kcp should be rejected"),
        };
        assert!(error.contains("kcp"));
    }
}
