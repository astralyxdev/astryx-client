//! The network helper: Astryx's own binary run as root by launchd, so the
//! core can create a TUN interface and route all of the Mac's traffic.
//!
//! The app talks to it over a Unix socket that only the installing user can
//! open, one JSON message per line. It sends typed requests (a server and
//! its rules), never raw core config: the helper builds the config itself.
//! When the app's connection goes away (quit, crash), the helper stops the
//! core, so the Mac is never left routed into a dead tunnel.

use std::hash::Hasher;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::engine::Engine;
use super::settings::CoreSettings;
use super::link::Connection;
use super::rules::RuleSet;
use super::system_proxy;
use crate::log;

pub const LABEL: &str = "dev.astralyx.astryx.helper";
/// Bumped when the app and helper stop understanding each other; a helper
/// from another build that speaks the same protocol keeps working.
const PROTOCOL: u32 = 1;
pub const SOCKET: &str = "/var/run/dev.astralyx.astryx.helper.sock";
const INSTALLED: &str = "/Library/PrivilegedHelperTools/dev.astralyx.astryx.helper";
const PLIST: &str = "/Library/LaunchDaemons/dev.astralyx.astryx.helper.plist";
const LOG: &str = "/var/log/astryx-helper.log";
/// The interface the core creates (macOS requires the `utun` prefix).
pub const TUN_DEVICE: &str = "utun1989";

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Request {
    Hello,
    Start {
        server: Connection,
        rules: Option<RuleSet>,
        #[serde(default)]
        settings: CoreSettings,
    },
    Reload {
        server: Connection,
        rules: Option<RuleSet>,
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

/// Runs the helper: listens on `socket` (owned by `uid`, nobody else may
/// open it) until the process is stopped.
pub fn serve(socket: &str, uid: u32) -> io::Result<()> {
    std::fs::remove_file(socket).ok();
    let listener = UnixListener::bind(socket)?;
    std::os::unix::fs::chown(socket, Some(uid), None)?;
    std::fs::set_permissions(socket, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    log::info("helper", format!("listening on {socket} for uid {uid} (build {})", build_id()));
    let ids = AtomicU64::new(1);
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let id = ids.fetch_add(1, Ordering::Relaxed);
        std::thread::spawn(move || {
            if let Err(e) = handle(stream, id) {
                log::debug("helper", format!("connection {id} ended: {e}"));
            }
            release(id);
        });
    }
    Ok(())
}

fn handle(stream: UnixStream, id: u64) -> io::Result<()> {
    let reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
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
        Request::Reload { server, rules, settings: _ } => match active.as_mut() {
            Some((owner, engine)) if *owner == id => match engine.reload(&server, rules.as_ref()) {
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

/// Whether the core's TUN interface exists (it may take a moment to appear).
fn tun_interface_up() -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(3) {
        let exists = std::process::Command::new("/sbin/ifconfig")
            .arg(TUN_DEVICE)
            .output()
            .is_ok_and(|o| o.status.success());
        if exists {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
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
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Client {
    pub fn connect() -> io::Result<Client> {
        let stream = UnixStream::connect(SOCKET)?;
        // Starting the core (and its check) can take a while.
        stream.set_read_timeout(Some(Duration::from_secs(40)))?;
        Ok(Client {
            reader: BufReader::new(stream.try_clone()?),
            writer: stream,
        })
    }

    /// Sends a request and waits for its answer; the helper's error comes back as Err.
    pub fn call(&mut self, request: &Request) -> Result<Response, String> {
        let mut text = serde_json::to_string(request).map_err(|e| e.to_string())?;
        text.push('\n');
        self.writer
            .write_all(text.as_bytes())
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
    let installed = Path::new(PLIST).exists();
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

/// Blocking: starts an installed helper that isn't running.
pub fn start() -> Result<(), String> {
    admin(
        &format!("/bin/launchctl bootstrap system {PLIST} 2>/dev/null || /bin/launchctl kickstart system/{LABEL}"),
        "Astryx wants to start its network helper.",
    )?;
    wait_for_usable()
        .then_some(())
        .ok_or_else(|| format!("the network helper didn't start (see {LOG})"))
}

/// Blocking: restarts the helper (whatever it was running stops).
pub fn restart() -> Result<(), String> {
    admin(
        &format!("/bin/launchctl kickstart -k system/{LABEL}"),
        "Astryx wants to restart its network helper.",
    )?;
    wait_for_usable()
        .then_some(())
        .ok_or_else(|| format!("the network helper didn't come back (see {LOG})"))
}

/// Blocking: stops and removes the helper.
pub fn uninstall() -> Result<(), String> {
    admin(
        &format!(
            "( /bin/launchctl bootout system/{LABEL} 2>/dev/null || true ) && /bin/rm -f {PLIST} {INSTALLED} {SOCKET}"
        ),
        "Astryx wants to remove its network helper.",
    )?;
    log::info("helper", "network helper removed");
    Ok(())
}

fn admin(script: &str, prompt: &str) -> Result<(), String> {
    system_proxy::run_as_admin_script(script, prompt).map_err(|e| e.to_string())
}

/// Blocking: installs (or updates) the helper as a launchd daemon. macOS
/// asks for an administrator's password once.
pub fn install() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("can't find Astryx's executable: {e}"))?;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{INSTALLED}</string>
        <string>--helper</string>
        <string>--uid</string>
        <string>{uid}</string>
    </array>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>StandardErrorPath</key><string>{LOG}</string>
</dict>
</plist>
"#
    );
    let staged = std::env::temp_dir().join("astryx-helper.plist");
    std::fs::write(&staged, plist).map_err(|e| format!("can't stage the helper's settings: {e}"))?;

    let quote = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
    let script = [
        "/bin/mkdir -p /Library/PrivilegedHelperTools".to_string(),
        format!("/bin/cp {} {INSTALLED}", quote(&exe)),
        format!("/usr/sbin/chown root:wheel {INSTALLED}"),
        format!("/bin/chmod 755 {INSTALLED}"),
        format!("/bin/cp {} {PLIST}", quote(&staged)),
        format!("/usr/sbin/chown root:wheel {PLIST}"),
        format!("/bin/chmod 644 {PLIST}"),
        format!("( /bin/launchctl bootout system/{LABEL} 2>/dev/null || true )"),
        "/bin/sleep 1".to_string(),
        format!("/bin/launchctl bootstrap system {PLIST}"),
    ]
    .join(" && ");
    log::info("helper", "installing the network helper");
    system_proxy::run_as_admin_script(
        &script,
        "Astryx wants to install its network helper, to route all of this Mac's traffic.",
    )
    .map_err(|e| e.to_string())?;
    std::fs::remove_file(&staged).ok();

    if wait_for(Status::Ready) {
        log::info("helper", "network helper installed and running");
        Ok(())
    } else {
        Err(format!("the network helper didn't start (see {LOG})"))
    }
}
