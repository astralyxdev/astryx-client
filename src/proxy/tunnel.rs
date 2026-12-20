//! A connection: the core running the server, checked end to end, and
//! only then traffic sent through it. Two ways:
//!
//! - TUN (default, through the network helper): every app's traffic,
//!   UDP included, goes through a virtual interface.
//! - System proxy (until the helper is installed): the core runs in the
//!   app, and macOS' proxy settings point at it.

use std::net::{IpAddr, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::engine::{self, Engine, Exit};
use super::settings::CoreSettings;
use super::helper::{self, Request};
use super::link::Connection;
use super::rules::{Routes, RuleSet};
use super::system_proxy;
use super::link::Protocol;
use super::{link, mihomo, xcore, xcore_config};
use crate::log;

/// One session opens or closes at a time, so a late close never undoes the
/// system proxy of a newer session.
static SESSIONS: Mutex<()> = Mutex::new(());

/// Connection checks before giving up on a server.
const PROBE_ATTEMPTS: usize = 3;

/// Where the core runs.
enum Backend {
    /// In the app, with the system proxy pointed at it.
    Local(Engine),
    /// In the network helper, as root, with a TUN interface.
    Helper { client: helper::Client, port: u16 },
}

impl Backend {
    fn port(&self) -> u16 {
        match self {
            Backend::Local(engine) => engine.port,
            Backend::Helper { port, .. } => *port,
        }
    }

    fn reload(&mut self, server: &Connection, rules: Option<&Routes>, settings: &CoreSettings) -> Result<(), String> {
        match self {
            Backend::Local(engine) => engine.reload_with(server, rules, settings),
            Backend::Helper { client, .. } => client
                .call(&Request::Reload {
                    server: server.clone(),
                    rules: rules.cloned(),
                    settings: settings.clone(),
                })
                .map(|_| ()),
        }
    }

    fn stop(&mut self) {
        match self {
            Backend::Local(engine) => engine.stop(),
            Backend::Helper { client, .. } => {
                if let Err(e) = client.call(&Request::Stop) {
                    log::warn("tunnel", format!("stopping the helper's core: {e}"));
                }
            }
        }
    }
}

/// How the core reaches the server: directly, or through Xray on a local
/// SOCKS port (which the core sees as the server).
struct Carrier {
    /// The server as the core sees it.
    core: Connection,
    /// Identity and transport settings for reuse across live rule edits.
    source: Connection,
    /// Kept so Xray or mihomo runs as long as the carrier (stopped on drop).
    sidecar: Option<Sidecar>,
}

/// A helper process carrying the server for the core (held, not read:
/// dropping it stops the process).
#[allow(dead_code)]
enum Sidecar {
    Xray(xcore::Process),
    Mihomo(mihomo::Process),
}

impl Sidecar {
    #[cfg(test)]
    fn port(&self) -> u16 {
        match self {
            Sidecar::Xray(p) => p.port,
            Sidecar::Mihomo(p) => p.port,
        }
    }
}

impl Carrier {
    /// Blocking: starts Xray for `server` if it should carry it.
    fn new(server: &Connection, settings: &CoreSettings, interface: Option<&str>) -> Result<Carrier, String> {
        // clash-rs URL tests cannot reproduce a provider's Xray policy.
        if !settings.use_xray && server.xray.as_ref().is_some_and(|p| p.balancer.is_some()) {
            return Err("Enable “Use Xray for servers” in Settings to use this provider's automatic group.".into());
        }
        let (sidecar, port) = if server.protocol == Protocol::AmneziaWg && !server.is_group() {
            let process = mihomo::Process::start(server, interface)?;
            let port = process.port;
            (Sidecar::Mihomo(process), port)
        } else if settings.use_xray && xcore_config::supports(server) {
            let process = xcore::Process::start(server, interface)?;
            let port = process.port;
            (Sidecar::Xray(process), port)
        } else {
            return Ok(Carrier {
                core: server.clone(),
                source: server.clone(),
                sidecar: None,
            });
        };
        let mut core = link::parse_link(&format!("socks://127.0.0.1:{port}#sidecar"))?;
        core.id = server.id.clone();
        core.name = server.name.clone();
        Ok(Carrier {
            core,
            source: server.clone(),
            sidecar: Some(sidecar),
        })
    }
}

/// Keep the old carriers alive until a reload succeeds. Unchanged Xray and
/// mihomo processes can serve the old and new configs on the same local ports.
struct Routing {
    main: Arc<Carrier>,
    others: Vec<Arc<Carrier>>,
    rules: Option<Routes>,
    settings: CoreSettings,
}

impl Routing {
    fn prepare(
        server: &Connection,
        rules: Option<&Routes>,
        settings: &CoreSettings,
        interface: Option<&str>,
        previous: Option<&Self>,
    ) -> Result<Self, String> {
        let acquire = |source: &Connection| {
            if let Some(old) = previous
                && let Some(carrier) = std::iter::once(&old.main).chain(&old.others).find(|c| &c.source == source)
            {
                return Ok(carrier.clone());
            }
            Carrier::new(source, settings, interface).map(Arc::new)
        };
        // A provider can rotate a group's members without changing its ID.
        let server = rules.and_then(|r| r.servers.iter().find(|s| s.id == server.id)).unwrap_or(server);
        let main = acquire(server)?;
        let mut others = Vec::new();
        let mut rules = rules.cloned();
        if let Some(routes) = &mut rules {
            for target in &mut routes.servers {
                if target.id == server.id {
                    *target = main.core.clone();
                    continue;
                }
                let carrier = acquire(target).map_err(|e| format!("Rule server “{}”: {e}", target.name))?;
                *target = carrier.core.clone();
                others.push(carrier);
            }
        }
        let mut settings = settings.clone();
        if interface.is_some() {
            for carrier in std::iter::once(&main).chain(&others) {
                if carrier.sidecar.is_some() {
                    settings.fake_ip_filter.extend(xcore_config::server_hosts(&carrier.source));
                }
            }
        }
        Ok(Self { main, others, rules, settings })
    }

    fn reload(&self, backend: &mut Backend) -> Result<(), String> {
        backend.reload(&self.main.core, self.rules.as_ref(), &self.settings)
    }
}

pub struct Session {
    backend: Backend,
    pub exit: Exit,
    settings: CoreSettings,
    routing: Routing,
    /// TUN: the physical interface Xray's connections leave through.
    interface: Option<String>,
}

/// Whether the caller can still use the original session.
#[derive(Debug, PartialEq)]
pub enum SwitchError {
    Kept(String),
    Lost(String),
}

fn apply_or_restore<T>(result: Result<T, String>, restore: impl FnOnce() -> Result<(), String>) -> Result<T, SwitchError> {
    result.map_err(|error| {
        log::error("tunnel", error.clone());
        match restore() {
            Ok(()) => SwitchError::Kept(error),
            Err(reason) => {
                let message = format!("Disconnected: couldn't restore the previous connection ({reason}). {error}");
                log::error("tunnel", message.clone());
                SwitchError::Lost(message)
            }
        }
    })
}

pub struct OpenError {
    pub message: String,
    /// macOS needs an administrator's approval before Astryx can set the proxy.
    pub needs_permission: bool,
}

impl From<String> for OpenError {
    fn from(message: String) -> Self {
        OpenError {
            message,
            needs_permission: false,
        }
    }
}

impl Session {
    /// Blocking; run it off the main thread. With `tun`, the network helper
    /// runs the core and captures all traffic; otherwise the system proxy is
    /// set (with `as_admin`, macOS asks for an administrator's password).
    pub fn open(
        server: &Connection,
        rules: Option<&Routes>,
        as_admin: bool,
        tun: bool,
        settings: &CoreSettings,
    ) -> Result<Session, OpenError> {
        let _turn = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        let started = Instant::now();
        log::info(
            "tunnel",
            format!(
                "connecting to {} ({}, {}) with rules “{}”, {}",
                server.name,
                server.endpoint(),
                server.protocol.label(),
                rules.map(|r| r.set.name.as_str()).unwrap_or("Everything through the server"),
                if tun { "TUN" } else { "system proxy" }
            ),
        );
        let fail = |message: String| {
            log::error("tunnel", message.clone());
            message
        };
        resolve(server).map_err(fail)?;

        // TUN captures everything else; Xray goes out the real interface.
        let interface = if tun { crate::platform::default_interface() } else { None };
        let routing = Routing::prepare(server, rules, settings, interface.as_deref(), None).map_err(fail)?;
        let (core, core_settings, rules) = (&routing.main.core, &routing.settings, routing.rules.as_ref());

        let mut backend = if tun {
            let mut client = helper::Client::connect()
                .map_err(|e| fail(format!("the network helper isn't running: {e}")))?;
            let response = client
                .call(&Request::Start {
                    server: core.clone(),
                    rules: rules.cloned(),
                    settings: core_settings.clone(),
                })
                .map_err(fail)?;
            let port = response.port.ok_or_else(|| fail("the network helper didn't say its port".into()))?;
            Backend::Helper { client, port }
        } else {
            Backend::Local(Engine::start_with(core, rules, false, core_settings).map_err(fail)?)
        };

        let exit = match check(backend.port()) {
            Ok(exit) => exit,
            Err(e) => {
                backend.stop();
                return Err(fail(format!("{} didn't carry traffic: {e}", server.endpoint())).into());
            }
        };
        if let Backend::Local(engine) = &mut backend
            && let Err(e) = system_proxy::apply(engine.port, as_admin)
        {
            log::error("tunnel", format!("can't set the system proxy: {e}"));
            // Undo whatever part of it was applied.
            system_proxy::release(engine.port);
            engine.stop();
            return Err(OpenError {
                message: format!("Can't set the system proxy: {e}"),
                needs_permission: matches!(e, system_proxy::ApplyError::Permission(_)),
            });
        }
        log::info("tunnel", format!("connected in {} ms", started.elapsed().as_millis()));
        Ok(Session {
            backend,
            exit,
            settings: settings.clone(),
            routing,
            interface,
        })
    }

    /// Blocking: moves this session to another server and/or rules, live:
    /// same core and port. Only a verified rollback may keep the session
    /// after a failed reload: a control API error can be ambiguous.
    pub fn switch(&mut self, server: &Connection, rules: Option<&Routes>) -> Result<(), SwitchError> {
        let _turn = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        let new_server = server.id != self.routing.main.source.id;
        log::info(
            "tunnel",
            format!(
                "switching live to {} with rules “{}”",
                server.name,
                rules.map(|r| r.set.name.as_str()).unwrap_or("Everything through the server")
            ),
        );
        // Preparation can't affect the running backend.
        if new_server {
            resolve(server).map_err(SwitchError::Kept)?;
        }
        let replacement = Routing::prepare(
            server, rules, &self.settings, self.interface.as_deref(), Some(&self.routing),
        ).map_err(SwitchError::Kept)?;
        // A provider can change the active group's transport under the same ID.
        let changed = !Arc::ptr_eq(&replacement.main, &self.routing.main);
        let result = replacement.reload(&mut self.backend).and_then(|()| {
            if changed {
                check(self.backend.port())
                    .map(Some)
                    .map_err(|e| format!("{} didn't carry traffic: {e}", server.endpoint()))
            } else {
                Ok(None)
            }
        });
        let exit = apply_or_restore(result, || {
            self.routing.reload(&mut self.backend)?;
            self.exit = check(self.backend.port())?;
            Ok(())
        })?;
        if let Some(exit) = exit {
            self.exit = exit;
        }
        self.routing = replacement;
        Ok(())
    }

    /// The rules the backend actually accepted, not the next requested set.
    pub fn rules(&self) -> Option<&RuleSet> {
        self.routing.rules.as_ref().map(|r| &r.set)
    }

    /// What the core was set up with.
    pub fn settings(&self) -> &CoreSettings {
        &self.settings
    }

    /// The core's local mixed (HTTP + SOCKS5) port.
    pub fn port(&self) -> u16 {
        self.backend.port()
    }

    /// Whether macOS' proxy settings carry this session (else TUN does).
    pub fn uses_system_proxy(&self) -> bool {
        matches!(self.backend, Backend::Local(_))
    }
}

/// Points the system at a running session's port again (after something
/// reset it). Blocking.
pub fn reapply(port: u16, as_admin: bool) -> Result<(), system_proxy::ApplyError> {
    let _turn = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    if !system_proxy::is_current(port) {
        return Err(system_proxy::ApplyError::Other("The proxy session has ended".into()));
    }
    system_proxy::apply(port, as_admin)
}

/// A few connection checks: some servers drop the odd connection, and a
/// few tries tell flaky from dead.
fn check(port: u16) -> Result<Exit, String> {
    let mut last_error = String::new();
    for attempt in 1..=PROBE_ATTEMPTS {
        match engine::probe(port) {
            Ok(exit) => return Ok(exit),
            Err(e) => {
                log::warn("tunnel", format!("check {attempt}/{PROBE_ATTEMPTS} failed: {e}"));
                last_error = e;
            }
        }
    }
    Err(last_error)
}

/// The server's name must exist; some subscriptions carry placeholder
/// entries whose hosts don't.
fn resolve(server: &Connection) -> Result<(), String> {
    // A group's members are checked by the core itself.
    if server.is_group() || server.host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    let started = Instant::now();
    let found = (server.host.as_str(), server.port)
        .to_socket_addrs()
        .is_ok_and(|mut addresses| addresses.next().is_some());
    if !found {
        return Err(format!(
            "{} doesn't exist (no DNS record). The subscription may list it only as a placeholder.",
            server.host
        ));
    }
    log::debug(
        "tunnel",
        format!("{} resolved in {} ms", server.host, started.elapsed().as_millis()),
    );
    Ok(())
}

/// Dropping a session (blocking: drop it off the main thread) gives the
/// system its old proxy settings back (or tells the helper to stop TUN).
impl Drop for Session {
    fn drop(&mut self) {
        let _turn = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        if let Backend::Local(engine) = &self.backend {
            system_proxy::release(engine.port);
        }
        self.backend.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabling_xray_does_not_replace_provider_policy_with_url_tests() {
        let body = r#"{
            "routing":{"balancers":[{"tag":"auto","selector":["edge"]}]},
            "outbounds":[{"tag":"edge","protocol":"socks","settings":{"address":"a.example","port":1080}}]
        }"#;
        let server = crate::proxy::xray::connections(body).unwrap().remove(0);
        let settings = CoreSettings { use_xray: false, ..Default::default() };
        assert!(matches!(Carrier::new(&server, &settings, None), Err(e) if e.contains("Use Xray")));
        let mut legacy = serde_json::to_value(&server).unwrap();
        legacy.as_object_mut().unwrap().remove("xray");
        let legacy = serde_json::from_value(legacy).unwrap();
        assert!(Carrier::new(&legacy, &settings, None).is_ok());
    }

    #[test]
    fn routing_reuses_carriers_across_switches_and_drops_unused_ones() {
        let a = link::parse_link("socks://a.test:1080#A").unwrap();
        let b = link::parse_link("socks://b.test:1080#B").unwrap();
        let settings = CoreSettings::default();
        let mut set = RuleSet::new("pins".into());
        set.fallback = crate::proxy::rules::Action::Server(b.id.parse().unwrap());
        let routes = Routes { set, servers: vec![b.clone()] };
        let first = Routing::prepare(&a, Some(&routes), &settings, None, None).unwrap();
        assert_eq!(first.others.len(), 1);
        let next = Routing::prepare(&b, Some(&routes), &settings, None, Some(&first)).unwrap();
        assert!(Arc::ptr_eq(&first.others[0], &next.main));
        assert!(next.others.is_empty());
        let mut changed = routes.clone();
        changed.servers[0].uri = "socks://changed.test:1080#B".into();
        let updated = Routing::prepare(&b, Some(&changed), &settings, None, Some(&next)).unwrap();
        assert!(!Arc::ptr_eq(&next.main, &updated.main));
        let cleared = Routing::prepare(&a, None, &settings, None, Some(&first)).unwrap();
        assert!(Arc::ptr_eq(&first.main, &cleared.main));
        assert!(cleared.others.is_empty());
    }

    #[test]
    fn switch_keeps_only_an_untouched_or_restored_session() {
        assert_eq!(apply_or_restore(Ok(7), || panic!("unexpected rollback")), Ok(7));
        let failed = || Err::<(), _>("new route failed".to_string());
        assert_eq!(apply_or_restore(failed(), || Ok(())), Err(SwitchError::Kept("new route failed".into())));
        for reason in ["reload failed", "old route failed its check"] {
            let err = apply_or_restore(failed(), || Err(reason.into())).unwrap_err();
            assert!(matches!(err, SwitchError::Lost(message)
                if message.contains(reason) && message.contains("new route failed")));
        }
    }

    /// Needs the internet: the full path (core → Xray) for the saved server
    /// named ASTRYX_SERVER, core on port 10892, held 40 s for measuring.
    #[test]
    #[ignore]
    fn hold_through_xray() {
        let wanted = std::env::var("ASTRYX_SUB_NAME").unwrap_or_default();
        let name = std::env::var("ASTRYX_SERVER").unwrap_or_default();
        let store = crate::proxy::store::Store::load();
        let sub = store.subscriptions.iter().find(|s| s.name.contains(&wanted)).unwrap();
        let fetched = crate::proxy::subscription::fetch(&sub.url).unwrap();
        let server = fetched.connections.iter().find(|c| c.name.contains(&name)).unwrap();
        let settings = CoreSettings { port: Some(10892), ..Default::default() };
        let carrier = Carrier::new(server, &settings, None).unwrap();
        let mut engine = Engine::start_with(&carrier.core, None, false, &settings).unwrap();
        println!("READY {} xray={}", server.name, carrier.sidecar.as_ref().map(Sidecar::port).unwrap_or(0));
        std::thread::sleep(std::time::Duration::from_secs(40));
        engine.stop();
    }

    /// Needs the internet, Xray and the user's saved subscriptions: each
    /// server of ASTRYX_SUB_NAME through the core and Xray (system-proxy
    /// path, nothing applied). Prints names and results only.
    #[test]
    #[ignore]
    fn saved_subscription_through_xray() {
        crate::log::init();
        let wanted = std::env::var("ASTRYX_SUB_NAME").unwrap_or_default();
        let limit: usize = std::env::var("ASTRYX_LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(40);
        let store = crate::proxy::store::Store::load();
        let sub = store.subscriptions.iter().find(|s| s.name.contains(&wanted)).expect("no such subscription");
        let fetched = crate::proxy::subscription::fetch(&sub.url).expect("fetch failed");
        let settings = CoreSettings::default();
        let (mut ok, mut failed) = (0, 0);
        for server in fetched.connections.iter().take(limit) {
            let started = Instant::now();
            let result = Carrier::new(server, &settings, None).and_then(|carrier| {
                let mut engine = Engine::start_with(&carrier.core, None, false, &settings)?;
                let exit = check(engine.port);
                engine.stop();
                drop(carrier);
                exit
            });
            match result {
                Ok(exit) => {
                    ok += 1;
                    println!("OK   {:>5} ms  {} → {}", started.elapsed().as_millis(), server.name, exit.country.unwrap_or_default())
                }
                Err(e) => {
                    failed += 1;
                    println!("FAIL {:>5} ms  {}: {}", started.elapsed().as_millis(), server.name, e.chars().take(90).collect::<String>())
                }
            }
        }
        println!("{ok} ok, {failed} failed");
        for line in crate::log::as_text().lines().filter(|l| l.contains("xray") && (l.contains("ERROR") || l.contains("WARN"))).take(8) {
            println!("{}", line.chars().take(200).collect::<String>());
        }
    }
}
