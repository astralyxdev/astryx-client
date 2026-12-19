//! WireGuard and AmneziaWG: `.conf` files (`[Interface]` / `[Peer]`),
//! Amnezia's `vpn://` exports and `wireguard://` links all become one
//! `wireguard://` link, which Astryx stores like any other server.
//!
//! Plain WireGuard runs in clash-rs; AmneziaWG (WireGuard with junk
//! packets, padded handshakes and custom headers: `Jc`, `S1`, `H1`…) runs in
//! mihomo, which implements those options.

use std::collections::BTreeMap;
use std::io::Read;

use base64::Engine;
use serde_json::{Map, Value, json};
use url::Url;

use super::link::decode_base64;

/// AmneziaWG's options, as `.conf` files name them (lowercase in links).
const AMNEZIA_KEYS: [&str; 19] = [
    "jc", "jmin", "jmax", "s1", "s2", "s3", "s4", "h1", "h2", "h3", "h4", "i1", "i2", "i3", "i4", "i5", "j1", "j2",
    "j3",
];

/// A WireGuard config, whichever way it came in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub private_key: String,
    pub public_key: String,
    pub preshared_key: Option<String>,
    /// Interface addresses with prefix (`10.8.0.2/32`, `fd00::2/128`).
    pub addresses: Vec<String>,
    pub dns: Vec<String>,
    pub mtu: Option<u16>,
    pub allowed_ips: Vec<String>,
    pub reserved: Option<Vec<u8>>,
    pub keepalive: Option<u16>,
    /// AmneziaWG options (`jc` → "4"); empty for plain WireGuard.
    pub amnezia: BTreeMap<String, String>,
}

impl Config {
    /// Any option set to something other than plain WireGuard's values
    /// (counts and sizes 0, headers H1–H4 = 1–4).
    pub fn is_amnezia(&self) -> bool {
        self.amnezia.iter().any(|(key, value)| {
            let plain = match key.as_str() {
                "h1" => "1",
                "h2" => "2",
                "h3" => "3",
                "h4" => "4",
                k if k.starts_with('i') || k.starts_with('j') && k != "jc" && k != "jmin" && k != "jmax" => "",
                _ => "0",
            };
            !value.is_empty() && value != plain
        })
    }

