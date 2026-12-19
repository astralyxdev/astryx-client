//! The part of a provider's Xray config that can run behind Astryx's SOCKS
//! listener. Never import listeners, logging, API, DNS or routing rules.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    /// Selected proxy outbounds only, including any separate fallback.
    pub outbounds: Vec<Value>,
    pub balancer: Option<Balancer>,
    pub observatory: Option<Value>,
    pub burst_observatory: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Balancer {
    pub tag: String,
    pub selector: Vec<String>,
    #[serde(default)]
    pub strategy: Strategy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_tag: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Strategy {
    #[serde(rename = "type", default)]
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<Value>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    #[default]
    Random,
    #[serde(alias = "roundrobin")]
    RoundRobin,
    #[serde(alias = "leastping")]
    LeastPing,
    #[serde(alias = "leastload")]
    LeastLoad,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Random => "Random",
            Self::RoundRobin => "Round robin",
            Self::LeastPing => "Lowest latency",
            Self::LeastLoad => "Lowest load",
        }
    }

    pub fn needs_probes(self) -> bool {
        matches!(self, Self::LeastPing | Self::LeastLoad)
    }
}

impl Balancer {
    pub fn parse(value: &Value) -> Result<Self, &'static str> {
        let mut b: Self = serde_json::from_value(value.clone())
            .map_err(|_| "invalid balancer or unsupported selection strategy")?;
        if b.tag.trim().is_empty() || b.selector.is_empty() || b.selector.iter().any(|s| s.is_empty()) {
            return Err("missing balancer tag or selector");
        }
        b.fallback_tag = b.fallback_tag.filter(|s| !s.is_empty());
        Ok(b)
    }

    pub fn selects(&self, tag: &str) -> bool {
        self.selector.iter().any(|prefix| tag.starts_with(prefix))
    }
}

fn fields(source: &Value, keys: &[&str]) -> Value {
    Value::Object(keys.iter().filter_map(|&key| {
        source.get(key).filter(|v| !v.is_null()).map(|v| (key.to_owned(), v.clone()))
    }).collect())
}

// Xray's JSON decoder also accepts mixed-case field names.
fn has_download_settings(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            (key.eq_ignore_ascii_case("downloadSettings") && !value.is_null()) || has_download_settings(value)
        }),
        Value::Array(values) => values.iter().any(has_download_settings),
        _ => false,
    }
}

/// Convert the single-endpoint shorthand used by some panels to Xray's
/// conventional shape without projecting users onto a share link.
fn normalize_endpoint(protocol: &str, settings: &mut Value) -> Result<(), &'static str> {
    if matches!(protocol, "hysteria" | "hysteria2") {
        if let Some(servers) = settings["servers"].as_array() {
            if servers.len() != 1 {
                return Err("expected one Hysteria 2 endpoint");
            }
            *settings = servers[0].clone();
        }
        return Ok(());
    }
    let vnext = matches!(protocol, "vmess" | "vless");
    let key = if vnext { "vnext" } else { "servers" };
    if settings[key].is_array() {
        return Ok(());
    }
    if !settings["address"].is_string() {
        return Err("invalid endpoint format");
    }
    let mut endpoint = settings.take();
    if endpoint["users"].is_null() && (vnext || matches!(protocol, "http" | "socks") && endpoint.get("user").is_some()) {
        let user = endpoint.as_object_mut().ok_or("invalid user")?;
        let address = user.remove("address");
        let port = user.remove("port");
        if protocol == "vless" && !user.contains_key("encryption") {
            user.insert("encryption".into(), json!("none"));
        }
        endpoint = json!({ "address": address, "port": port, "users": [user] });
    }
    settings[key] = Value::Array(vec![endpoint]);
    Ok(())
}

