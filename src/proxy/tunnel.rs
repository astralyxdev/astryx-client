//! A connection: the core running the server, checked end to end, and
//! only then traffic sent through it. Two ways:
//!
//! - TUN (default, through the network helper): every app's traffic,
//!   UDP included, goes through a virtual interface.
//! - System proxy (until the helper is installed): the core runs in the
//!   app, and macOS' proxy settings point at it.

use std::net::{IpAddr, ToSocketAddrs};
use std::sync::Mutex;
use std::time::Instant;

use super::engine::{self, Engine, Exit};
use super::settings::CoreSettings;
use super::helper::{self, Request};
use super::link::Connection;
use super::rules::RuleSet;
use super::system_proxy;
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

    fn reload(&mut self, server: &Connection, rules: Option<&RuleSet>, settings: &CoreSettings) -> Result<(), String> {
        match self {
            Backend::Local(engine) => engine.reload(server, rules),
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

pub struct Session {
    backend: Backend,
    pub exit: Exit,
    server: Connection,
    rules: Option<RuleSet>,
    settings: CoreSettings,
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
        rules: Option<&RuleSet>,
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
                rules.map(|r| r.name.as_str()).unwrap_or("Everything through the server"),
                if tun { "TUN" } else { "system proxy" }
            ),
        );
        let fail = |message: String| {
            log::error("tunnel", message.clone());
            message
        };
        resolve(server).map_err(fail)?;

        let mut backend = if tun {
            let mut client = helper::Client::connect()
                .map_err(|e| fail(format!("the network helper isn't running: {e}")))?;
            let response = client
                .call(&Request::Start {
                    server: server.clone(),
                    rules: rules.cloned(),
                    settings: settings.clone(),
                })
                .map_err(fail)?;
            let port = response.port.ok_or_else(|| fail("the network helper didn't say its port".into()))?;
            Backend::Helper { client, port }
        } else {
            Backend::Local(Engine::start_with(server, rules, false, settings).map_err(fail)?)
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
            server: server.clone(),
            rules: rules.cloned(),
            settings: settings.clone(),
        })
    }

    /// Blocking: moves this session to another server and/or rules, live:
    /// same core, same port, nothing else touched. A new server is checked
    /// first; if it doesn't carry traffic the session goes back to what it
    /// was.
    pub fn switch(&mut self, server: &Connection, rules: Option<&RuleSet>) -> Result<(), String> {
        let _turn = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        let new_server = server.id != self.server.id;
        log::info(
            "tunnel",
            format!(
                "switching live to {} with rules “{}”",
                server.name,
                rules.map(|r| r.name.as_str()).unwrap_or("Everything through the server")
            ),
        );
        if new_server {
            resolve(server)?;
        }
        self.backend.reload(server, rules, &self.settings)?;
        if new_server {
            match check(self.backend.port()) {
                Ok(exit) => self.exit = exit,
                Err(e) => {
                    let message = format!("{} didn't carry traffic: {e}", server.endpoint());
                    log::error("tunnel", message.clone());
                    let (old_server, old_rules) = (self.server.clone(), self.rules.clone());
                    if let Err(e) = self.backend.reload(&old_server, old_rules.as_ref(), &self.settings) {
                        log::error("tunnel", format!("couldn't go back to {}: {e}", old_server.name));
                    }
                    return Err(message);
                }
            }
        }
        self.server = server.clone();
        self.rules = rules.cloned();
        Ok(())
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
    if server.host.parse::<IpAddr>().is_ok() {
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
