//! Xray JSON subscriptions. Share links serve the UI and clipboard; native
//! proxy settings and selection policy travel alongside them to Xray.

use std::collections::HashSet;

use serde_json::{Value, json};
use url::Url;

use super::link::{self, Connection};
use super::xray_profile::{self, Balancer, Profile};
use crate::log;

/// The configs in a JSON body, or `None` if it isn't Xray JSON.
pub fn connections(body: &str) -> Option<Vec<Connection>> {
    let value: Value = serde_json::from_str(body.trim()).ok()?;
    let configs = match value {
        Value::Array(items) => items,
        object @ Value::Object(_) => vec![object],
        _ => return None,
    };
    if !configs.iter().any(|c| c.get("outbounds").is_some()) {
        return None;
    }
    let mut out = Vec::new();
    for (i, config) in configs.iter().enumerate() {
        let remarks = config["remarks"].as_str()
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|s| !s.is_empty());
        let balancers = match config.pointer("/routing/balancers") {
            Some(Value::Array(items)) => items.as_slice(),
            None | Some(Value::Null) => &[],
            _ => {
                log::warn("subscription", format!("skipped config {}: invalid balancers", i + 1));
                continue;
            }
        };
        let mut add = |balancer: Option<Balancer>| {
            let name = match (&remarks, &balancer) {
                (Some(name), Some(b)) if balancers.len() > 1 => format!("{name} · {}", b.tag),
                (Some(name), _) => name.clone(),
                (None, Some(b)) => b.tag.clone(),
                (None, None) => format!("Server {}", i + 1),
            };
            match config_connection(config, &name, balancer) {
                Ok(connection) => out.push(connection),
                Err(e) => log::warn("subscription", format!("skipped “{name}”: {e}")),
            }
        };
        if balancers.is_empty() {
            add(None);
        }
        for (index, value) in balancers.iter().enumerate() {
            match Balancer::parse(value) {
                Ok(b) => add(Some(b)),
                Err(e) => log::warn("subscription", format!("skipped config {} group {}: {e}", i + 1, index + 1)),
            }
        }
    }
    Some(out)
}

fn config_connection(config: &Value, name: &str, balancer: Option<Balancer>) -> Result<Connection, &'static str> {
    let outbounds = config["outbounds"].as_array().ok_or("missing outbounds")?;
    let fallback = balancer.as_ref().and_then(|b| b.fallback_tag.as_deref());
    let mut tags = HashSet::new();
    let mut proxies = Vec::new();
    let mut links = Vec::new();
    for (index, outbound) in outbounds.iter().enumerate() {
        let tag = outbound["tag"].as_str().unwrap_or_default();
        let member = balancer.as_ref().is_none_or(|b| b.selects(tag));
        let backup = fallback == Some(tag);
        if !member && !backup {
            continue;
        }
        let protocol = outbound["protocol"].as_str().unwrap_or_default();
        if matches!(protocol, "freedom" | "blackhole" | "dns" | "loopback") {
            // A provider must never turn a failed proxy into direct traffic.
            if backup && protocol == "blackhole" && !member {
                tags.insert(tag);
                proxies.push(json!({ "tag": tag, "protocol": "blackhole" }));
            }
            continue;
        }
        let imported = to_link(outbound, name).and_then(|link| {
            let proxy = xray_profile::proxy(outbound)?;
            Ok((link, proxy))
        });
        let (link, mut proxy) = match imported {
            Ok(pair) => pair,
            Err(error) => {
                log::warn("subscription", format!("“{name}”: skipped outbound {}: {error}", index + 1));
                continue;
            }
        };
        if !tags.insert(tag) {
            return Err("duplicate outbound tag");
        }
        if tag.is_empty() {
            proxy["tag"] = json!("proxy-1");
        }
        proxies.push(proxy);
        if member {
            links.push(link);
        }
        if balancer.is_none() {
            break;
        }
    }
    if fallback.is_some_and(|tag| !tags.contains(tag)) {
        return Err("missing or unsafe fallback; expected a proxy or block outbound");
    }
    let mut connection = if balancer.is_some() {
        // Keep even a one-member balancer: it may have a separate fallback.
        let count = links.len();
        let group = link::group(name, links).ok_or("no supported members match the selectors")?;
        if group.members.len() != count {
            return Err("invalid member link");
        }
        group
    } else {
        let link = links.first().ok_or("no supported outbound")?;
        link::parse_link(link).map_err(|_| "invalid server address")?
    };
    connection.name = name.to_string();
    connection.xray = Some(Box::new(Profile::new(proxies, balancer, config)?));
    Ok(connection)
}

