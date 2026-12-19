//! Pointing macOS at the core: the web (HTTP), secure web (HTTPS) and SOCKS
//! proxies of every enabled network service, via `networksetup`.
//!
//! The settings from before are saved first and put back on release; the
//! saved copy is also written to disk, so if Astryx dies while connected the
//! next launch restores them.

use std::process::Command;

use serde::{Deserialize, Serialize};

use super::{Applied, ApplyError, STATE, record};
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
pub(super) struct ServiceSnapshot {
    service: String,
    web: ProxySetting,
    secure: ProxySetting,
    socks: ProxySetting,
    bypass: Vec<String>,
}

pub(super) type Snapshot = Vec<ServiceSnapshot>;

/// Points the system at `port` (saving the old settings the first time).
/// With `as_admin`, macOS asks for an administrator's password and the
/// change is made with it.
pub fn apply(port: u16, as_admin: bool) -> Result<(), ApplyError> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let services = services().map_err(ApplyError::Other)?;
    if services.is_empty() {
        return Err(ApplyError::Other("no enabled network services".into()));
    }
    let mut before = state.as_ref().map(|s| s.before.clone()).unwrap_or_default();
    for service in &services {
        if !before.iter().any(|s| &s.service == service) {
            before.push(snapshot(service).map_err(ApplyError::Other)?);
        }
    }
    record(&mut state, port, before)?;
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
        && field("HTTPSProxy").as_deref() == Some("127.0.0.1")
        && field("HTTPSPort").as_deref() == Some(port.as_str());
    web && secure
}

fn ours(setting: &ProxySetting, applied: &Applied) -> bool {
    setting.enabled && setting.server == "127.0.0.1" && applied.owns(setting.port)
}

/// Restore only the settings still pointing to this session. Keep going
/// after a failure so one missing service can't strand the other services.
pub(super) fn restore(applied: &Applied) -> Result<(), String> {
    let mut errors = Vec::new();
    for before in &applied.before {
        let service = before.service.as_str();
        let current = match snapshot(service) {
            Ok(current) => current,
            Err(e) => {
                errors.push(format!("{service}: {e}"));
                continue;
            }
        };
        for (set, state, old, now) in [
            ("-setwebproxy", "-setwebproxystate", &before.web, &current.web),
            ("-setsecurewebproxy", "-setsecurewebproxystate", &before.secure, &current.secure),
            ("-setsocksfirewallproxy", "-setsocksfirewallproxystate", &before.socks, &current.socks),
        ] {
            if !ours(now, applied) {
                continue;
            }
            let result = if old.enabled && !old.server.is_empty() {
                networksetup(&[set, service, &old.server, &old.port.to_string()])
            } else {
                networksetup(&[state, service, "off"])
            };
            if let Err(e) = result {
                errors.push(format!("{service}: {e}"));
            }
        }
        // networksetup may reorder entries. Preserve a list edited by someone else.
        if current.bypass.len() == BYPASS.len() && BYPASS.iter().all(|b| current.bypass.iter().any(|d| d == b)) {
            let mut args = vec!["-setproxybypassdomains", service];
            if before.bypass.is_empty() {
                args.push("Empty");
            } else {
                args.extend(before.bypass.iter().map(String::as_str));
            }
            if let Err(e) = networksetup(&args) {
                errors.push(format!("{service} bypass list: {e}"));
            }
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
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
        web: setting(&networksetup(&["-getwebproxy", service])?)?,
        secure: setting(&networksetup(&["-getsecurewebproxy", service])?)?,
        socks: setting(&networksetup(&["-getsocksfirewallproxy", service])?)?,
        bypass,
    })
}

/// Reads `Enabled: Yes / Server: … / Port: …`.
fn setting(output: &str) -> Result<ProxySetting, String> {
    let field = |name: &str| {
        output
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .map(|v| v.trim().to_string())
            .unwrap_or_default()
    };
    let enabled = match field("Enabled:").as_str() {
        "Yes" => true,
        "No" => false,
        _ => return Err("unrecognised networksetup proxy status".into()),
    };
    let server = field("Server:");
    let port = field("Port:").parse().unwrap_or(0);
    if enabled && (server.is_empty() || port == 0) {
        return Err("incomplete networksetup proxy settings".into());
    }
    Ok(ProxySetting { enabled, server, port })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_restore_our_enabled_loopback_proxy() {
        let applied = Applied { port: 1080, before: vec![], previous_ports: vec![] };
        let mut current = ProxySetting { enabled: true, server: "127.0.0.1".into(), port: 1080 };
        assert!(ours(&current, &applied));
        current.server = "other.proxy".into();
        assert!(!ours(&current, &applied));
        current.server = "127.0.0.1".into();
        current.enabled = false;
        assert!(!ours(&current, &applied));
        assert!(setting("unknown output").is_err());
    }

    #[test]
    fn reads_networksetup_output() {
        let s = setting("Enabled: Yes\nServer: 10.0.0.2\nPort: 3128\nAuthenticated Proxy Enabled: 0\n").unwrap();
        assert!(s.enabled);
        assert_eq!((s.server.as_str(), s.port), ("10.0.0.2", 3128));
        let off = setting("Enabled: No\nServer: \nPort: 0\n").unwrap();
        assert!(!off.enabled);
    }
}
