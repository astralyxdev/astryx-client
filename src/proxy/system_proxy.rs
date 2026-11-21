//! Pointing macOS at the core: the web (HTTP), secure web (HTTPS) and SOCKS
//! proxies of every enabled network service, via `networksetup`.
//!
//! The settings from before are saved first and put back on release; the
//! saved copy is also written to disk, so if Astryx dies while connected the
//! next launch restores them.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::log;

/// Hosts and ranges that never go through the proxy.
const BYPASS: &[&str] = &[
    "localhost",
    "127.0.0.1",
    "::1",
    "*.local",
    "169.254/16",
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
];

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ProxySetting {
    enabled: bool,
    server: String,
    port: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ServiceSnapshot {
    service: String,
    web: ProxySetting,
    secure: ProxySetting,
    socks: ProxySetting,
    bypass: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Applied {
    /// The core's port the system points at.
    port: u16,
    before: Vec<ServiceSnapshot>,
}

/// What's applied now; one change at a time.
static STATE: Mutex<Option<Applied>> = Mutex::new(None);

/// Why pointing the system at the core failed.
#[derive(Debug)]
pub enum ApplyError {
    /// macOS wants an administrator's approval to change network settings.
    Permission(String),
    Other(String),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApplyError::Permission(e) | ApplyError::Other(e) => f.write_str(e),
        }
    }
}

/// Points the system at `port` (saving the old settings the first time).
/// With `as_admin`, macOS asks for an administrator's password and the
/// change is made with it.
pub fn apply(port: u16, as_admin: bool) -> Result<(), ApplyError> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let services = services().map_err(ApplyError::Other)?;
    if services.is_empty() {
        return Err(ApplyError::Other("no enabled network services".into()));
    }
    if state.is_none() {
        let before = services
            .iter()
            .map(|s| snapshot(s))
            .collect::<Result<Vec<_>, _>>()
            .map_err(ApplyError::Other)?;
        *state = Some(Applied { port, before });
    }
    if let Some(applied) = state.as_mut() {
        applied.port = port;
        write_marker(applied);
    }
    let port_text = port.to_string();
    let mut commands: Vec<Vec<String>> = Vec::new();
    for service in &services {
        for kind in ["-setwebproxy", "-setsecurewebproxy", "-setsocksfirewallproxy"] {
            commands.push(vec![kind.into(), service.clone(), "127.0.0.1".into(), port_text.clone()]);
        }
        let mut args = vec!["-setproxybypassdomains".to_string(), service.clone()];
        args.extend(BYPASS.iter().map(|b| b.to_string()));
        commands.push(args);
    }
    if as_admin {
        run_as_admin(&commands)?;
    } else {
        for command in &commands {
            let args: Vec<&str> = command.iter().map(String::as_str).collect();
            networksetup(&args).map_err(|e| {
                if needs_permission(&e) {
                    ApplyError::Permission(e)
                } else {
                    ApplyError::Other(e)
                }
            })?;
        }
    }
    log::info(
        "system-proxy",
        format!("{} now use 127.0.0.1:{port}", services.join(", ")),
    );
    Ok(())
}

fn needs_permission(error: &str) -> bool {
    let error = error.to_lowercase();
    ["requires admin", "not authorized", "authorization", "permission"]
        .iter()
        .any(|w| error.contains(w))
}

/// Runs the `networksetup` commands in one go with administrator rights:
/// macOS shows its password dialog.
fn run_as_admin(commands: &[Vec<String>]) -> Result<(), ApplyError> {
    let quote = |arg: &str| format!("'{}'", arg.replace('\'', "'\\''"));
    let script = commands
        .iter()
        .map(|args| {
            let args: Vec<String> = args.iter().map(|a| quote(a)).collect();
            format!("/usr/sbin/networksetup {}", args.join(" "))
        })
        .collect::<Vec<_>>()
        .join(" && ");
    run_as_admin_script(&script, "Astryx wants to route this Mac's traffic through its proxy.")
}

/// Runs a shell script as root, after macOS asks for an administrator's
/// password with `prompt`.
pub fn run_as_admin_script(script: &str, prompt: &str) -> Result<(), ApplyError> {
    let escape = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    let apple_script = format!(
        "do shell script \"{}\" with prompt \"{}\" with administrator privileges",
        escape(script),
        escape(prompt)
    );
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", &apple_script])
        .output()
        .map_err(|e| ApplyError::Other(format!("can't ask for permission: {e}")))?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if error.contains("-128") {
        ApplyError::Permission("permission wasn't given".into())
    } else {
        ApplyError::Other(error)
    })
}