/// A display/copy link for a recognized Xray proxy.
fn to_link(outbound: &Value, name: &str) -> Result<String, String> {
    let protocol = outbound["protocol"].as_str().unwrap_or_default();
    let settings = &outbound["settings"];
    let stream = &outbound["streamSettings"];
    let scheme = match protocol {
        "vless" => "vless",
        "vmess" => "vmess",
        "trojan" => "trojan",
        "shadowsocks" => "ss",
        "hysteria" | "hysteria2" => "hysteria2",
        "socks" => "socks",
        "http" if stream["security"] == "tls" => "https",
        "http" => "http",
        other => return Err(format!("unsupported protocol {other}")),
    };
    let text = |v: &Value, key: &str| -> Option<String> {
        match v.get(key)? {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    };
    let server = settings.pointer("/vnext/0").or_else(|| settings.pointer("/servers/0")).unwrap_or(settings);
    let user = server.pointer("/users/0").unwrap_or(server);
    let address = text(server, "address").ok_or("no address")?;
    let port = text(server, "port").and_then(|p| p.parse::<u16>().ok()).filter(|p| *p != 0).ok_or("invalid port")?;
    if protocol == "vmess" {
        return vmess_link(&address, &port.to_string(), user, stream, name);
    }

    let host = if address.contains(':') && !address.starts_with('[') {
        format!("[{address}]")
    } else {
        address.clone()
    };
    let mut url = Url::parse(&format!("{scheme}://{host}:{port}")).map_err(|e| e.to_string())?;
    let mut query: Vec<(&str, String)> = Vec::new();
    match protocol {
        "vless" => {
            url.set_username(&text(user, "id").ok_or("no id")?).ok();
            query.push(("encryption", text(user, "encryption").unwrap_or_else(|| "none".into())));
            if let Some(flow) = text(user, "flow") {
                query.push(("flow", flow));
            }
        }
        "trojan" => {
            url.set_username(&text(server, "password").or_else(|| text(user, "password")).ok_or("no password")?)
                .ok();
        }
        "shadowsocks" => {
            let method = text(server, "method").ok_or("no cipher")?;
            let password = text(server, "password").ok_or("no password")?;
            let encoded = base64::Engine::encode(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                format!("{method}:{password}"),
            );
            url.set_username(&encoded).ok();
        }
        "hysteria" | "hysteria2" => {
            let auth = stream
                .pointer("/hysteriaSettings/auth")
                .and_then(Value::as_str)
                .map(String::from)
                .or_else(|| text(server, "password"))
                .ok_or("no auth")?;
            url.set_username(&auth).ok();
        }
        "socks" | "http" => {
            if let (Some(u), Some(p)) = (text(user, "user"), text(user, "pass")) {
                url.set_username(&u).ok();
                url.set_password(Some(&p)).ok();
            }
        }
        _ => {}
    }
    if !matches!(protocol, "shadowsocks" | "socks" | "http") {
        stream_query(stream, protocol, &mut query);
    }
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query.iter().map(|(k, v)| (*k, v.as_str())));
    }
    url.set_fragment(Some(name));
    Ok(url.to_string())
}

