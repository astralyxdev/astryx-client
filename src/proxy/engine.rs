//! The proxy core (clash-rs) running one server: a local mixed HTTP +
//! SOCKS5 port on 127.0.0.1, routing by the active traffic rules.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::settings::CoreSettings;
use super::http_bridge::{self, Bridge};
use super::link::Connection;
use super::outbound::{self, Outbound, PROXY};
use super::rules::{self, Routes};
use crate::log;

/// How long the core gets to open its port.
const START_TIMEOUT: Duration = Duration::from_secs(8);
/// Asked through the server to prove it works; answers with the exit IP.
const PROBE_HOST: &str = "one.one.one.one";
const PROBE_TIMEOUT: Duration = Duration::from_secs(12);

/// Where traffic leaves the server, as the internet sees it.
#[derive(Clone, Debug)]
pub struct Exit {
    pub ip: String,
    /// Two-letter country code.
    pub country: Option<String>,
}

/// Blocking: an HTTPS request through the core's port, the server and out
/// to Cloudflare's `/cdn-cgi/trace`, which answers with the exit address.
pub fn probe(port: u16) -> Result<Exit, String> {
    use std::io::{Read, Write};
    use std::sync::Arc;
    use tokio_rustls::rustls::pki_types::ServerName;
    use tokio_rustls::rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

    let started = Instant::now();
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|e| format!("the core's port didn't answer: {e}"))?;
    stream.set_read_timeout(Some(PROBE_TIMEOUT)).ok();
    stream.set_write_timeout(Some(PROBE_TIMEOUT)).ok();

    // A tunnel through the server (the core answers 502 when it can't make one).
    let connect = format!("CONNECT {PROBE_HOST}:443 HTTP/1.1\r\nHost: {PROBE_HOST}:443\r\n\r\n");
    stream.write_all(connect.as_bytes()).map_err(|e| e.to_string())?;
    let status = connect_status(&mut stream)?;
    if !status.contains(" 200") {
        return Err(if status.contains(" 502") {
            "couldn't reach the internet through the server".into()
        } else {
            format!("the core answered “{status}”")
        });
    }

    clash_lib::setup_default_crypto_provider();
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
    let name = ServerName::try_from(PROBE_HOST).map_err(|e| e.to_string())?;
    let connection = ClientConnection::new(Arc::new(config), name).map_err(|e| e.to_string())?;
    let mut tls = StreamOwned::new(connection, stream);
    let request = format!(
        "GET /cdn-cgi/trace HTTP/1.1\r\nHost: {PROBE_HOST}\r\nUser-Agent: Astryx\r\nConnection: close\r\n\r\n"
    );
    tls.write_all(request.as_bytes())
        .map_err(|e| format!("TLS through the server failed: {e}"))?;
    let mut response = Vec::new();
    // Servers often close without a TLS close_notify; what arrived still counts.
    let read = Read::by_ref(&mut tls).take(64 * 1024).read_to_end(&mut response);
    let text = String::from_utf8_lossy(&response);
    if text.is_empty() {
        return Err(format!(
            "no answer through the server{}",
            read.err().map(|e| format!(" ({e})")).unwrap_or_default()
        ));
    }
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let ip = field("ip=").ok_or("the check's answer had no address")?;
    let exit = Exit {
        ip,
        country: field("loc="),
    };
    log::info(
        "engine",
        format!(
            "check passed in {} ms: traffic leaves from {}{}",
            started.elapsed().as_millis(),
            exit.ip,
            exit.country.as_ref().map(|c| format!(" ({c})")).unwrap_or_default()
        ),
    );
    Ok(exit)
}

/// The TLS client sends the first tunnel bytes, so the proxy's answer ends
/// at the blank line. Read in chunks instead of making a syscall per byte.
fn connect_status(reader: &mut impl std::io::Read) -> Result<String, String> {
    let mut head = [0; 8192];
    let mut used: usize = 0;
    while used < head.len() {
        let start = used.saturating_sub(3);
        let count = reader.read(&mut head[used..]).map_err(|e| format!("no answer through the server ({e})"))?;
        if count == 0 {
            return Err("the core closed the connection".into());
        }
        used += count;
        if head[start..used].windows(4).any(|w| w == b"\r\n\r\n") {
            return Ok(String::from_utf8_lossy(&head[..used]).lines().next().unwrap_or_default().into());
        }
    }
    Err("the core's answer was too long".into())
}