/// Whether macOS currently sends web traffic to 127.0.0.1:`port`.
pub fn points_at(port: u16) -> bool {
    let Ok(output) = Command::new("/usr/sbin/scutil").arg("--proxy").output() else {
        return false;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let field = |name: &str| {
        text.lines().find_map(|l| {
            let (key, value) = l.split_once(" : ")?;
            (key.trim() == name).then(|| value.trim().to_string())
        })
    };
    let port = port.to_string();
    let web = field("HTTPEnable").as_deref() == Some("1")
        && field("HTTPProxy").as_deref() == Some("127.0.0.1")
        && field("HTTPPort").as_deref() == Some(port.as_str());
    let secure = field("HTTPSEnable").as_deref() == Some("1")
        && field("HTTPSPort").as_deref() == Some(port.as_str());
    web && secure
}

/// Puts the old settings back, if `port` is still the one applied (a newer
/// connection may have taken over).
pub fn release(port: u16) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.as_ref().is_some_and(|applied| applied.port == port)
        && let Some(applied) = state.take()
    {
        restore(&applied.before);
        remove_marker();
    }
}

/// After a crash: puts back settings a previous run left applied.
pub fn recover() {
    let Ok(text) = std::fs::read_to_string(marker_path()) else {
        return;
    };
    match serde_json::from_str::<Applied>(&text) {
        Ok(applied) => {
            log::warn(
                "system-proxy",
                format!("the last run left the system proxy on (port {}); restoring", applied.port),
            );
            restore(&applied.before);
        }
        Err(e) => log::error("system-proxy", format!("can't read the saved settings: {e}")),
    }
    remove_marker();
}

fn restore(before: &[ServiceSnapshot]) {
    for snapshot in before {
        let service = snapshot.service.as_str();
        for (set, state, setting) in [
            ("-setwebproxy", "-setwebproxystate", &snapshot.web),
            ("-setsecurewebproxy", "-setsecurewebproxystate", &snapshot.secure),
            ("-setsocksfirewallproxy", "-setsocksfirewallproxystate", &snapshot.socks),
        ] {
            let result = if setting.enabled && !setting.server.is_empty() {
                networksetup(&[set, service, &setting.server, &setting.port.to_string()])
            } else {
                networksetup(&[state, service, "off"])
            };
            if let Err(e) = result {
                log::error("system-proxy", format!("restoring {service}: {e}"));
            }
        }
        let mut args = vec!["-setproxybypassdomains", service];
        if snapshot.bypass.is_empty() {
            args.push("Empty");
        } else {
            args.extend(snapshot.bypass.iter().map(String::as_str));
        }
        if let Err(e) = networksetup(&args) {
            log::error("system-proxy", format!("restoring {service}'s bypass list: {e}"));
        }
    }
    log::info("system-proxy", "restored the previous proxy settings");
}

fn snapshot(service: &str) -> Result<ServiceSnapshot, String> {
    let bypass = networksetup(&["-getproxybypassdomains", service])?;
    let bypass = bypass
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("There aren't any"))
        .map(str::to_string)
        .collect();
    Ok(ServiceSnapshot {
        service: service.to_string(),
        web: setting(&networksetup(&["-getwebproxy", service])?),
        secure: setting(&networksetup(&["-getsecurewebproxy", service])?),
        socks: setting(&networksetup(&["-getsocksfirewallproxy", service])?),
        bypass,
    })
}

/// Reads `Enabled: Yes / Server: … / Port: …`.
fn setting(output: &str) -> ProxySetting {
    let field = |name: &str| {
        output
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .map(|v| v.trim().to_string())
            .unwrap_or_default()
    };
    ProxySetting {
        enabled: field("Enabled:") == "Yes",
        server: field("Server:"),
        port: field("Port:").parse().unwrap_or(0),
    }
}

/// Enabled network services (`networksetup` marks disabled ones with `*`).
fn services() -> Result<Vec<String>, String> {
    let output = networksetup(&["-listallnetworkservices"])?;
    Ok(output
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('*'))
        .map(str::to_string)
        .collect())
}

fn networksetup(args: &[&str]) -> Result<String, String> {
    let output = Command::new("/usr/sbin/networksetup")
        .args(args)
        .output()
        .map_err(|e| format!("can't run networksetup: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    // networksetup reports some failures on stdout with a zero exit code.
    let failed = !output.status.success()
        || stdout.contains("requires admin")
        || stdout.starts_with("Error")
        || stdout.contains("is not a recognized network service");
    if failed {
        let detail = if stderr.is_empty() { stdout.trim().to_string() } else { stderr };
        return Err(format!("networksetup {}: {detail}", args.first().unwrap_or(&"")));
    }
    Ok(stdout)
}

fn marker_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Astryx")
        .join("system-proxy.json")
}

fn write_marker(applied: &Applied) {
    let path = marker_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    if let Ok(json) = serde_json::to_string_pretty(applied) {
        std::fs::write(path, json).ok();
    }
}

fn remove_marker() {
    std::fs::remove_file(marker_path()).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_networksetup_output() {
        let s = setting("Enabled: Yes\nServer: 10.0.0.2\nPort: 3128\nAuthenticated Proxy Enabled: 0\n");
        assert!(s.enabled);
        assert_eq!((s.server.as_str(), s.port), ("10.0.0.2", 3128));
        let off = setting("Enabled: No\nServer: \nPort: 0\n");
        assert!(!off.enabled);
    }
}
