//! Explicit, user-initiated administration only. No background polling or
//! discovery: SSH hosts are separate from imported proxy connections.
mod host_key;
pub use host_key::HostKey;
mod target;
#[cfg(test)]
mod tests;
pub use target::Target;

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}};
use serde::{Deserialize, Serialize};

use crate::proxy::{Connection, link, xcore};
use crate::platform;

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Action {
    Check,
    Install { port: u16, sni: String },
    Start,
    Restart,
    Stop,
    Import,
}

impl Action {
    pub fn validate(&self, target: &Target) -> Result<(), String> {
        target.validate()?;
        if let Self::Install { port, sni } = self {
            if *port == 0 || *port == target.port {
                return Err("Choose a TCP port from 1 to 65535, different from the SSH port.".into());
            }
            if !valid_sni(sni) || sni.eq_ignore_ascii_case(&target.host) {
                return Err("Choose a different, reachable TLS 1.3 domain, without a scheme or port.".into());
            }
        }
        Ok(())
    }
}

fn valid_sni(name: &str) -> bool {
    target::dns_name(name) && name.contains('.') && name.parse::<std::net::IpAddr>().is_err()
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Absent,
    Running,
    Stopped,
    Failed,
    Conflict,
}

#[derive(Deserialize)]
struct Client {
    uuid: String,
    public_key: String,
    short_id: String,
    port: u16,
    sni: String,
}

pub struct Report {
    pub status: Status,
    pub connection: Option<Connection>,
}

const INVALID: &str = "Unexpected server response. Check the host and service status again.";

// Do not accept arbitrary links, endpoint addresses or SSH instructions from
// the server. Only the client's credentials should cross the SSH boundary.
fn connection(target: &Target, client: Client) -> Result<Connection, String> {
    let Client { uuid, public_key, short_id, port, sni } = client;
    let id = uuid::Uuid::parse_str(&uuid).map_err(|_| INVALID)?;
    if id.is_nil() || !valid_sni(&sni) || port == 0 || port == target.port
        || short_id.len() != 16 || !short_id.bytes().all(|b| b.is_ascii_hexdigit())
        || !URL_SAFE_NO_PAD.decode(&public_key).is_ok_and(|key| key.len() == 32)
    {
        return Err(INVALID.into());
    }
    let host = if target.host.contains(':') {
        format!("[{}]", target.host)
    } else {
        target.host.clone()
    };
    let uri = format!(
        "vless://{id}@{host}:{port}?type=tcp&security=reality&encryption=none&flow=xtls-rprx-vision&sni={sni}&fp=chrome&pbk={public_key}&sid={short_id}#Astryx%20{}",
        target.host
    );
    link::parse_link(&uri).map_err(|_| INVALID.into())
}

fn reply(target: &Target, action: &Action, output: &[u8]) -> Result<Report, String> {
    #[derive(Deserialize)]
    struct Reply {
        status: Option<Status>,
        error: Option<String>,
        client: Option<Client>,
    }
    let text = std::str::from_utf8(output).map_err(|_| INVALID)?;
    let line = text.lines().last().and_then(|l| l.strip_prefix("ASTRYX:")).ok_or(INVALID)?;
    let result: Reply = serde_json::from_str(line).map_err(|_| INVALID)?;
    if let Some(code) = result.error {
        return Err(match code.as_str() {
            "permission" => "Use root or an account with non-interactive sudo.",
            "platform" => "Use Ubuntu 22.04+ or Debian 12+ with systemd on x86-64 or arm64.",
            "busy" => "Another administrator is working on this server. Check again shortly.",
            "conflict" => "The installation changed or the service name is occupied. Check again.",
            "port" => "The server could not bind that TCP port. Choose another port.",
            "tls" => "The server could not verify TLS 1.3 on that domain. Check the SNI and its certificate.",
            "download" => "The server could not download and verify the pinned Xray release from GitHub.",
            "config" => "The server could not generate or validate the Xray configuration.",
            "service" => "The service action failed. Check status and the astryx-xray systemd journal.",
            "rollback" => "Automatic cleanup was incomplete. Inspect /opt/astryx-xray and astryx-xray.service before retrying.",
            _ => "Server operation failed. Check permissions, available space and service status.",
        }.into());
    }
    let status = result.status.ok_or(INVALID)?;
    if matches!(action, Action::Install { .. } | Action::Start | Action::Restart) && status != Status::Running
        || matches!(action, Action::Stop) && status != Status::Stopped
        || matches!(action, Action::Import) && matches!(status, Status::Conflict | Status::Absent)
    {
        return Err("The requested service state was not confirmed. Check status again.".into());
    }
    let connection = if matches!(action, Action::Install { .. } | Action::Import) {
        let client = result.client.ok_or(INVALID)?;
        if let Action::Install { port, sni } = action
            && (*port != client.port || *sni != client.sni)
        {
            return Err(INVALID.into());
        }
        Some(connection(target, client)?)
    } else {
        None
    };
    Ok(Report { status, connection })
}

