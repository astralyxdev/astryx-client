//! One independently managed service per protocol on an SSH destination.
use crate::proxy::link::Protocol;

pub const SERVICES: [Protocol; 11] = [
    Protocol::Vless,
    Protocol::Vmess,
    Protocol::Trojan,
    Protocol::Shadowsocks,
    Protocol::Hysteria2,
    Protocol::Tuic,
    Protocol::WireGuard,
    Protocol::AmneziaWg,
    Protocol::Socks,
    Protocol::Http,
    Protocol::Https,
];

pub fn name(protocol: Protocol) -> &'static str {
    use Protocol::*;
    match protocol {
        Vless => "VLESS / REALITY",
        Vmess => "VMess",
        Trojan => "Trojan",
        Shadowsocks => "Shadowsocks",
        Hysteria2 => "Hysteria2",
        Tuic => "TUIC",
        WireGuard => "WireGuard",
        AmneziaWg => "AmneziaWG",
        Socks => "SOCKS5",
        Http => "HTTP",
        Https => "HTTPS",
    }
}

pub fn transport(protocol: Protocol) -> &'static str {
    use Protocol::*;
    match protocol {
        Hysteria2 | Tuic | WireGuard | AmneziaWg => "UDP",
        Shadowsocks => "TCP + UDP",
        Vless | Vmess | Trojan | Socks | Http | Https => "TCP",
    }
}

pub fn default_port(protocol: Protocol) -> u16 {
    use Protocol::*;
    match protocol {
        Vless | Hysteria2 => 443,
        Vmess | Tuic => 8443,
        Trojan => 9443,
        Shadowsocks => 8388,
        WireGuard => 51820,
        AmneziaWg => 51821,
        Socks => 1080,
        Http => 8080,
        Https => 8444,
    }
}