/// Check fast local startups promptly, then back off for slower machines.
pub(super) fn wait_for_port(
    port: u16,
    timeout: Duration,
    timeout_error: &str,
    mut exited: impl FnMut() -> Option<String>,
) -> Result<(), String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = Instant::now() + timeout;
    let mut delay = Duration::from_millis(2);
    loop {
        if let Some(error) = exited() {
            return Err(error);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(timeout_error.into());
        }
        let next = Instant::now() + delay;
        if TcpStream::connect_timeout(&address, delay.min(remaining)).is_ok() {
            return Ok(());
        }
        std::thread::sleep(next.min(deadline).saturating_duration_since(Instant::now()));
        delay = (delay * 2).min(Duration::from_millis(40));
    }
}

pub struct Engine {
    pub port: u16,
    /// Capturing all traffic through a TUN interface (needs root).
    tun: bool,
    settings: CoreSettings,
    /// The core's control API (127.0.0.1 only), for live reloads.
    controller: u16,
    secret: String,
    token: CancellationToken,
    thread: Option<JoinHandle<()>>,
    bridges: Vec<Bridge>,
}

#[derive(Default)]
struct Outbounds {
    proxies: Vec<serde_json::Value>,
    groups: Vec<serde_json::Value>,
    bridges: Vec<Bridge>,
}

impl Outbounds {
    fn add(&mut self, server: &Connection, name: &str, settings: &CoreSettings) -> Result<(), String> {
        let mut entry = match outbound::outbound(server)? {
            Outbound::Core(entry) => entry,
            Outbound::Group(members) => {
                let mut names = Vec::new();
                for (i, mut member) in members.into_iter().enumerate() {
                    let tag = format!("{name}-{}", i + 1);
                    settings.apply_to_outbound(&mut member);
                    member["name"] = json!(tag);
                    names.push(tag);
                    self.proxies.push(member);
                }
                self.groups.push(json!({
                    "name": name, "type": "url-test", "proxies": names,
                    "url": "https://www.gstatic.com/generate_204",
                    "interval": 120, "tolerance": 50, "lazy": false,
                }));
                return Ok(());
            }
            Outbound::Http(http) => {
                let bridge = http_bridge::start(http)?;
                let port = bridge.port;
                self.bridges.push(bridge);
                json!({"type": "socks5", "server": "127.0.0.1", "port": port, "udp": false})
            }
        };
        settings.apply_to_outbound(&mut entry);
        entry["name"] = json!(name);
        self.proxies.push(entry);
        Ok(())
    }
}

fn build_config(
    server: &Connection,
    rules: Option<&Routes>,
    port: u16,
    controller: u16,
    secret: &str,
    tun: bool,
    settings: &CoreSettings,
) -> Result<(serde_json::Value, Vec<Bridge>), String> {
    let mut outbounds = Outbounds::default();
    outbounds.add(server, PROXY, settings)?;
    let mut names = std::collections::HashMap::new();
    if let Some(routes) = rules {
        for pinned in &routes.servers {
            let id = uuid::Uuid::parse_str(&pinned.id).map_err(|_| "invalid rule server ID")?;
            if pinned.id == server.id {
                names.insert(id, PROXY.to_string());
            } else {
                // User and provider labels may be duplicates or contain rule syntax.
                let name = format!("SERVER-{}", id.simple());
                outbounds.add(pinned, &name, settings).map_err(|e| format!("{}: {e}", pinned.name))?;
                names.insert(id, name);
            }
        }
    }
    let mut rule_lines = rules::core_rules(rules.map(|r| &r.set), &names, settings.leading_rules());
    // The connection check always goes through the server, whatever the rules say.
    rule_lines.insert(0, format!("DOMAIN,{PROBE_HOST},{PROXY}"));
    log::debug(
        "engine",
        format!(
            "rules ({}): {}",
            rules.map(|r| r.set.name.as_str()).unwrap_or("none, everything proxied"),
            rule_lines.join(" | ")
        ),
    );
    let mut config = json!({
        "mixed-port": port,
        "bind-address": "127.0.0.1",
        "allow-lan": false,
        "mode": "rule",
        "log-level": "info",
        "ipv6": true,
        "external-controller": format!("127.0.0.1:{controller}"),
        "secret": secret,
        "proxies": outbounds.proxies,
        "rules": rule_lines,
    });
    if !outbounds.groups.is_empty() {
        config["proxy-groups"] = serde_json::Value::Array(outbounds.groups);
    }
    if tun {
        // Every app's traffic, UDP included, through a utun interface; DNS
        // answered by the core with stand-in addresses (fake-ip), so domain
        // rules see names for every connection.
        config["tun"] = json!({
            "enable": true,
            "device-id": super::helper::TUN_DEVICE,
            "route-all": true,
            "dns-hijack": true,
            "mtu": 1500,
        });
        config["dns"] = json!({
            "enable": true,
            "ipv6": false,
            "enhanced-mode": "fake-ip",
            "fake-ip-range": "198.19.0.1/16",
            "fake-ip-filter": ["*.local", "localhost", "*.lan", "*.home.arpa"],
            "default-nameserver": ["1.1.1.1", "8.8.8.8"],
            "nameserver": ["1.1.1.1", "8.8.8.8", "https://1.1.1.1/dns-query"],
        });
    }
    settings.apply_to_config(&mut config, tun);
    Ok((config, outbounds.bridges))
}