    /// The `wireguard://` link Astryx stores.
    pub fn to_link(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let mut url = Url::parse(&format!("wireguard://{host}:{}", self.port)).expect("valid host");
        url.set_username(&percent(&self.private_key)).ok();
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("publickey", &self.public_key);
            if let Some(psk) = &self.preshared_key {
                q.append_pair("presharedkey", psk);
            }
            q.append_pair("address", &self.addresses.join(","));
            if !self.dns.is_empty() {
                q.append_pair("dns", &self.dns.join(","));
            }
            if let Some(mtu) = self.mtu {
                q.append_pair("mtu", &mtu.to_string());
            }
            if !self.allowed_ips.is_empty() {
                q.append_pair("allowedips", &self.allowed_ips.join(","));
            }
            if let Some(reserved) = &self.reserved {
                q.append_pair("reserved", &reserved.iter().map(u8::to_string).collect::<Vec<_>>().join(","));
            }
            if let Some(keepalive) = self.keepalive {
                q.append_pair("keepalive", &keepalive.to_string());
            }
            for (key, value) in &self.amnezia {
                q.append_pair(key, value);
            }
        }
        url.set_fragment(Some(&self.name));
        url.to_string()
    }

    /// From a `wireguard://` (or `wg://`) link.
    pub fn from_link(link: &str) -> Result<Config, String> {
        let link = link.trim();
        let (_, rest) = link.split_once("://").ok_or("not a link")?;
        let url = Url::parse(&format!("wireguard://{rest}")).map_err(|e| format!("invalid link: {e}"))?;
        let host = url
            .host_str()
            .ok_or("missing server address")?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        let port = url.port().unwrap_or(51820);
        let query: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
        let get = |keys: &[&str]| keys.iter().find_map(|k| query.get(*k)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let list = |keys: &[&str]| -> Vec<String> {
            get(keys)
                .map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
                .unwrap_or_default()
        };
        let private_key = percent_encoding::percent_decode_str(url.username()).decode_utf8_lossy().to_string();
        let private_key = Some(private_key)
            .filter(|k| !k.is_empty())
            .or_else(|| get(&["privatekey", "secretKey"]))
            .ok_or("missing private key")?;
        let addresses = list(&["address", "ip", "local_address"]);
        Ok(Config {
            name: url
                .fragment()
                .map(|f| percent_encoding::percent_decode_str(f).decode_utf8_lossy().trim().to_string())
                .unwrap_or_default(),
            host,
            port,
            private_key,
            public_key: get(&["publickey", "peer_public_key", "publicKey"]).ok_or("missing the server's public key")?,
            preshared_key: get(&["presharedkey", "pre_shared_key", "preSharedKey"]),
            addresses: if addresses.is_empty() { vec!["10.0.0.2/32".into()] } else { addresses.into_iter().map(with_prefix).collect() },
            dns: list(&["dns"]),
            mtu: get(&["mtu"]).and_then(|v| v.parse().ok()),
            allowed_ips: list(&["allowedips", "allowed_ips"]),
            reserved: get(&["reserved"]).and_then(|v| parse_reserved(&v)),
            keepalive: get(&["keepalive", "persistentkeepalive"]).and_then(|v| v.parse().ok()),
            amnezia: AMNEZIA_KEYS
                .iter()
                .filter_map(|k| query.get(*k).map(|v| (k.to_string(), v.trim().to_string())))
                .collect(),
        })
    }

    /// From a `.conf` file's text.
    pub fn from_conf(text: &str, name: &str) -> Result<Config, String> {
        let mut section = String::new();
        let mut interface: BTreeMap<String, String> = BTreeMap::new();
        let mut peer: BTreeMap<String, String> = BTreeMap::new();
        let mut peers = 0;
        for line in text.lines() {
            let line = line.split(['#', ';']).next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_ascii_lowercase();
                if section == "peer" {
                    peers += 1;
                }
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim().to_string());
            match section.as_str() {
                "interface" => {
                    // Repeated keys (Address, DNS) add up.
                    interface
                        .entry(key)
                        .and_modify(|v| {
                            v.push(',');
                            v.push_str(&value)
                        })
                        .or_insert(value);
                }
                // The first peer only: one server per config.
                "peer" if peers == 1 => {
                    peer.insert(key, value);
                }
                _ => {}
            }
        }
        if interface.is_empty() || peer.is_empty() {
            return Err("not a WireGuard config ([Interface] and [Peer] are needed)".into());
        }
        let list = |v: Option<&String>| -> Vec<String> {
            v.map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
                .unwrap_or_default()
        };
        let endpoint = peer.get("endpoint").ok_or("the [Peer] has no Endpoint")?;
        let (host, port) = split_endpoint(endpoint)?;
        Ok(Config {
            name: name.to_string(),
            host,
            port,
            private_key: interface.get("privatekey").cloned().ok_or("the [Interface] has no PrivateKey")?,
            public_key: peer.get("publickey").cloned().ok_or("the [Peer] has no PublicKey")?,
            preshared_key: peer.get("presharedkey").cloned(),
            addresses: list(interface.get("address")).into_iter().map(with_prefix).collect(),
            dns: list(interface.get("dns")),
            mtu: interface.get("mtu").and_then(|v| v.parse().ok()),
            allowed_ips: list(peer.get("allowedips")),
            reserved: None,
            keepalive: peer.get("persistentkeepalive").and_then(|v| v.parse().ok()),
            amnezia: AMNEZIA_KEYS
                .iter()
                .filter_map(|k| interface.get(*k).map(|v| (k.to_string(), v.clone())))
                .collect(),
        })
    }

    /// clash-rs's `wireguard` proxy entry (plain WireGuard).
    pub fn clash_entry(&self, name: &str) -> Value {
        let (v4, v6) = self.split_addresses();
        let mut entry = Map::new();
        entry.insert("name".into(), json!(name));
        entry.insert("type".into(), json!("wireguard"));
        entry.insert("server".into(), json!(self.host));
        entry.insert("port".into(), json!(self.port));
        entry.insert("private-key".into(), json!(self.private_key));
        entry.insert("public-key".into(), json!(self.public_key));
        entry.insert("ip".into(), json!(v4.unwrap_or_else(|| "10.0.0.2/32".into())));
        if let Some(v6) = v6 {
            entry.insert("ipv6".into(), json!(v6));
        }
        if let Some(psk) = &self.preshared_key {
            entry.insert("preshared-key".into(), json!(psk));
        }
        if let Some(mtu) = self.mtu {
            entry.insert("mtu".into(), json!(mtu));
        }
        if let Some(reserved) = &self.reserved {
            entry.insert("reserved-bits".into(), json!(reserved));
        }
        entry.insert("udp".into(), json!(true));
        // Names resolve inside the tunnel, like the WireGuard app does.
        entry.insert("remote-dns-resolve".into(), json!(true));
        entry.insert("dns".into(), json!(self.dns_or_default()));
        if !self.allowed_ips.is_empty() {
            entry.insert("allowed-ips".into(), json!(self.allowed_ips));
        }
        Value::Object(entry)
    }

    /// mihomo's `wireguard` proxy entry, with `amnezia-wg-option`.
    pub fn mihomo_entry(&self, name: &str) -> Value {
        let (v4, v6) = self.split_addresses();
        let strip = |a: String| a.split('/').next().unwrap_or_default().to_string();
        let mut entry = json!({
            "name": name,
            "type": "wireguard",
            "server": self.host,
            "port": self.port,
            "private-key": self.private_key,
            "public-key": self.public_key,
            "ip": strip(v4.unwrap_or_else(|| "10.0.0.2/32".into())),
            "udp": true,
            "remote-dns-resolve": true,
            "dns": self.dns_or_default(),
        });
        if let Some(v6) = v6 {
            entry["ipv6"] = json!(strip(v6));
        }
        if let Some(psk) = &self.preshared_key {
            entry["pre-shared-key"] = json!(psk);
        }
        if let Some(mtu) = self.mtu {
            entry["mtu"] = json!(mtu);
        }
        if let Some(reserved) = &self.reserved {
            entry["reserved"] = json!(reserved);
        }
        if let Some(keepalive) = self.keepalive {
            entry["persistent-keepalive"] = json!(keepalive);
        }
        if !self.allowed_ips.is_empty() {
            entry["allowed-ips"] = json!(self.allowed_ips);
        }
        if !self.amnezia.is_empty() {
            let mut options = Map::new();
            for (key, value) in &self.amnezia {
                // Counts and sizes are numbers; headers (`5-10` ranges) and
                // `i1`… packets stay text.
                let number = matches!(key.as_str(), "jc" | "jmin" | "jmax" | "s1" | "s2" | "s3" | "s4")
                    .then(|| value.parse::<u64>().ok())
                    .flatten();
                let value = match number {
                    Some(n) => json!(n),
                    None if key.starts_with('h') => value.parse::<u64>().map(|n| json!(n)).unwrap_or(json!(value)),
                    None => json!(value),
                };
                options.insert(key.clone(), value);
            }
            entry["amnezia-wg-option"] = Value::Object(options);
        }
        entry
    }

    fn split_addresses(&self) -> (Option<String>, Option<String>) {
        let v4 = self.addresses.iter().find(|a| !a.contains(':')).cloned();
        let v6 = self.addresses.iter().find(|a| a.contains(':')).cloned();
        (v4, v6)
    }

    fn dns_or_default(&self) -> Vec<String> {
        let dns: Vec<String> = self.dns.iter().filter(|d| d.parse::<std::net::IpAddr>().is_ok()).cloned().collect();
        if dns.is_empty() { vec!["1.1.1.1".into(), "8.8.8.8".into()] } else { dns }
    }
}