fn openssh(name: &str) -> Result<Command, String> {
    #[cfg(windows)]
    let dir = std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows directory not found")?)
        .join("System32/OpenSSH");
    #[cfg(not(windows))]
    let dir = std::path::Path::new("/usr/bin");
    Ok(platform::command(dir.join(platform::executable(name))))
}

// Ignore local SSH config (no implicit ProxyCommand, forwarding or agent
// delegation). Use both OpenSSH's normal files and the app's verified host key.
fn ssh(target: &Target, action: &Action) -> Result<Command, String> {
    action.validate(target)?;
    let mut cmd = openssh("ssh")?;
    cmd.arg(host_key::known_hosts(target));
    cmd.args([
        "-T", "-F", "none", "-oBatchMode=yes", "-oStrictHostKeyChecking=yes",
        "-oUpdateHostKeys=no", "-oForwardAgent=no", "-oClearAllForwardings=yes",
        "-oConnectTimeout=10", "-oServerAliveInterval=10", "-oServerAliveCountMax=2",
    ]);
    if !target.identity.is_empty() {
        cmd.args(["-oIdentitiesOnly=yes", "-i", &target.identity]);
    }
    cmd.args(["-p", &target.port.to_string(), "-l", &target.user, "--", &target.host]);
    cmd.arg(if matches!(action, Action::Check) {
        "exec /usr/bin/python3 -I -"
    } else {
        r#"if [ "$(/usr/bin/id -u)" = 0 ]; then exec /usr/bin/python3 -I -; else exec /usr/bin/sudo -n /usr/bin/python3 -I -; fi"#
    });
    Ok(cmd)
}

fn ssh_failure(stderr: &[u8]) -> String {
    // Never surface arbitrary SSH banners, remote stderr, paths or secrets.
    let error = String::from_utf8_lossy(stderr).to_lowercase();
    if error.contains("host key") || error.contains("identification has changed") {
        "Unknown or changed SSH host key. Verify the fingerprint with your host before trusting it in OpenSSH."
    } else if error.contains("permission denied") || error.contains("identity file") {
        "SSH key rejected. Check the username, key path and unlocked SSH agent."
    } else if error.contains("sudo") {
        "This action needs root or non-interactive sudo on the server."
    } else if error.contains("python3") {
        "The server needs Python 3 at /usr/bin/python3."
    } else {
        "SSH failed. Check the address, port, network and SSH key, then check service status."
    }.into()
}

fn read_capped(pipe: impl Read) -> Vec<u8> {
    let mut bytes = Vec::new();
    let _ = pipe.take(32 * 1024).read_to_end(&mut bytes);
    bytes
}

pub enum Outcome {
    Verified(Report),
    VerifyKey(HostKey),
}

/// Blocking: called on the background executor, never from the render loop.
pub fn run(target: &Target, action: &Action) -> Result<Outcome, String> {
    let mut cmd = ssh(target, action)?;
    if !target.identity.is_empty() && !std::path::Path::new(&target.identity).is_file() {
        return Err("The selected SSH key file was not found.".into());
    }
    // No user input is ever concatenated into a shell command or Python source.
    let request = serde_json::json!({"op":action, "version":xcore::PINNED});
    let data = STANDARD.encode(request.to_string());
    let program = format!("{}\nmain(json.loads(base64.b64decode('{data}')))\n", include_str!("manage.py"));
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|_| "Could not launch the system OpenSSH client. Install OpenSSH and try again.")?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(program.as_bytes()));
    let out = std::thread::spawn(move || read_capped(stdout));
    let err = std::thread::spawn(move || read_capped(stderr));
    let timeout = if matches!(action, Action::Install { .. }) { 240 } else { 45 };
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("SSH did not finish. The remote operation may still be running; check status before retrying.".into());
            }
        }
    };
    let _ = writer.join();
    let error = err.join().map_err(|_| INVALID)?;
    if !result.success() {
        if *action == Action::Check && result.code() == Some(255) && host_key::unknown(target, &error) {
            return host_key::HostKey::read(target).map(Outcome::VerifyKey);
        }
        return Err(ssh_failure(&error));
    }
    reply(target, action, &out.join().map_err(|_| INVALID)?).map(Outcome::Verified)
}