/// `type`, `security`, TLS / Reality and transport parameters, as share
/// links name them.
fn stream_query(stream: &Value, protocol: &str, query: &mut Vec<(&'static str, String)>) {
    let get = |path: &str| -> Option<String> {
        match stream.pointer(path)? {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Bool(b) => Some(b.to_string()),
            Value::Number(n) => Some(n.to_string()),
            Value::Array(items) => {
                let joined: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
                (!joined.is_empty()).then(|| joined.join(","))
            }
            _ => None,
        }
    };
    let network = get("/network").unwrap_or_else(|| "tcp".into());
    let hysteria = matches!(protocol, "hysteria" | "hysteria2");
    if !hysteria {
        query.push(("type", if network == "raw" { "tcp".into() } else { network.clone() }));
    }
    let security = get("/security").unwrap_or_else(|| "none".into());
    if !hysteria {
        query.push(("security", security.clone()));
    }
    let tls = match security.as_str() {
        "reality" => "/realitySettings",
        _ => "/tlsSettings",
    };
    if let Some(sni) = get(&format!("{tls}/serverName")) {
        query.push(("sni", sni));
    }
    if let Some(fp) = get(&format!("{tls}/fingerprint")) {
        query.push(("fp", fp));
    }
    if let Some(alpn) = get(&format!("{tls}/alpn")) {
        query.push(("alpn", alpn));
    }
    if get(&format!("{tls}/allowInsecure")).as_deref() == Some("true") {
        query.push(("allowInsecure", "1".into()));
    }
    if security == "reality" {
        if let Some(pbk) = get("/realitySettings/publicKey").or_else(|| get("/realitySettings/password")) {
            query.push(("pbk", pbk));
        }
        if let Some(sid) = get("/realitySettings/shortId") {
            query.push(("sid", sid));
        }
        if let Some(spx) = get("/realitySettings/spiderX") {
            query.push(("spx", spx));
        }
    }
    let settings = match network.as_str() {
        "ws" => "/wsSettings",
        "grpc" => "/grpcSettings",
        "xhttp" | "splithttp" => "/xhttpSettings",
        "httpupgrade" => "/httpupgradeSettings",
        "h2" | "http" => "/httpSettings",
        _ => "",
    };
    if !settings.is_empty() {
        if let Some(path) = get(&format!("{settings}/path")) {
            query.push(("path", path));
        }
        if let Some(host) = get(&format!("{settings}/host")).or_else(|| get(&format!("{settings}/headers/Host"))) {
            query.push(("host", host));
        }
        if let Some(service) = get(&format!("{settings}/serviceName")) {
            query.push(("serviceName", service));
        }
        if let Some(mode) = get(&format!("{settings}/mode")) {
            query.push(("mode", mode));
        }
    }
    if network == "tcp" && get("/tcpSettings/header/type").as_deref() == Some("http") {
        query.push(("headerType", "http".into()));
    }
}

fn vmess_link(address: &str, port: &str, user: &Value, stream: &Value, name: &str) -> Result<String, String> {
    let s = |v: &Value, path: &str| v.pointer(path).and_then(Value::as_str).unwrap_or_default().to_string();
    let network = Some(s(stream, "/network")).filter(|n| !n.is_empty()).unwrap_or_else(|| "tcp".into());
    let security = s(stream, "/security");
    let settings = format!("/{network}Settings");
    let json = serde_json::json!({
        "v": "2",
        "ps": name,
        "add": address,
        "port": port,
        "id": s(user, "/id"),
        "aid": user.get("alterId").and_then(Value::as_u64).unwrap_or(0).to_string(),
        "scy": Some(s(user, "/security")).filter(|v| !v.is_empty()).unwrap_or_else(|| "auto".into()),
        "net": network,
        "type": "none",
        "host": Some(s(stream, &format!("{settings}/host"))).filter(|v| !v.is_empty()).unwrap_or_else(|| s(stream, &format!("{settings}/headers/Host"))),
        "path": Some(s(stream, &format!("{settings}/path"))).filter(|v| !v.is_empty()).unwrap_or_else(|| s(stream, &format!("{settings}/serviceName"))),
        "tls": if security == "tls" { "tls" } else { "" },
        "sni": s(stream, "/tlsSettings/serverName"),
        "fp": s(stream, "/tlsSettings/fingerprint"),
    });
    if s(user, "/id").is_empty() {
        return Err("no id".into());
    }
    Ok(format!(
        "vmess://{}",
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, json.to_string())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::link::Protocol;

    const CONFIGS: &str = r#"[
      {"remarks": "🇳🇱 Balanced  ",
       "routing": {"balancers": [{"tag": "b", "selector": ["proxy"], "strategy": {"type": "leastPing"}}]},
       "outbounds": [
         {"tag": "proxy", "protocol": "vless",
          "settings": {"address": "a.example", "port": 443, "users": [{"id": "U1", "encryption": "none", "flow": "xtls-rprx-vision"}]},
          "streamSettings": {"network": "tcp", "security": "reality",
            "realitySettings": {"serverName": "sni.example", "publicKey": "PBK", "shortId": "ab", "fingerprint": "chrome"}}},
         {"tag": "proxy-2", "protocol": "hysteria",
          "settings": {"address": "h.example", "port": 443, "version": 2},
          "streamSettings": {"network": "hysteria", "security": "tls",
            "hysteriaSettings": {"version": 2, "auth": "SECRET"},
            "tlsSettings": {"serverName": "h.example", "alpn": ["h3"]}}},
         {"tag": "direct", "protocol": "freedom"}
       ]},
      {"remarks": "Plain WS",
       "outbounds": [
         {"tag": "proxy", "protocol": "vless",
          "settings": {"vnext": [{"address": "w.example", "port": 8443, "users": [{"id": "U2", "encryption": "none"}]}]},
          "streamSettings": {"network": "ws", "security": "tls",
            "tlsSettings": {"serverName": "w.example"},
            "wsSettings": {"path": "/ws?ed=2048", "headers": {"Host": "cdn.example"}}}},
         {"tag": "direct", "protocol": "freedom"}
       ]}
    ]"#;

    #[test]
    fn balancer_becomes_a_group_and_plain_a_server() {
        let servers = connections(CONFIGS).unwrap();
        assert_eq!(servers.len(), 2);

        let group = &servers[0];
        assert_eq!(group.name, "🇳🇱 Balanced");
        assert_eq!(group.members.len(), 2);
        let first = link::parse_link(&group.members[0]).unwrap();
        assert_eq!(first.protocol, Protocol::Vless);
        assert_eq!(first.security.as_deref(), Some("reality"));
        assert!(group.members[0].contains("pbk=PBK") && group.members[0].contains("flow=xtls-rprx-vision"));
        let second = link::parse_link(&group.members[1]).unwrap();
        assert_eq!(second.protocol, Protocol::Hysteria2);

        let plain = &servers[1];
        assert!(plain.members.is_empty());
        assert_eq!(plain.name, "Plain WS");
        assert_eq!(plain.transport.as_deref(), Some("ws"));
        let entry = match crate::proxy::outbound::outbound(plain).unwrap() {
            crate::proxy::outbound::Outbound::Core(v) => v,
            _ => panic!(),
        };
        assert_eq!(entry["ws-opts"]["path"], "/ws");
        assert_eq!(entry["ws-opts"]["headers"]["Host"], "cdn.example");
        assert_eq!(entry["servername"], "w.example");
    }

    #[test]
    fn groups_keep_distinct_policies_and_fallbacks_after_save() {
        use crate::proxy::xcore_config::{config, server_hosts, supports};

        let input = json!({
            "remarks": "Automatic",
            "inbounds": [{"listen": "0.0.0.0", "protocol": "http"}],
            "log": {"access": "/tmp/provider"},
            "dns": {"servers": ["example.org"]},
            "routing": {
                "rules": [{"outboundTag": "direct"}],
                "balancers": [
                    {"tag":"EU", "selector":["eu-", "eu-one"], "fallbackTag":"backup",
                     "strategy":{"type":"leastLoad","settings":{"expected":1,"maxRTT":"2s"}}},
                    {"tag":"US", "selector":["us-"], "strategy":{"type":"roundRobin"}}
                ]
            },
            "burstObservatory": {
                "subjectSelector":["eu-", "us-"],
                "pingConfig":{"destination":"https://probe.example/check","interval":"43s","sampling":4,"timeout":"2s"}
            },
            "outbounds":[
                {"tag":"eu-one","protocol":"socks","settings":{"servers":[{"address":"eu.example","port":1080}]}},
                {"tag":"eu-unsupported","protocol":"not-a-proxy"},
                {"tag":"us-one","protocol":"http","settings":{"servers":[{"address":"us.example","port":8080}]}},
                {"tag":"backup","protocol":"trojan","settings":{"servers":[{"address":"backup.example","port":443,"password":"pw"}]}},
                {"tag":"direct","protocol":"freedom"}
            ]
        });
        let groups = connections(&input.to_string()).unwrap();
        assert_eq!(groups.len(), 2);
        let saved = serde_json::to_string(&groups).unwrap();
        let groups: Vec<Connection> = serde_json::from_str(&saved).unwrap();
        for (i, group) in groups.iter().enumerate() {
            assert!(supports(group));
            assert!(group.is_group());
            assert_eq!(group.members.len(), 1);
            let b = &input["routing"]["balancers"][i];
            assert_eq!(group.name, format!("Automatic · {}", b["tag"].as_str().unwrap()));
            let output = config(group, 1234, Some("en0")).unwrap();
            assert_eq!(output["routing"]["balancers"], json!([b]));
            assert_eq!(output["routing"]["rules"], json!([{"type":"field","inboundTag":["in"],"balancerTag":b["tag"]}]));
            assert_eq!(output["burstObservatory"], input["burstObservatory"]);
            assert_eq!(output["inbounds"][0]["listen"], "127.0.0.1");
            assert_eq!(output["inbounds"][0]["port"], 1234);
            assert!(output.get("dns").is_none());
            assert!(output["log"].get("access").is_none());
            for proxy in output["outbounds"].as_array().unwrap() {
                assert_eq!(proxy["streamSettings"]["sockopt"]["interface"], "en0");
            }
        }
        assert_eq!(server_hosts(&groups[0]), ["backup.example", "eu.example"]);
        assert_eq!(server_hosts(&groups[1]), ["us.example"]);
    }

    #[test]
    fn native_transport_and_observatory_are_not_rebuilt_from_links() {
        use crate::proxy::xcore_config::config;

        let mut input: Value = serde_json::from_str(CONFIGS).unwrap();
        let auto = &mut input[0];
        auto["observatory"] = json!({
            "subjectSelector":["proxy"], "probeUrl":"https://probe.example/test",
            "probeInterval":"11s", "enableConcurrency":true
        });
        let plain = &mut input[1]["outbounds"][0];
        plain["mux"] = json!({"enabled":true, "concurrency":4});
        plain["sendThrough"] = json!("192.0.2.1");
        let stream = &mut plain["streamSettings"];
        stream["wsSettings"]["headers"]["X-Extra"] = json!("value");
        stream["tlsSettings"]["minVersion"] = json!("1.3");
        stream["tlsSettings"]["masterKeyLog"] = json!("private-file");
        stream["tlsSettings"]["certificates"] = json!([{"keyFile":"private-file"}]);
        stream["sockopt"] = json!({"interface":"other", "tcpFastOpen":true});

        let servers = connections(&input.to_string()).unwrap();
        let group = config(&servers[0], 1234, None).unwrap();
        assert_eq!(group["observatory"], input[0]["observatory"]);
        assert!(group.get("burstObservatory").is_none());
        assert_eq!(group["outbounds"][1]["streamSettings"]["hysteriaSettings"]["auth"], "SECRET");
        let plain = config(&servers[1], 1234, None).unwrap();
        let proxy = &plain["outbounds"][0];
        assert_eq!(proxy["mux"]["concurrency"], 4);
        assert!(proxy.get("sendThrough").is_none());
        let stream = &proxy["streamSettings"];
        assert_eq!(stream["wsSettings"]["headers"]["X-Extra"], "value");
        assert_eq!(stream["tlsSettings"]["minVersion"], "1.3");
        assert_eq!(stream["sockopt"], json!({"tcpFastOpen":true}));
        assert!(!plain.to_string().contains("private-file"));
    }

    #[test]
    fn shorthand_endpoints_run_with_native_credentials_and_transport() {
        let input = json!({
            "routing":{"balancers":[{"tag":"Automatic","selector":["p"],"strategy":{"type":"leastping"}}]},
            "outbounds":[
                {"tag":"p1","protocol":"vless","settings":{"address":"a.example","port":443,"id":"a","flow":"vision"},
                 "streamSettings":{"network":"xhttp","xhttpSettings":{"path":"/rpc","extra":{"xPaddingBytes":"30-90"}}}},
                {"tag":"p2","protocol":"socks","settings":{"address":"b.example","port":1080,"user":"me","pass":"pw"}},
                {"tag":"p3","protocol":"hysteria2","settings":{"address":"c.example","port":443,"password":"auth"}}
            ]
        });
        let groups = connections(&input.to_string()).unwrap();
        assert_eq!(groups[0].name, "Automatic");
        let config = crate::proxy::xcore_config::config(&groups[0], 1080, None).unwrap();
        let proxies = &config["outbounds"];
        let user = &proxies[0]["settings"]["vnext"][0]["users"][0];
        assert_eq!(user["id"], "a");
        assert_eq!(user["flow"], "vision");
        assert_eq!(proxies[0]["streamSettings"]["xhttpSettings"]["extra"]["xPaddingBytes"], "30-90");
        assert_eq!(proxies[1]["settings"]["servers"][0]["users"][0]["pass"], "pw");
        assert_eq!(proxies[2]["protocol"], "hysteria");
        assert_eq!(proxies[2]["streamSettings"]["hysteriaSettings"]["auth"], "auth");
        assert_eq!(config["burstObservatory"]["subjectSelector"], json!(["p"]));
    }

    #[test]
    fn malformed_groups_never_become_an_unrelated_server() {
        let mut input: Value = serde_json::from_str(CONFIGS).unwrap();
        input[0]["routing"]["balancers"] = json!([
            {"tag":"broken","selector":[]},
            {"tag":"unknown","selector":["proxy"],"strategy":{"type":"unsupported"}},
            {"tag":"unsafe","selector":["proxy"],"fallbackTag":"direct"},
            {"tag":"missing","selector":["other"]},
            {"tag":"valid","selector":["proxy"],"strategy":{"type":"random"}}
        ]);
        let servers = connections(&input.to_string()).unwrap();
        assert_eq!(servers.len(), 2);
        let config = crate::proxy::xcore_config::config(&servers[0], 1080, None).unwrap();
        assert_eq!(config["routing"]["balancers"][0]["tag"], "valid");
        assert!(config.get("burstObservatory").is_none());
        assert_eq!(servers[1].name, "Plain WS");
    }

    #[test]
    fn links_are_not_json() {
        assert!(connections("vless://a@b:1#x").is_none());
    }
}