/// The configs in an Amnezia `vpn://` export (base64url of a compressed
/// JSON with one config per protocol "container"), as `.conf` texts.
pub fn from_amnezia_export(token: &str) -> Result<Vec<Config>, String> {
    let payload = token.trim().trim_start_matches("vpn://");
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .map_err(|_| "the vpn:// key isn't valid")?;
    // Qt's qCompress: a 4-byte length, then zlib. Plain JSON also happens.
    let json = if bytes.first() == Some(&b'{') {
        String::from_utf8(bytes).map_err(|_| "the vpn:// key isn't valid")?
    } else {
        let mut text = String::new();
        flate2::read::ZlibDecoder::new(bytes.get(4..).ok_or("the vpn:// key is too short")?)
            .read_to_string(&mut text)
            .map_err(|_| "couldn't unpack the vpn:// key")?;
        text
    };
    let root: Value = serde_json::from_str(&json).map_err(|_| "the vpn:// key has no config in it")?;
    let base_name = root
        .get("description")
        .or_else(|| root.get("hostName"))
        .and_then(Value::as_str)
        .unwrap_or("Amnezia")
        .to_string();
    let mut configs = Vec::new();
    for container in root.get("containers").and_then(Value::as_array).into_iter().flatten() {
        for key in ["awg", "wireguard"] {
            let Some(last) = container.pointer(&format!("/{key}/last_config")).and_then(Value::as_str) else {
                continue;
            };
            let Ok(inner) = serde_json::from_str::<Value>(last) else {
                continue;
            };
            if let Some(conf) = inner.get("config").and_then(Value::as_str) {
                // The config names the host as $SERVER_IP_ADDRESS sometimes.
                let host = inner.get("hostName").and_then(Value::as_str).unwrap_or_default();
                let conf = conf.replace("$SERVER_IP_ADDRESS", host);
                configs.push(Config::from_conf(&conf, &base_name)?);
            }
        }
    }
    if configs.is_empty() {
        return Err("the vpn:// key has no WireGuard or AmneziaWG config (other Amnezia protocols aren't supported)".into());
    }
    Ok(configs)
}

