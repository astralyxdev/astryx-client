//! Astryx owns the local listener and routing. Xray carries either a native
//! provider profile or an outbound built from a share link.

use std::collections::HashMap;

use serde_json::{Map, Value, json};
use url::Url;

use super::link::{self, Connection, Protocol};
use super::xray_profile::{Balancer, Kind, Profile, Strategy};

pub fn supports(server: &Connection) -> bool {
    if server.xray.is_some() {
        return true;
    }
    if server.is_group() {
        return server.members.iter().any(|m| outbound(m, "probe").is_ok());
    }
    outbound(&server.uri, "probe").is_ok()
}

/// Bind every outbound, including any fallback, to the real interface in TUN mode.
pub fn config(server: &Connection, port: u16, interface: Option<&str>) -> Result<Value, String> {
    let mut profile = match server.xray.as_deref() {
        Some(profile) => profile.clone(),
        None => link_profile(server)?,
    };
    if let Some(interface) = interface {
        for entry in &mut profile.outbounds {
            if !entry.is_object()
                || !matches!(entry["streamSettings"], Value::Null | Value::Object(_))
                || !matches!(entry["streamSettings"]["sockopt"], Value::Null | Value::Object(_))
            {
                return Err("invalid Xray outbound socket settings".into());
            }
            entry["streamSettings"]["sockopt"]["interface"] = json!(interface);
        }
    }
    let mut config = json!({
        "log": { "loglevel": "warning" },
        "inbounds": [{
            "tag": "in",
            "listen": "127.0.0.1",
            "port": port,
            "protocol": "socks",
            "settings": { "udp": true, "ip": "127.0.0.1", "auth": "noauth" },
        }],
    });
    let first = profile.outbounds.first().and_then(|o| o["tag"].as_str()).ok_or("missing Xray proxy")?;
    if let Some(b) = profile.balancer {
        config["routing"] = json!({
            "balancers": [&b],
            "rules": [{ "type": "field", "inboundTag": ["in"], "balancerTag": b.tag }],
        });
        if b.strategy.kind.needs_probes() && profile.observatory.is_none() && profile.burst_observatory.is_none() {
            profile.burst_observatory = Some(json!({
                "subjectSelector": b.selector,
                "pingConfig": {
                    "destination": "https://www.gstatic.com/generate_204",
                    "interval": "1m",
                    "timeout": "5s",
                    "sampling": 2,
                    "connectivity": "",
                },
            }));
        }
        if let Some(check) = profile.observatory {
            config["observatory"] = check;
        }
        if let Some(check) = profile.burst_observatory {
            config["burstObservatory"] = check;
        }
    } else {
        config["routing"] = json!({
            "rules": [{ "type": "field", "inboundTag": ["in"], "outboundTag": first }],
        });
    }
    config["outbounds"] = Value::Array(profile.outbounds);
    Ok(config)
}