impl Engine {
    /// Blocking: starts the core and waits for its port to open.
    #[cfg(test)]
    pub fn start(server: &Connection, rules: Option<&Routes>, tun: bool) -> Result<Engine, String> {
        Engine::start_with(server, rules, tun, &CoreSettings::default())
    }

    /// Blocking: starts the core, set up as `settings` say, and waits for
    /// its port to open.
    pub fn start_with(
        server: &Connection,
        rules: Option<&Routes>,
        tun: bool,
        settings: &CoreSettings,
    ) -> Result<Engine, String> {
        let port = match settings.port {
            Some(port) => {
                std::net::TcpListener::bind(("127.0.0.1", port))
                    .map_err(|_| format!("port {port} is already in use (change it in Settings)"))?;
                port
            }
            None => free_port()?,
        };
        let controller = free_port()?;
        let secret = uuid::Uuid::new_v4().simple().to_string();
        let (config, bridges) = build_config(server, rules, port, controller, &secret, tun, settings)?;

        let cwd = work_dir();
        std::fs::create_dir_all(&cwd).ok();
        let options = clash_lib::Options {
            config: clash_lib::Config::Str(config.to_string()),
            cwd: Some(cwd.to_string_lossy().into_owned()),
            rt: Some(clash_lib::TokioRuntime::MultiThread),
            log_file: None,
            config_path: None,
        };
        let (thread, token) = clash_lib::start_scaffold_instance(options)
            .map_err(|e| format!("the core rejected the config: {e}"))?;
        let engine = Engine {
            port,
            tun,
            settings: settings.clone(),
            controller,
            secret,
            token,
            thread: Some(thread),
            bridges,
        };

        let started = Instant::now();
        wait_for_port(port, START_TIMEOUT, "the core didn't start in time", || {
            engine.thread.as_ref().is_none_or(|t| t.is_finished())
                .then(|| "the core stopped while starting (see the logs)".into())
        })?;
        log::info(
            "engine",
            format!("core listening on 127.0.0.1:{port} after {} ms", started.elapsed().as_millis()),
        );
        Ok(engine)
    }

    /// Blocking: swaps the running core to another server and/or rules on
    /// the same port, so the system proxy stays as it is. Open connections
    /// are closed first; apps reconnect at once and get the new routing.
    #[cfg(test)]
    pub fn reload(&mut self, server: &Connection, rules: Option<&Routes>) -> Result<(), String> {
        let settings = self.settings.clone();
        self.reload_with(server, rules, &settings)
    }

    /// Blocking: `reload`, with new settings.
    pub fn reload_with(
        &mut self,
        server: &Connection,
        rules: Option<&Routes>,
        settings: &CoreSettings,
    ) -> Result<(), String> {
        let started = Instant::now();
        let (config, bridges) =
            build_config(server, rules, self.port, self.controller, &self.secret, self.tun, settings)?;
        let closed = self.api("DELETE", "/connections", None);
        if let Err(e) = &closed {
            log::warn("engine", format!("couldn't close connections before reloading: {e}"));
        }
        let body = json!({ "payload": config.to_string() }).to_string();
        if let Err(e) = self.api("PUT", "/configs?force=true", Some(body)) {
            return Err(format!("the core couldn't reload: {e}"));
        }
        self.settings = settings.clone();
        self.bridges = bridges;
        log::info(
            "engine",
            format!("reloaded on 127.0.0.1:{} in {} ms", self.port, started.elapsed().as_millis()),
        );
        Ok(())
    }

