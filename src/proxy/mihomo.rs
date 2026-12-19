//! mihomo (Clash Meta), for AmneziaWG: WireGuard with Amnezia's
//! obfuscation, which neither clash-rs nor Xray implements. Downloaded from
//! GitHub once (checked against the SHA-256 GitHub publishes for the file)
//! and run as the user behind clash-rs, like Xray: clash-rs keeps TUN, DNS
//! and the rules and hands the server's traffic to mihomo's local port.

use std::io::{BufRead, BufReader, Read};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};

use super::link::Connection;
use super::{download, wireguard};
use crate::{log, platform};

pub const PINNED: &str = "v1.19.34";
const REPO: &str = "MetaCubeX/mihomo";
const START_TIMEOUT: Duration = Duration::from_secs(10);

fn dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Astryx")
        .join("core")
}

pub fn binary() -> PathBuf {
    dir().join(platform::executable("mihomo"))
}

/// mihomo's working folder (it wants one; nothing secret is kept there).
fn home() -> PathBuf {
    dir().join("mihomo-home")
}

fn asset(tag: &str) -> String {
    if cfg!(windows) {
        // "compatible": runs on older CPUs too.
        return format!("mihomo-windows-amd64-compatible-{tag}.zip");
    }
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "amd64" };
    format!("mihomo-darwin-{arch}-{tag}.gz")
}

pub fn installed_version() -> Option<String> {
    let output = platform::command(binary()).arg("-v").output().ok()?;
    // "Mihomo Meta v1.19.34 darwin arm64 with go…"
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .find(|w| w.starts_with('v') && w[1..].starts_with(|c: char| c.is_ascii_digit()))
        .map(String::from)
}

/// Blocking: makes sure mihomo is installed (the pinned release if missing).
pub fn ensure() -> Result<PathBuf, String> {
    let path = binary();
    if !path.exists() {
        install(PINNED)?;
    }
    Ok(path)
}

/// Blocking: downloads release `tag`, checks it and puts it in place.
pub fn install(tag: &str) -> Result<String, String> {
    let started = Instant::now();
    log::info("mihomo", format!("downloading mihomo {tag} from GitHub (for AmneziaWG)"));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    let name = asset(tag);
    // GitHub publishes each file's SHA-256 with the release.
    let release: Value = agent
        .get(&format!("https://api.github.com/repos/{REPO}/releases/tags/{tag}"))
        .header("User-Agent", "Astryx")
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("couldn't look up mihomo {tag}: {e}"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()))?;
    let file = release
        .get("assets")
        .and_then(Value::as_array)
        .and_then(|assets| assets.iter().find(|a| a.get("name").and_then(Value::as_str) == Some(&name)))
        .ok_or_else(|| format!("mihomo {tag} has no {name}"))?;
    let expected = file
        .get("digest")
        .and_then(Value::as_str)
        .and_then(|d| d.strip_prefix("sha256:"))
        .ok_or("the release has no SHA-256 to check against")?
        .to_string();
    let url = file
        .get("browser_download_url")
        .and_then(Value::as_str)
        .ok_or("the release has no download link")?;
    let archive = download::fetch(url, 96 * 1024 * 1024)?;
    download::verify(&archive, &expected)?;
    let bin = if name.ends_with(".zip") {
        // The zip holds one .exe named after the archive.
        download::unzip(&archive, &name.replace(".zip", ".exe").replace(&format!("-{tag}"), ""))
            .or_else(|_| download::unzip(&archive, &name.replace(".zip", ".exe")))?
    } else {
        download::gunzip(&archive)?
    };
    download::install_executable(&bin, &binary())?;
    let version = installed_version().ok_or("the downloaded mihomo doesn't run")?;
    log::info("mihomo", format!("mihomo {version} installed in {} s", started.elapsed().as_secs()));
    Ok(version)
}

pub fn stop_leftovers() {
    platform::stop_leftovers(&binary());
}

/// mihomo's config: a mixed (HTTP + SOCKS) port in front of the server.
pub fn config(server: &Connection, port: u16, interface: Option<&str>) -> Result<Value, String> {
    let wg = wireguard::Config::from_link(&server.uri)?;
    let mut config = json!({
        "mixed-port": port,
        "bind-address": "127.0.0.1",
        "allow-lan": false,
        "mode": "rule",
        "log-level": "warning",
        "ipv6": true,
        "find-process-mode": "off",
        "geodata-mode": false,
        "geo-auto-update": false,
        "profile": { "store-selected": false, "store-fake-ip": false },
        "dns": { "enable": false },
        "proxies": [wg.mihomo_entry("awg")],
        "rules": ["MATCH,awg"],
    });
    if let Some(interface) = interface {
        config["interface-name"] = json!(interface);
    }
    Ok(config)
}

pub struct Process {
    pub port: u16,
    child: Child,
}

impl Process {
    /// Blocking: starts mihomo for `server` and waits for its port.
    pub fn start(server: &Connection, interface: Option<&str>) -> Result<Process, String> {
        let path = ensure()?;
        let port = super::engine::free_port()?;
        let config = config(server, port, interface)?;
        std::fs::create_dir_all(home()).map_err(|e| e.to_string())?;
        // Through the environment (not the command line, which other users
        // can see): the config carries the private key.
        let encoded = base64::engine::general_purpose::STANDARD.encode(config.to_string());
        let mut child = platform::command(&path)
            .arg("-d")
            .arg(home())
            .env("CLASH_CONFIG_STRING", encoded)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("couldn't start mihomo: {e}"))?;
        for pipe in [
            child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
            child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
        ]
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
                    "mihomo",
                    format!(
                        "running AmneziaWG to {} on 127.0.0.1:{port} after {} ms{}",
                        server.endpoint(),
                        started.elapsed().as_millis(),
                        interface.map(|i| format!(", bound to {i}")).unwrap_or_default()
                    ),
                );
                return Ok(process);
            }
            if let Ok(Some(status)) = process.child.try_wait() {
                return Err(format!("mihomo stopped while starting ({status}); see the logs"));
            }
            if started.elapsed() > START_TIMEOUT {
                process.stop();
                return Err("mihomo didn't start in time".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        log::debug("mihomo", format!("stopped (port {})", self.port));
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.stop();
    }
}

/// mihomo's lines (`time="…" level=warning msg="…"`) into Astryx's log.
fn forward(line: &str) {
    let level = line.split("level=").nth(1).and_then(|r| r.split_whitespace().next()).unwrap_or("info");
    let message = line
        .split("msg=")
        .nth(1)
        .map(|m| m.trim().trim_matches('"').to_string())
        .unwrap_or_else(|| line.trim().to_string());
    if message.is_empty() {
        return;
    }
    match level {
        "error" | "fatal" => log::error("mihomo", message),
        "warning" => log::warn("mihomo", message),
        _ => log::debug("mihomo", message),
    }
}
