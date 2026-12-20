//! The network helper: Astryx's own binary run with administrator rights
//! (a launchd daemon on macOS, an elevated logon task on Windows), so the
//! core can create a TUN interface and route all of the computer's traffic.
//!
//! The app talks to it over a channel only the installing user can open (a
//! Unix socket on macOS, a local port with a secret token on Windows), one
//! JSON message per line. It sends typed requests (a server and
//! its rules), never raw core config: the helper builds the config itself.
//! When the app's connection goes away (quit, crash), the helper stops the
//! core, so the Mac is never left routed into a dead tunnel.

use std::hash::Hasher;
use std::io::{self, BufRead, Write};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::engine::Engine;
use super::settings::CoreSettings;
use super::link::Connection;
use super::rules::Routes;
use crate::log;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

/// Bumped when the app and helper stop understanding each other; a helper
/// from another build that speaks the same protocol keeps working.
const PROTOCOL: u32 = 2;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Request {
    Hello,
    Start {
        server: Connection,
        rules: Option<Routes>,
        #[serde(default)]
        settings: CoreSettings,
    },
    Reload {
        server: Connection,
        rules: Option<Routes>,
        #[serde(default)]
        settings: CoreSettings,
    },
    Stop,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Response {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The core's local mixed port, once started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Which build answered (to offer an update).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// The protocol it speaks (it must match to be used).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
    #[serde(default)]
    pub supports_server_rules: bool,
}

/// A fingerprint of this executable: the app and its helper must match.
pub fn build_id() -> String {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        let bytes = std::env::current_exe()
            .and_then(std::fs::read)
            .unwrap_or_default();
        let mut hasher = std::hash::DefaultHasher::new();
        hasher.write(&bytes);
        format!("{:016x}", hasher.finish())
    })
    .clone()
}

// The daemon

/// The running core, and which app connection owns it.
static ACTIVE: Mutex<Option<(u64, Engine)>> = Mutex::new(None);

/// Serves one app connection: requests in, answers out, line by line.
fn handle(reader: impl BufRead, mut writer: impl Write, id: u64) -> io::Result<()> {
    for line in reader.lines() {
        let line = line?;
        let response = match serde_json::from_str::<Request>(&line) {
            Ok(request) => respond(request, id),
            Err(e) => Response {
                error: Some(format!("bad request: {e}")),
                ..Default::default()
            },
        };
        let mut text = serde_json::to_string(&response).unwrap_or_default();
        text.push('\n');
        writer.write_all(text.as_bytes())?;
        writer.flush()?;
    }
    Ok(())
}

fn respond(request: Request, id: u64) -> Response {
    let failed = |error: String| Response {
        error: Some(error),
        ..Default::default()
    };
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    match request {
        Request::Hello => Response {
            build: Some(build_id()),
            protocol: Some(PROTOCOL),
            supports_server_rules: true,
            ..Default::default()
        },
        Request::Start { server, rules, settings } => {
            // One tunnel at a time: a new start replaces whatever ran.
            if let Some((_, mut old)) = active.take() {
                old.stop();
            }
            log::info("helper", format!("starting TUN with {} ({})", server.name, server.endpoint()));
            match Engine::start_with(&server, rules.as_ref(), true, &settings) {
                // The core keeps running even when it couldn't make the
                // interface; only a real one counts.
                Ok(mut engine) if !tun_interface_up() => {
                    engine.stop();
                    failed("couldn't create the TUN interface (see the helper's log)".into())
                }
                Ok(engine) => {
                    let port = engine.port;
                    *active = Some((id, engine));
                    Response {
                        port: Some(port),
                        ..Default::default()
                    }
                }
                Err(e) => failed(e),
            }
        }
        Request::Reload { server, rules, settings } => match active.as_mut() {
            Some((owner, engine)) if *owner == id => match engine.reload_with(&server, rules.as_ref(), &settings) {
                Ok(()) => Response {
                    port: Some(engine.port),
                    ..Default::default()
                },
                Err(e) => failed(e),
            },
            _ => failed("nothing is running".into()),
        },
        Request::Stop => {
            if active.as_ref().is_some_and(|(owner, _)| *owner == id)
                && let Some((_, mut engine)) = active.take()
            {
                engine.stop();
                log::info("helper", "stopped");
            }
            Response::default()
        }
    }
}

/// The app's connection closed: whatever it started stops.
fn release(id: u64) {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if active.as_ref().is_some_and(|(owner, _)| *owner == id)
        && let Some((_, mut engine)) = active.take()
    {
        log::info("helper", "the app went away: stopping");
        engine.stop();
    }
}

// The app's side

pub struct Client {
    reader: Box<dyn BufRead + Send>,
    writer: Box<dyn Write + Send>,
}

impl Client {
    /// Connects to the running helper (see the platform's `open_channel`).
    pub fn connect() -> io::Result<Client> {
        let (reader, writer) = open_channel()?;
        Ok(Client { reader, writer })
    }

    /// Sends a request and waits for its answer; the helper's error comes back as Err.
    pub fn call(&mut self, request: &Request) -> Result<Response, String> {
        if let Request::Start { rules: Some(routes), .. } | Request::Reload { rules: Some(routes), .. } = request
            && routes.set.has_server_actions()
            && !self.call(&Request::Hello)?.supports_server_rules
        {
            return Err("Update the network helper in Settings to use specific servers in TUN rules.".into());
        }
        let mut text = serde_json::to_string(request).map_err(|e| e.to_string())?;
        text.push('\n');
        self.writer
            .write_all(text.as_bytes())
            .and_then(|()| self.writer.flush())
            .map_err(|e| format!("the network helper went away: {e}"))?;
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => return Err("the network helper closed the connection".into()),
            Err(e) => return Err(format!("no answer from the network helper: {e}")),
            Ok(_) => {}
        }
        let response: Response =
            serde_json::from_str(&line).map_err(|e| format!("odd answer from the network helper: {e}"))?;
        match response.error {
            Some(error) => Err(error),
            None => Ok(response),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    /// Installed, running, and this build.
    Ready,
    /// Running and compatible, from another build: works, update offered.
    UpdateAvailable,
    /// Not installed.
    Missing,
    /// Installed but not answering.
    Stopped,
    /// Running, but too old (or new) to work with this build.
    Outdated,
}

impl Status {
    /// Whether connections can use it.
    pub fn usable(self) -> bool {
        matches!(self, Status::Ready | Status::UpdateAvailable)
    }
}

/// Blocking: whether the helper is installed, answers, and is this build.
pub fn status() -> Status {
    let installed = installed();
    let Ok(mut client) = Client::connect() else {
        return if installed { Status::Stopped } else { Status::Missing };
    };
    match client.call(&Request::Hello) {
        Ok(response) if response.protocol != Some(PROTOCOL) => Status::Outdated,
        Ok(response) if response.build.as_deref() == Some(build_id().as_str()) => Status::Ready,
        Ok(_) => Status::UpdateAvailable,
        Err(_) if installed => Status::Stopped,
        Err(_) => Status::Missing,
    }
}

/// Blocking: waits (a few seconds at most) for the helper to reach `want`.
fn wait_for(want: Status) -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(8) {
        let now = status();
        if now == want || (want == Status::Ready && now.usable() && now != Status::UpdateAvailable) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

/// Blocking: waits for the helper to answer and be usable (any build).
fn wait_for_usable() -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(8) {
        if status().usable() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