/// Whether pasted or imported text is a `.conf` file.
pub fn looks_like_conf(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("[interface]") && lower.contains("[peer]")
}

fn with_prefix(address: String) -> String {
    if address.contains('/') {
        address
    } else if address.contains(':') {
        format!("{address}/128")
    } else {
        format!("{address}/32")
    }
}

fn split_endpoint(endpoint: &str) -> Result<(String, u16), String> {
    let endpoint = endpoint.trim();
    let (host, port) = if let Some(rest) = endpoint.strip_prefix('[') {
        let (host, port) = rest.split_once("]:").ok_or("the Endpoint isn't host:port")?;
        (host, port)
    } else {
        endpoint.rsplit_once(':').ok_or("the Endpoint isn't host:port")?
    };
    Ok((host.to_string(), port.parse().map_err(|_| "the Endpoint's port isn't a number")?))
}

fn parse_reserved(value: &str) -> Option<Vec<u8>> {
    let numbers: Vec<u8> = value.split(',').filter_map(|v| v.trim().parse().ok()).collect();
    if numbers.len() == 3 {
        return Some(numbers);
    }
    // Some links carry it as base64 of the three bytes.
    decode_base64(value).map(|s| s.into_bytes()).filter(|b| b.len() == 3)
}

fn percent(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AWG: &str = "[Interface]
PrivateKey = cHJpdmF0ZWtleXByaXZhdGVrZXlwcml2YXRla2V5MDA=
Address = 10.8.1.2/32
DNS = 1.1.1.1, 1.0.0.1
Jc = 4
Jmin = 10
Jmax = 50
S1 = 81
S2 = 22
H1 = 1131420357
H2 = 2041566346
H3 = 1418291745
H4 = 1903391003

[Peer]
PublicKey = cHVibGlja2V5cHVibGlja2V5cHVibGlja2V5cHViMDA=
PresharedKey = cHNrcHNrcHNrcHNrcHNrcHNrcHNrcHNrcHNrcHNrMDA=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 203.0.113.7:47108
PersistentKeepalive = 25
";

    #[test]
    fn amnezia_conf_round_trips_through_a_link() {
        let config = Config::from_conf(AWG, "Home").unwrap();
        assert!(config.is_amnezia());
        assert_eq!((config.host.as_str(), config.port), ("203.0.113.7", 47108));
        assert_eq!(config.dns, vec!["1.1.1.1", "1.0.0.1"]);
        let link = config.to_link();
        assert!(link.starts_with("wireguard://"));
        let back = Config::from_link(&link).unwrap();
        assert_eq!(back, config);
        let entry = back.mihomo_entry("awg");
        assert_eq!(entry["amnezia-wg-option"]["jc"], 4);
        assert_eq!(entry["amnezia-wg-option"]["h1"], 1131420357u64);
        assert_eq!(entry["ip"], "10.8.1.2");
        assert_eq!(entry["persistent-keepalive"], 25);
    }

    #[test]
    fn plain_wireguard_is_not_amnezia() {
        let plain: String = AWG.lines().filter(|l| !l.starts_with(['J', 'S', 'H'])).collect::<Vec<_>>().join("\n");
        let config = Config::from_conf(&plain, "WG").unwrap();
        assert!(!config.is_amnezia());
        let entry = config.clash_entry("PROXY");
        assert_eq!(entry["ip"], "10.8.1.2/32");
        assert_eq!(entry["preshared-key"].as_str().map(str::len), Some(44));
        // Amnezia's "off" values count as plain WireGuard.
        let zeros = format!("{plain}").replace("[Peer]", "Jc = 0\nS1 = 0\nH1 = 1\nH2 = 2\n[Peer]");
        assert!(!Config::from_conf(&zeros, "WG").unwrap().is_amnezia());
    }

    #[test]
    fn amnezia_export_with_compression() {
        use std::io::Write;
        let inner = json!({ "config": AWG.replace("203.0.113.7", "$SERVER_IP_ADDRESS"), "hostName": "203.0.113.9" });
        let root = json!({ "description": "My Amnezia", "containers": [{ "awg": { "last_config": inner.to_string() } }] });
        let raw = root.to_string().into_bytes();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&raw).unwrap();
        let mut packed = (raw.len() as u32).to_be_bytes().to_vec();
        packed.extend(z.finish().unwrap());
        let token = format!("vpn://{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(packed));
        let configs = from_amnezia_export(&token).unwrap();
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0].name, "My Amnezia");
        assert_eq!(configs[0].host, "203.0.113.9");
        assert!(configs[0].is_amnezia());
    }

    #[test]
    fn hiddify_style_link() {
        let c = Config::from_link(
            "wireguard://cHJpdmF0ZQ%3D%3D@wg.example:51820?publickey=cHVibGlj&address=172.16.0.2,2606:4700::2&reserved=1,2,3&mtu=1280#Warp",
        )
        .unwrap();
        assert_eq!(c.private_key, "cHJpdmF0ZQ==");
        assert_eq!(c.addresses, vec!["172.16.0.2/32", "2606:4700::2/128"]);
        assert_eq!(c.reserved, Some(vec![1, 2, 3]));
        assert_eq!(c.name, "Warp");
        assert!(!c.is_amnezia());
    }
}