/// Only called for recognized proxy protocols. Keep the native user lists,
/// mux and transport options that have no share-link representation.
pub fn proxy(source: &Value) -> Result<Value, &'static str> {
    let stream = &source["streamSettings"];
    if !(stream.is_null() || stream.is_object()) {
        return Err("invalid stream settings");
    }
    if [source.pointer("/proxySettings/tag"), stream.pointer("/sockopt/dialerProxy")]
        .into_iter().flatten().any(|v| v.as_str().is_some_and(|s| !s.is_empty()))
    {
        return Err("chained proxies are not supported");
    }
    let mut entry = fields(source, &["protocol", "tag", "settings", "mux"]);
    let protocol = source["protocol"].as_str().ok_or("missing protocol")?;
    normalize_endpoint(protocol, &mut entry["settings"])?;
    let mut safe = fields(stream, &[
        "network", "security", "tcpSettings", "rawSettings", "kcpSettings", "wsSettings",
        "httpSettings", "grpcSettings", "httpupgradeSettings", "quicSettings", "hysteriaSettings",
    ]);
    for key in ["xhttpSettings", "splithttpSettings"] {
        if let Some(http) = stream.get(key) {
            // A second transport would need its own filtering and TUN binding.
            if has_download_settings(http) {
                return Err("separate XHTTP download transports are not supported");
            }
            safe[key] = http.clone();
        }
    }
    // Never let a subscription name local certificate/key/log files or
    // choose an outbound interface. The latter belongs to the TUN session.
    if let Some(tls) = stream.get("tlsSettings") {
        safe["tlsSettings"] = fields(tls, &[
            "serverName", "alpn", "fingerprint", "allowInsecure", "minVersion", "maxVersion",
            "cipherSuites", "disableSystemRoot", "enableSessionResumption", "rejectUnknownSni",
            "pinnedPeerCertificateChainSha256", "pinnedPeerCertificatePublicKeySha256",
            "pinnedPeerCertSha256", "verifyPeerCertInNames", "echConfigList", "echForceQuery",
        ]);
    }
    if let Some(reality) = stream.get("realitySettings") {
        safe["realitySettings"] = fields(reality, &[
            "serverName", "fingerprint", "publicKey", "password", "shortId", "spiderX",
            "mldsa65Verify",
        ]);
    }
    if let Some(opts) = stream.get("sockopt") {
        safe["sockopt"] = fields(opts, &[
            "tcpFastOpen", "tcpKeepAliveInterval", "tcpKeepAliveIdle", "tcpNoDelay", "tcpMptcp",
            "tcpUserTimeout", "domainStrategy", "happyEyeballs",
        ]);
    }
    // Some panels use the share-link name and password field for HY2.
    if matches!(protocol, "hysteria" | "hysteria2") {
        entry["protocol"] = json!("hysteria");
        let settings = &mut entry["settings"];
        settings["version"] = json!(2);
        safe["network"] = json!("hysteria");
        if safe["hysteriaSettings"]["auth"].is_null() {
            let password = settings["password"].as_str().ok_or("missing Hysteria 2 password")?;
            if !matches!(safe["hysteriaSettings"], Value::Null | Value::Object(_)) {
                return Err("invalid Hysteria 2 settings");
            }
            safe["hysteriaSettings"]["version"] = json!(2);
            safe["hysteriaSettings"]["auth"] = json!(password);
        }
        if safe.get("security").is_none() {
            safe["security"] = json!("tls");
        }
    }
    entry["streamSettings"] = safe;
    Ok(entry)
}

impl Profile {
    pub fn new(outbounds: Vec<Value>, balancer: Option<Balancer>, config: &Value) -> Result<Self, &'static str> {
        let mut observatory = None;
        let mut burst_observatory = None;
        if let Some(b) = &balancer {
            for (key, target) in [("observatory", &mut observatory), ("burstObservatory", &mut burst_observatory)] {
                let source = &config[key];
                if source.is_null() {
                    continue;
                }
                if !source.is_object() {
                    return Err("invalid health check");
                }
                let mut check = if key == "observatory" {
                    fields(source, &["subjectSelector", "probeUrl", "probeInterval", "enableConcurrency"])
                } else {
                    let mut check = fields(source, &["subjectSelector"]);
                    check["pingConfig"] = fields(&source["pingConfig"], &[
                        "destination", "connectivity", "interval", "timeout", "sampling",
                    ]);
                    check
                };
                if check["subjectSelector"].is_null() {
                    check["subjectSelector"] = json!(b.selector);
                }
                for path in ["/probeUrl", "/pingConfig/destination", "/pingConfig/connectivity"] {
                    if let Some(url) = check.pointer(path).and_then(Value::as_str)
                        && !url.is_empty()
                        && !url::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
                    {
                        return Err("unsupported health check URL");
                    }
                }
                *target = Some(check);
            }
        }
        Ok(Self { outbounds, balancer, observatory, burst_observatory })
    }
}
