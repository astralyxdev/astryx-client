//! Xray-core: the reference implementation of VLESS, VMess, Trojan,
//! Shadowsocks and Hysteria 2 (what Happ and v2rayN run). Astryx downloads
//! the official release from GitHub once, checks its SHA-256, and runs it as
//! the user (never as root) behind clash-rs: clash-rs keeps TUN, DNS and the
//! traffic rules, and hands the server's traffic to Xray's local SOCKS port.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use super::link::Connection;
use super::{download, xcore_config};
use crate::{log, platform};

/// The release Astryx installs unless told to update.
pub const PINNED: &str = "v26.11.9";
const RELEASES: &str = "https://github.com/XTLS/Xray-core/releases";
const START_TIMEOUT: Duration = Duration::from_secs(8);

fn dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Astryx")
        .join("core")
}

pub fn binary() -> PathBuf {
    dir().join(platform::executable("xray"))
}

fn asset() -> &'static str {
    if cfg!(windows) {
        "Xray-windows-64.zip"
    } else if cfg!(target_arch = "aarch64") {
        "Xray-macos-arm64-v8a.zip"
    } else {
        "Xray-macos-64.zip"
    }
}

/// The installed version ("26.11.9"), if any.
pub fn installed_version() -> Option<String> {
    let output = platform::command(binary()).arg("version").output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    // "Xray 26.11.9 (Xray, Penetrates Everything.) …"
    text.split_whitespace().nth(1).map(String::from)
}

/// The newest release's tag ("v26.11.9").
pub fn latest_tag() -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .max_redirects(0)
        .build()
        .into();
    // /releases/latest redirects to /releases/tag/<tag>.
    let response = agent
        .get(&format!("{RELEASES}/latest"))
        .header("User-Agent", "Astryx")
        .call()
        .map_err(|e| e.to_string())?;
    let location = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .ok_or("GitHub didn't say which release is the latest")?;
    location
        .rsplit('/')
        .next()
        .filter(|t| t.starts_with('v'))
        .map(String::from)
        .ok_or_else(|| "GitHub answered something unexpected".into())
}

/// Blocking: makes sure Xray is installed (the pinned release if missing).
pub fn ensure() -> Result<PathBuf, String> {
    let path = binary();
    if path.exists() {
        return Ok(path);
    }
    install(PINNED)?;
    Ok(path)
}

/// Blocking: downloads release `tag`, checks it and puts it in place.
pub fn install(tag: &str) -> Result<String, String> {
    let started = Instant::now();
    log::info("xray", format!("downloading Xray {tag} from GitHub"));
    let base = format!("{RELEASES}/download/{tag}/{}", asset());
    let zip = download::fetch(&base, 64 * 1024 * 1024)?;
    let digest = String::from_utf8_lossy(&download::fetch(&format!("{base}.dgst"), 64 * 1024)?).to_string();
    let expected = digest
        .lines()
        .find_map(|l| l.trim().strip_prefix("SHA2-256="))
        .ok_or("the release has no SHA-256 to check against")?
        .to_string();
    download::verify(&zip, &expected)?;
    let bin = download::unzip(&zip, &platform::executable("xray"))?;
    download::install_executable(&bin, &binary())?;
    let version = installed_version().ok_or("the downloaded Xray doesn't run")?;
    log::info("xray", format!("Xray {version} installed in {} s", started.elapsed().as_secs()));
    Ok(version)
}

/// Stops Xray processes a crashed Astryx left behind.
pub fn stop_leftovers() {
    platform::stop_leftovers(&binary());
}

/// A running Xray for one server (or group), on a local SOCKS port.
pub struct Process {
    pub port: u16,
    child: Child,
}

impl Process {
    /// Blocking: starts Xray and waits for its port to open.
    pub fn start(server: &Connection, interface: Option<&str>) -> Result<Process, String> {
        let path = ensure()?;
        let port = super::engine::free_port()?;
        let config = xcore_config::config(server, port, interface)?;
        let mut child = platform::command(&path)
            .args(["run", "-format", "json", "-c", "stdin:"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("couldn't start Xray: {e}"))?;
        // The config carries credentials: through stdin, never a file.
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(config.to_string().as_bytes())
                .map_err(|e| format!("couldn't hand Xray its config: {e}"))?;
        }
        for pipe in [child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>)]
            .into_iter()
            .flatten()
        {
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    forward(&line);
                }
            });
        }
        let mut process = Process { port, child };
        let started = Instant::now();
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        loop {
            if TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok() {
                log::info(
                    "xray",
                    format!(
                        "running {} on 127.0.0.1:{port} after {} ms{}",
                        if server.is_group() {
                            format!("{} servers (balancer)", server.members.len())
                        } else {
                            server.endpoint()
                        },
                        started.elapsed().as_millis(),
                        interface.map(|i| format!(", bound to {i}")).unwrap_or_default()
                    ),
                );
                return Ok(process);
            }
            if let Ok(Some(status)) = process.child.try_wait() {
                return Err(format!("Xray stopped while starting ({status}); see the logs"));
            }
            if started.elapsed() > START_TIMEOUT {
                process.stop();
                return Err("Xray didn't start in time".into());
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        log::debug("xray", format!("stopped (port {})", self.port));
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Xray's own log lines into Astryx's log, at a matching level.
fn forward(line: &str) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    // "2026/11/21 18:00:00.000000 [Warning] …"
    let message = line.splitn(3, ' ').nth(2).unwrap_or(line);
    if message.starts_with("[Error]") {
        log::error("xray", message.to_string());
    } else if message.starts_with("[Warning]") {
        log::warn("xray", message.to_string());
    } else {
        log::debug("xray", message.to_string());
    }
}