/// Legacy groups and manually added links have no provider policy.
fn link_profile(server: &Connection) -> Result<Profile, String> {
    let links: Vec<&str> = if server.is_group() {
        server.members.iter().map(String::as_str).collect()
    } else {
        vec![server.uri.as_str()]
    };
    let mut outbounds = Vec::new();
    let mut first_error = None;
    for link in links {
        let tag = format!("proxy-{}", outbounds.len() + 1);
        match outbound(link, &tag) {
            Ok(entry) => outbounds.push(entry),
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }
    if outbounds.is_empty() {
        return Err(first_error.unwrap_or_else(|| "nothing Xray can carry".into()));
    }
    let group = outbounds.len() > 1;
    let balancer = group.then(|| Balancer {
        tag: "auto".into(),
        selector: vec!["proxy-".into()],
        strategy: Strategy { kind: Kind::LeastPing, settings: None },
        fallback_tag: Some("proxy-1".into()),
    });
    outbounds.push(json!({ "tag": "direct", "protocol": "freedom" }));
    Ok(Profile { outbounds, balancer, observatory: None, burst_observatory: None })
}

/// One share link as an Xray outbound tagged `tag`.
pub fn outbound(link: &str, tag: &str) -> Result<Value, String> {
    let server = link::parse_link(link)?;
    let (_, rest) = link.trim().split_once("://").ok_or("not a link")?;
    let mut entry = match server.protocol {
        Protocol::Vless => {
            let q = Query::parse(link)?;
            let mut user = json!({
                "id": q.user.clone().ok_or("missing user id")?,
                "encryption": q.get("encryption").unwrap_or("none"),
            });
            if let Some(flow) = q.get("flow") {
                user["flow"] = json!(flow);
            }
            json!({
                "protocol": "vless",
                "settings": { "vnext": [{ "address": q.host, "port": q.port, "users": [user] }] },
                "streamSettings": stream(&q, "none")?,
            })
        }
        Protocol::Trojan => {
            let q = Query::parse(link)?;
            json!({
                "protocol": "trojan",
                "settings": { "servers": [{
                    "address": q.host,
                    "port": q.port,
                    "password": q.user.clone().ok_or("missing password")?,
                }] },
                "streamSettings": stream(&q, "tls")?,
            })
        }
        Protocol::Vmess => vmess(rest)?,
        Protocol::Shadowsocks => {
            let parts = link::shadowsocks_parts(rest)?;
            if parts.plugin.is_some() {
                return Err("Shadowsocks plugins aren't supported by Xray".into());
            }
            json!({
                "protocol": "shadowsocks",
                "settings": { "servers": [{
                    "address": parts.host,
                    "port": parts.port,
                    "method": parts.method,
                    "password": parts.password,
                }] },
            })
        }
        Protocol::Hysteria2 => {
            let q = Query::parse(link)?;
            if q.get("obfs").is_some_and(|o| o != "none") || q.get("mport").is_some() {
                return Err("Hysteria 2 obfuscation and port hopping stay with clash-rs".into());
            }
            let auth = match (&q.user, &q.password) {
                (Some(user), Some(pass)) => format!("{user}:{pass}"),
                (Some(user), None) => user.clone(),
                _ => return Err("missing password".into()),
            };
            let mut tls = json!({
                "serverName": q.get("sni").unwrap_or(&q.host),
                "alpn": q.get("alpn").map(|a| a.split(',').collect::<Vec<_>>()).unwrap_or(vec!["h3"]),
            });
            if q.flag(&["insecure", "allowInsecure"]) {
                tls["allowInsecure"] = json!(true);
            }
            json!({
                "protocol": "hysteria",
                "settings": { "version": 2, "address": q.host, "port": q.port },
                "streamSettings": {
                    "network": "hysteria",
                    "security": "tls",
                    "tlsSettings": tls,
                    "hysteriaSettings": { "version": 2, "auth": auth },
                },
            })
        }
        other => return Err(format!("{} stays with clash-rs", other.label())),
    };
    entry["tag"] = json!(tag);
    if entry.get("streamSettings").is_none() {
        entry["streamSettings"] = json!({});
    }
    Ok(entry)
}

/// `streamSettings` from a link's `type`, `security` and their options.
fn stream(q: &Query, default_security: &str) -> Result<Value, String> {
    let mut network = q.get("type").unwrap_or("tcp").to_string();
    if network == "raw" {
        network = "tcp".into();
    }
    if network == "splithttp" {
        network = "xhttp".into();
    }
    let security = q.get("security").unwrap_or(default_security);
    let mut stream = Map::new();
    stream.insert("network".into(), json!(network));
    stream.insert("security".into(), json!(security));
    let sni = q.first(&["sni", "peer"]).map(String::from);
    match security {
        "tls" => {
            let mut tls = json!({ "serverName": sni.clone().or_else(|| q.get("host").map(String::from)).unwrap_or(q.host.clone()) });
            if let Some(fp) = q.get("fp") {
                tls["fingerprint"] = json!(fp);
            }
            if let Some(alpn) = q.get("alpn") {
                tls["alpn"] = json!(alpn.split(',').map(str::trim).collect::<Vec<_>>());
            }
            if q.flag(&["allowInsecure", "insecure"]) {
                tls["allowInsecure"] = json!(true);
            }
            stream.insert("tlsSettings".into(), tls);
        }
        "reality" => {
            let mut reality = json!({
                "serverName": sni.unwrap_or(q.host.clone()),
                "publicKey": q.get("pbk").ok_or("REALITY link has no public key (pbk)")?,
                "shortId": q.get("sid").unwrap_or_default(),
                "fingerprint": q.get("fp").unwrap_or("chrome"),
            });
            if let Some(spx) = q.get("spx") {
                reality["spiderX"] = json!(spx);
            }
            stream.insert("realitySettings".into(), reality);
        }
        "none" | "" => {}
        other => return Err(format!("unknown security “{other}”")),
    }
    let path = q.get("path");
    let host = q.get("host");
    match network.as_str() {
        "tcp" => {
            if q.get("headerType") == Some("http") {
                let mut request = json!({ "path": [path.unwrap_or("/")] });
                if let Some(host) = host {
                    request["headers"] = json!({ "Host": [host] });
                }
                stream.insert("tcpSettings".into(), json!({ "header": { "type": "http", "request": request } }));
            }
        }
        "ws" => {
            let mut ws = json!({ "path": path.unwrap_or("/") });
            if let Some(host) = host {
                ws["host"] = json!(host);
            }
            stream.insert("wsSettings".into(), ws);
        }
        "httpupgrade" => {
            let mut hu = json!({ "path": path.unwrap_or("/") });
            if let Some(host) = host {
                hu["host"] = json!(host);
            }
            stream.insert("httpupgradeSettings".into(), hu);
        }
        "grpc" => {
            let mut grpc = json!({ "serviceName": q.get("serviceName").or(path).unwrap_or_default() });
            if q.get("mode") == Some("multi") {
                grpc["multiMode"] = json!(true);
            }
            stream.insert("grpcSettings".into(), grpc);
        }
        "xhttp" => {
            let mut xhttp = json!({ "path": path.unwrap_or("/"), "mode": q.get("mode").unwrap_or("auto") });
            if let Some(host) = host {
                xhttp["host"] = json!(host);
            }
            if let Some(extra) = q.get("extra").and_then(|e| serde_json::from_str::<Value>(e).ok()) {
                xhttp["extra"] = extra;
            }
            stream.insert("xhttpSettings".into(), xhttp);
        }
        "h2" | "http" => {
            stream.insert("network".into(), json!("xhttp"));
            let mut xhttp = json!({ "path": path.unwrap_or("/"), "mode": "stream-one" });
            if let Some(host) = host {
                xhttp["host"] = json!(host);
            }
            stream.insert("xhttpSettings".into(), xhttp);
        }
        "kcp" | "mkcp" => {
            stream.insert("network".into(), json!("kcp"));
        }
        other => return Err(format!("the {other} transport isn't supported")),
    }
    Ok(Value::Object(stream))
}

/// `vmess://base64(json)`, as v2rayN writes it.
fn vmess(rest: &str) -> Result<Value, String> {
    let payload = rest.split('#').next().unwrap_or_default();
    let json = link::decode_base64(payload).ok_or("only base64 (v2rayN) VMess links are supported")?;
    let v: Value = serde_json::from_str(&json).map_err(|_| "vmess link has invalid JSON")?;
    let text = |key: &str| -> Option<String> {
        match v.get(key)? {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    };
    // Reuse the link form for the transport and TLS options.
    let mut params: Vec<(String, String)> = vec![("type".into(), text("net").unwrap_or_else(|| "tcp".into()))];
    params.push((
        "security".into(),
        if text("tls").as_deref() == Some("tls") { "tls".into() } else { "none".into() },
    ));
    for (from, to) in [("host", "host"), ("path", "path"), ("sni", "sni"), ("fp", "fp"), ("alpn", "alpn")] {
        if let Some(value) = text(from) {
            params.push((to.into(), value));
        }
    }
    if text("type").as_deref() == Some("http") {
        params.push(("headerType".into(), "http".into()));
    }
    if text("net").as_deref() == Some("grpc")
        && let Some(path) = text("path")
    {
        params.push(("serviceName".into(), path));
    }
    let host = text("add").ok_or("missing address")?;
    let port: u16 = text("port").and_then(|p| p.parse().ok()).ok_or("missing port")?;
    let q = Query {
        host: host.clone(),
        port,
        user: None,
        password: None,
        params: params.into_iter().collect(),
    };
    Ok(json!({
        "protocol": "vmess",
        "settings": { "vnext": [{
            "address": host,
            "port": port,
            "users": [{
                "id": text("id").ok_or("missing user id")?,
                "alterId": text("aid").and_then(|a| a.parse::<u16>().ok()).unwrap_or(0),
                "security": text("scy").unwrap_or_else(|| "auto".into()),
            }],
        }] },
        "streamSettings": stream(&q, "none")?,
    }))
}

struct Query {
    host: String,
    port: u16,
    user: Option<String>,
    password: Option<String>,
    params: HashMap<String, String>,
}

impl Query {
    fn parse(link: &str) -> Result<Query, String> {
        let url = Url::parse(link.trim()).map_err(|e| format!("invalid link: {e}"))?;
        let host = url
            .host_str()
            .ok_or("missing server address")?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        let port = url.port_or_known_default().ok_or("missing port")?;
        let decode = |s: &str| percent_encoding::percent_decode_str(s).decode_utf8_lossy().to_string();
        Ok(Query {
            host,
            port,
            user: Some(decode(url.username())).filter(|u| !u.is_empty()),
            password: url.password().map(decode).filter(|p| !p.is_empty()),
            params: url.query_pairs().into_owned().collect(),
        })
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.params.get(key).map(|v| v.trim()).filter(|v| !v.is_empty())
    }

    fn first(&self, keys: &[&str]) -> Option<&str> {
        keys.iter().find_map(|k| self.get(k))
    }

    fn flag(&self, keys: &[&str]) -> bool {
        keys.iter().any(|k| matches!(self.get(k), Some("1" | "true")))
    }
}

/// Server names in a config (for TUN: answered with real addresses, so
/// Xray reaches its servers directly).
pub fn server_hosts(server: &Connection) -> Vec<String> {
    let mut hosts = Vec::new();
    if let Some(profile) = &server.xray {
        for entry in &profile.outbounds {
            let settings = &entry["settings"];
            for key in ["vnext", "servers"] {
                if let Some(list) = settings[key].as_array() {
                    hosts.extend(list.iter().filter_map(|s| s["address"].as_str()).map(str::to_owned));
                }
            }
            if let Some(host) = settings["address"].as_str() {
                hosts.push(host.to_owned());
            }
        }
    } else if server.is_group() {
        hosts.extend(server.members.iter().filter_map(|l| link::parse_link(l).ok()).map(|c| c.host));
    } else {
        hosts.push(server.host.clone());
    }
    hosts.retain(|h| h.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_err());
    hosts.sort();
    hosts.dedup();
    hosts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vless_reality_vision() {
        let o = outbound(
            "vless://uuid@a.example:443?type=tcp&security=reality&sni=s.example&fp=qq&pbk=PBK&sid=ab12&flow=xtls-rprx-vision#n",
            "proxy-1",
        )
        .unwrap();
        assert_eq!(o["protocol"], "vless");
        assert_eq!(o["settings"]["vnext"][0]["users"][0]["flow"], "xtls-rprx-vision");
        assert_eq!(o["streamSettings"]["realitySettings"]["publicKey"], "PBK");
        assert_eq!(o["streamSettings"]["realitySettings"]["fingerprint"], "qq");
        assert_eq!(o["streamSettings"]["realitySettings"]["serverName"], "s.example");
    }

    #[test]
    fn vless_ws_tls() {
        let o = outbound("vless://u@w.example:443?type=ws&security=tls&path=%2Fws%3Fed%3D2048&host=cdn.example#n", "p").unwrap();
        assert_eq!(o["streamSettings"]["network"], "ws");
        assert_eq!(o["streamSettings"]["wsSettings"]["path"], "/ws?ed=2048");
        assert_eq!(o["streamSettings"]["wsSettings"]["host"], "cdn.example");
        assert_eq!(o["streamSettings"]["tlsSettings"]["serverName"], "cdn.example");
    }

    #[test]
    fn group_gets_a_balancer() {
        let group = link::group(
            "G",
            vec![
                "vless://u@a.example:443?security=reality&pbk=K&sid=1#a".into(),
                "hysteria2://pw@h.example:443?sni=h.example#h".into(),
            ],
        )
        .unwrap();
        let c = config(&group, 1080, Some("en0")).unwrap();
        assert_eq!(c["outbounds"].as_array().unwrap().len(), 3);
        assert_eq!(c["routing"]["balancers"][0]["strategy"]["type"], "leastPing");
        assert_eq!(c["outbounds"][1]["protocol"], "hysteria");
        assert_eq!(c["outbounds"][0]["streamSettings"]["sockopt"]["interface"], "en0");
        assert!(c.get("burstObservatory").is_some());
    }

    #[test]
    fn plugins_stay_with_clash() {
        assert!(outbound("ss://YWVzLTI1Ni1nY206cHc@s.example:8388?plugin=obfs-local%3Bobfs%3Dhttp#x", "p").is_err());
        assert!(outbound("tuic://u:p@t.example:443#x", "p").is_err());
    }
}