    /// A request to the core's control API.
    fn api(&self, method: &str, path: &str, body: Option<String>) -> Result<(), String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .proxy(None)
            .build()
            .into();
        let url = format!("http://127.0.0.1:{}{path}", self.controller);
        let auth = format!("Bearer {}", self.secret);
        let result = match (method, body) {
            ("PUT", Some(body)) => agent
                .put(&url)
                .header("Authorization", &auth)
                .header("Content-Type", "application/json")
                .send(body),
            ("DELETE", _) => agent.delete(&url).header("Authorization", &auth).call(),
            _ => return Err(format!("unsupported request {method} {path}")),
        };
        result.map(|_| ()).map_err(|e| e.to_string())
    }

    /// Blocking: stops the core and waits for it to let go of its port.
    pub fn stop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        self.token.cancel();
        thread.join().ok();
        self.bridges.clear();
        log::debug("engine", format!("core on port {} stopped", self.port));
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) fn free_port() -> Result<u16, String> {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| format!("no free local port: {e}"))
}

/// Where the core keeps its files (caches, databases).
fn work_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Astryx")
        .join("core")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::link::parse_link;

    /// Needs the internet: runs the core on the saved subscription's server
    /// whose name contains ASTRYX_SERVER, on port 10892, for 45 s (for
    /// measuring speed from outside).
    #[test]
    #[ignore]
    fn hold_saved_server() {
        let wanted = std::env::var("ASTRYX_SUB_NAME").unwrap_or_default();
        let server_name = std::env::var("ASTRYX_SERVER").unwrap_or_default();
        let store = crate::proxy::store::Store::load();
        let sub = store.subscriptions.iter().find(|s| s.name.contains(&wanted)).expect("no such subscription");
        let fetched = crate::proxy::subscription::fetch(&sub.url).expect("fetch failed");
        let server = fetched.connections.iter().find(|c| c.name.contains(&server_name)).expect("no such server");
        let settings = crate::proxy::settings::CoreSettings { port: Some(10892), ..Default::default() };
        let mut engine = Engine::start_with(server, None, false, &settings).unwrap();
        println!("READY {}", server.name);
        std::thread::sleep(Duration::from_secs(45));
        engine.stop();
    }

    /// Needs the internet: tries members of the first group of the saved
    /// subscription ASTRYX_SUB_NAME one at a time, with core debug logs.
    #[test]
    #[ignore]
    fn saved_subscription_members_one_by_one() {
        let wanted = std::env::var("ASTRYX_SUB_NAME").unwrap_or_default();
        let store = crate::proxy::store::Store::load();
        let sub = store.subscriptions.iter().find(|s| s.name.contains(&wanted)).expect("no such subscription");
        let fetched = crate::proxy::subscription::fetch(&sub.url).expect("fetch failed");
        crate::log::init();
        let group = fetched.connections.iter().find(|c| c.is_group()).unwrap();
        let limit: usize = std::env::var("ASTRYX_LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
        let settings = crate::proxy::settings::CoreSettings {
            log_level: crate::proxy::settings::LogLevel::Debug,
            ..Default::default()
        };
        for member in group.members.iter().take(limit) {
            let server = parse_link(member).unwrap();
            let result = Engine::start_with(&server, None, false, &settings).and_then(|mut engine| {
                let exit = probe(engine.port);
                engine.stop();
                exit
            });
            if let Err(e) = &result {
                println!("error: {e}");
            }
            println!(
                "{} {:?}/{:?}/{:?} {}",
                if result.is_ok() { "OK  " } else { "FAIL" },
                server.protocol,
                server.security,
                server.transport,
                server.host
            );
        }
        for line in crate::log::as_text().lines().filter(|l| l.contains("core")) {
            println!("{}", line.chars().take(260).collect::<String>());
        }
    }

    /// Needs the internet and the user's saved subscriptions: fetches the
    /// one named in ASTRYX_SUB_NAME (Xray JSON) and checks that each group
    /// carries traffic. Prints names and results only.
    #[test]
    #[ignore]
    fn saved_subscription_groups_carry_traffic() {
        let wanted = std::env::var("ASTRYX_SUB_NAME").unwrap_or_default();
        let store = crate::proxy::store::Store::load();
        let sub = store.subscriptions.iter().find(|s| s.name.contains(&wanted)).expect("no such subscription");
        let fetched = crate::proxy::subscription::fetch(&sub.url).expect("fetch failed");
        let groups: Vec<_> = fetched.connections.iter().filter(|c| c.is_group()).collect();
        println!("{} servers, {} groups", fetched.connections.len(), groups.len());
        let limit: usize = std::env::var("ASTRYX_LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
        for server in groups.into_iter().take(limit) {
            let started = Instant::now();
            let result = Engine::start(server, None, false).and_then(|mut engine| {
                // Give the group its first round of tests.
                std::thread::sleep(Duration::from_secs(4));
                let exit = probe(engine.port);
                engine.stop();
                exit
            });
            match result {
                Ok(exit) => println!("OK   {} ({} members) via {} in {} ms", server.name, server.members.len(), exit.country.unwrap_or_default(), started.elapsed().as_millis()),
                Err(e) => println!("FAIL {} ({} members): {e}", server.name, server.members.len()),
            }
        }
    }

    /// Offline: the core accepts a WireGuard server and opens its port.
    #[test]
    fn core_accepts_wireguard() {
        let server = parse_link(
            "wireguard://cHJpdmF0ZWtleXByaXZhdGVrZXlwcml2YXRla2V5MDA%3D@203.0.113.7:51820?publickey=cHVibGlja2V5cHVibGlja2V5cHVibGlja2V5cHViMDA%3D&address=10.8.1.2/32#wg",
        )
        .unwrap();
        assert_eq!(server.protocol, crate::proxy::link::Protocol::WireGuard);
        let mut engine = Engine::start(&server, None, false).expect("core rejected WireGuard");
        engine.stop();
    }

    /// Offline: the core accepts every non-default setting (LAN sharing,
    /// local-network rules, overrides, a fixed port, debug logs).
    #[test]
    fn core_accepts_custom_settings() {
        use crate::proxy::settings::{CoreSettings, LogLevel, Override};
        let server = parse_link("socks://127.0.0.1:9#test").unwrap();
        let port = free_port().unwrap();
        let settings = CoreSettings {
            port: Some(port),
            allow_lan: true,
            ipv6: false,
            bypass_lan: true,
            log_level: LogLevel::Debug,
            udp: Override::Off,
            skip_cert_verify: Override::On,
            ..Default::default()
        };
        let mut engine = Engine::start_with(&server, None, false, &settings).expect("core rejected the settings");
        assert_eq!(engine.port, port);
        engine.reload(&server, None).expect("reload with the settings");
        engine.stop();
    }
    use base64::Engine as _;

    /// Needs the internet and saved servers: tries each one through the core
    /// (no system proxy involved) and prints what happened.
    #[test]
    #[ignore]
    fn check_saved_servers() {
        crate::log::init();
        let store = crate::proxy::store::Store::load();
        let servers: Vec<_> = store
            .subscriptions
            .iter()
            .flat_map(|s| &s.connections)
            .chain(&store.manual)
            .collect();
        let mut report = Vec::new();
        for server in servers {
            let outcome = match Engine::start(server, None, false) {
                Ok(mut engine) => {
                    let result = probe(engine.port);
                    engine.stop();
                    match result {
                        Ok(exit) => format!("OK   {} {}", exit.ip, exit.country.unwrap_or_default()),
                        Err(e) => format!("FAIL {e}"),
                    }
                }
                Err(e) => format!("FAIL {e}"),
            };
            report.push(format!(
                "{:<5} {:<38} {}",
                server.protocol.label(),
                server.endpoint(),
                outcome
            ));
        }
        println!("\n{}", report.join("\n"));
    }

    /// Needs the internet and saved servers: for each VLESS server, how many
    /// of several checks in a row get through (connections fail midway
    /// with some transports).
    #[test]
    #[ignore]
    fn vless_stability() {
        let store = crate::proxy::store::Store::load();
        let mut report = Vec::new();
        for server in store.subscriptions.iter().flat_map(|s| &s.connections) {
            if server.protocol != crate::proxy::link::Protocol::Vless || server.host.parse::<std::net::IpAddr>().is_err() && server.host.ends_with("balancer.ru") {
                continue;
            }
            let Ok(mut engine) = Engine::start(server, None, false) else {
                continue;
            };
            let runs = 6;
            let passed = (0..runs).filter(|_| probe(engine.port).is_ok()).count();
            engine.stop();
            report.push(format!(
                "{passed}/{runs}  {:<34} {} {}",
                server.endpoint(),
                server.security.as_deref().unwrap_or("-"),
                server.transport.as_deref().unwrap_or("-"),
            ));
        }
        println!("\n{}", report.join("\n"));
    }

    /// Needs the internet. One engine, reloaded live from server to server on
    /// the same port, carries a request after each switch.
    #[test]
    #[ignore]
    fn reload_switches_servers_on_the_same_port() {
        let mixed = free_port().unwrap();
        let ss = free_port().unwrap();
        let upstream = clash_lib::start_scaffold_instance(clash_lib::Options {
            config: clash_lib::Config::Str(
                json!({
                    "mixed-port": mixed,
                    "bind-address": "127.0.0.1",
                    "mode": "rule",
                    "rules": ["MATCH,DIRECT"],
                    "listeners": [{
                        "type": "shadowsocks", "name": "ss-in", "listen": "127.0.0.1",
                        "port": ss, "cipher": "aes-256-gcm", "password": "astryx-test",
                    }],
                })
                .to_string(),
            ),
            cwd: Some(work_dir().to_string_lossy().into_owned()),
            rt: Some(clash_lib::TokioRuntime::MultiThread),
            log_file: None,
            config_path: None,
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(500));

        let userinfo = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("aes-256-gcm:astryx-test");
        let links = [
            format!("http://u:p@127.0.0.1:{mixed}#http"),
            format!("socks://127.0.0.1:{mixed}#socks"),
            format!("ss://{userinfo}@127.0.0.1:{ss}#ss"),
        ];
        let first = parse_link(&links[0]).unwrap();
        let mut engine = Engine::start(&first, None, false).unwrap();
        let port = engine.port;
        let mut results = Vec::new();
        for (i, link) in links.iter().enumerate() {
            let server = parse_link(link).unwrap();
            if i > 0 {
                engine.reload(&server, None).unwrap();
            }
            assert_eq!(engine.port, port, "the port stays");
            results.push((server.name.clone(), probe(engine.port).map(|e| e.ip)));
        }
        engine.stop();
        upstream.1.cancel();
        upstream.0.join().ok();
        for (name, result) in &results {
            assert!(result.is_ok(), "{name}: {result:?}");
        }
    }

    /// Needs the internet. An upstream core plays the server side: its mixed
    /// port is an HTTP and SOCKS5 proxy, plus a Shadowsocks listener, all
    /// going out directly. For each kind of server link, an engine runs it
    /// and curl fetches a page through the engine's port.
    #[test]
    #[ignore]
    fn servers_through_a_local_upstream() {
        let mixed = free_port().unwrap();
        let ss = free_port().unwrap();
        let upstream = clash_lib::start_scaffold_instance(clash_lib::Options {
            config: clash_lib::Config::Str(
                json!({
                    "mixed-port": mixed,
                    "bind-address": "127.0.0.1",
                    "mode": "rule",
                    "rules": ["MATCH,DIRECT"],
                    "listeners": [{
                        "type": "shadowsocks",
                        "name": "ss-in",
                        "listen": "127.0.0.1",
                        "port": ss,
                        "cipher": "aes-256-gcm",
                        "password": "astryx-test",
                    }],
                })
                .to_string(),
            ),
            cwd: Some(work_dir().to_string_lossy().into_owned()),
            rt: Some(clash_lib::TokioRuntime::MultiThread),
            log_file: None,
            config_path: None,
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(500));

        let userinfo = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("aes-256-gcm:astryx-test");
        let links = [
            format!("http://u:p@127.0.0.1:{mixed}#http"),
            format!("socks://127.0.0.1:{mixed}#socks"),
            format!("ss://{userinfo}@127.0.0.1:{ss}#ss"),
        ];
        let mut failures = Vec::new();
        for link in &links {
            let server = parse_link(link).unwrap();
            let mut engine = match Engine::start(&server, None, false) {
                Ok(engine) => engine,
                Err(e) => {
                    failures.push(format!("{}: {e}", server.name));
                    continue;
                }
            };
            let output = std::process::Command::new("curl")
                .args(["-sS", "-o", "/dev/null", "-w", "%{http_code}", "--max-time", "15"])
                .args(["-x", &format!("http://127.0.0.1:{}", engine.port)])
                .arg("https://example.com/")
                .output()
                .unwrap();
            engine.stop();
            let code = String::from_utf8_lossy(&output.stdout).to_string();
            if code != "200" {
                failures.push(format!(
                    "{}: HTTP {code} {}",
                    server.name,
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
        }
        upstream.1.cancel();
        upstream.0.join().ok();
        assert!(failures.is_empty(), "{failures:#?}");
    }
}

#[cfg(test)]
mod routing_tests;
