//! How the core is set up, beyond the server and rules: the local port,
//! sharing with the network, DNS and TUN details, and overrides applied to
//! every server. Edited on the Settings page; every field has a default so
//! older saved data and older helpers keep working.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warning,
    #[default]
    Info,
    Debug,
}

impl LogLevel {
    pub const ALL: [LogLevel; 4] = [LogLevel::Error, LogLevel::Warning, LogLevel::Info, LogLevel::Debug];

    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Error => "Errors",
            LogLevel::Warning => "Warnings",
            LogLevel::Info => "Info",
            LogLevel::Debug => "Debug",
        }
    }

    fn core(self) -> &'static str {
        match self {
            LogLevel::Error => "error",
            LogLevel::Warning => "warning",
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
        }
    }
}

/// A server option forced on or off for every server, or left to its link.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Override {
    #[default]
    Link,
    On,
    Off,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CoreSettings {
    /// The local HTTP + SOCKS5 port; `None` picks a free one each time.
    pub port: Option<u16>,
    /// Lets other devices on the network use the local port.
    pub allow_lan: bool,
    /// IPv6 destinations.
    pub ipv6: bool,
    /// Local, private and link-local addresses never go through the server.
    pub bypass_lan: bool,
    pub log_level: LogLevel,
    /// DNS servers used in TUN mode (plain IPs, `https://…`, `tls://…`).
    pub dns: Vec<String>,
    /// Domains answered with real addresses instead of stand-ins (TUN).
    pub fake_ip_filter: Vec<String>,
    pub mtu: u16,
    /// UDP through the server (games, calls, QUIC).
    pub udp: Override,
    /// Accept servers whose TLS certificate doesn't verify.
    pub skip_cert_verify: Override,
    /// Xray carries VLESS, VMess, Trojan, Shadowsocks and Hysteria 2 (the
    /// reference implementation). Provider-defined balancers require it.
    pub use_xray: bool,
}

impl Default for CoreSettings {
    fn default() -> Self {
        CoreSettings {
            port: None,
            allow_lan: false,
            ipv6: true,
            bypass_lan: true,
            log_level: LogLevel::Info,
            dns: vec!["1.1.1.1".into(), "8.8.8.8".into(), "https://1.1.1.1/dns-query".into()],
            fake_ip_filter: vec!["*.local".into(), "localhost".into(), "*.lan".into(), "*.home.arpa".into()],
            mtu: 1500,
            udp: Override::Link,
            skip_cert_verify: Override::Link,
            use_xray: true,
        }
    }
}

/// Never through the server when `bypass_lan` is on.
const LAN: [&str; 7] = [
    "127.0.0.0/8",
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "169.254.0.0/16",
    "100.64.0.0/10",
    "224.0.0.0/4",
];

impl CoreSettings {
    /// Applies the overrides to one outbound entry.
    pub fn apply_to_outbound(&self, entry: &mut Value) {
        let Some(map) = entry.as_object_mut() else {
            return;
        };
        match self.udp {
            Override::Link => {}
            Override::On => {
                map.insert("udp".into(), json!(true));
            }
            Override::Off => {
                map.insert("udp".into(), json!(false));
            }
        }
        // Only where the protocol has TLS to verify.
        if map.contains_key("skip-cert-verify") || map.contains_key("tls") || map.contains_key("sni") {
            match self.skip_cert_verify {
                Override::Link => {}
                Override::On => {
                    map.insert("skip-cert-verify".into(), json!(true));
                }
                Override::Off => {
                    map.insert("skip-cert-verify".into(), json!(false));
                }
            }
        }
    }

    /// Rules placed before the user's (local traffic stays local).
    pub fn leading_rules(&self) -> Vec<String> {
        if !self.bypass_lan {
            return Vec::new();
        }
        let mut rules: Vec<String> = LAN.iter().map(|net| format!("IP-CIDR,{net},DIRECT,no-resolve")).collect();
        if self.ipv6 {
            rules.push("IP-CIDR6,fc00::/7,DIRECT,no-resolve".into());
            rules.push("IP-CIDR6,fe80::/10,DIRECT,no-resolve".into());
        }
        rules
    }

    /// The general part of the core's config.
    pub fn apply_to_config(&self, config: &mut Value, tun: bool) {
        config["allow-lan"] = json!(self.allow_lan);
        config["bind-address"] = json!(if self.allow_lan { "*" } else { "127.0.0.1" });
        config["ipv6"] = json!(self.ipv6);
        config["log-level"] = json!(self.log_level.core());
        if tun {
            let dns: Vec<&String> = self.dns.iter().filter(|s| !s.trim().is_empty()).collect();
            // Plain addresses resolve the encrypted servers' own names.
            let plain: Vec<&String> = dns.iter().copied().filter(|s| !s.contains("://")).collect();
            config["tun"]["mtu"] = json!(self.mtu.clamp(576, 9000));
            config["dns"]["nameserver"] = json!(if dns.is_empty() { Self::default().dns } else { dns.into_iter().cloned().collect() });
            config["dns"]["default-nameserver"] = json!(if plain.is_empty() {
                vec!["1.1.1.1".to_string(), "8.8.8.8".to_string()]
            } else {
                plain.into_iter().cloned().collect()
            });
            config["dns"]["fake-ip-filter"] = json!(self.fake_ip_filter);
            config["dns"]["ipv6"] = json!(self.ipv6);
        }
    }
}

/// "a, b\nc" → ["a", "b", "c"].
pub fn parse_list(text: &str) -> Vec<String> {
    text.split([',', '\n', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_only_touch_what_they_name() {
        let mut vless = json!({"type": "vless", "udp": true, "tls": true, "skip-cert-verify": false});
        let mut ss = json!({"type": "ss", "udp": true});
        let settings = CoreSettings {
            udp: Override::Off,
            skip_cert_verify: Override::On,
            ..Default::default()
        };
        settings.apply_to_outbound(&mut vless);
        settings.apply_to_outbound(&mut ss);
        assert_eq!(vless["udp"], false);
        assert_eq!(vless["skip-cert-verify"], true);
        assert_eq!(ss["udp"], false);
        assert!(ss.get("skip-cert-verify").is_none());
    }

    #[test]
    fn old_saved_data_gets_defaults() {
        let settings: CoreSettings = serde_json::from_str(r#"{"mtu": 1400}"#).unwrap();
        assert_eq!(settings.mtu, 1400);
        assert_eq!(settings.dns, CoreSettings::default().dns);
        assert!(settings.bypass_lan);
    }

    #[test]
    fn lists_split_on_commas_and_lines() {
        assert_eq!(parse_list("1.1.1.1, 8.8.8.8\nhttps://x/dns-query"), vec!["1.1.1.1", "8.8.8.8", "https://x/dns-query"]);
    }
}
