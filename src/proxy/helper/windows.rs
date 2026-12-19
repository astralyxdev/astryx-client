//! Windows: Astryx copied to `C:\Program Files\Astryx` with `wintun.dll`
//! (the TUN driver), started at logon by a scheduled task that runs with the
//! user's administrator rights. Installing asks for UAC approval once;
//! starting it later doesn't.
//!
//! It listens on a random local port. The port and a fresh random token go
//! into a file in the user's own app data, which only the user (and
//! administrators) can read; every connection starts with the token.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{Status, build_id, handle, release, wait_for, wait_for_usable};
use crate::{log, platform};

const TASK: &str = "Astryx Helper";
/// The TUN adapter the core creates.
pub const TUN_DEVICE: &str = "Astryx";

/// `wintun.dll` (WireGuard LLC, freely redistributable), embedded at build
/// time by `scripts/package-windows.sh`; empty in builds without it.
const WINTUN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/wintun.dll"));

#[derive(Serialize, Deserialize)]
struct Channel {
    port: u16,
    token: String,
}

fn channel_file() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Astryx")
        .join("helper.json")
}

fn install_dir() -> PathBuf {
    PathBuf::from(std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into())).join("Astryx")
}

/// Runs the helper: a random local port, guarded by a token.
pub fn serve() -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let token = uuid::Uuid::new_v4().simple().to_string();
    let file = channel_file();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&file, serde_json::to_string(&Channel { port, token: token.clone() })?)?;
    log::info("helper", format!("listening on 127.0.0.1:{port} (build {})", build_id()));
    let ids = AtomicU64::new(1);
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let id = ids.fetch_add(1, Ordering::Relaxed);
        let token = token.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let mut reader = BufReader::new(stream.try_clone()?);
                let mut first = String::new();
                reader.read_line(&mut first)?;
                if first.trim() != token {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, "wrong token"));
                }
                handle(reader, stream, id)
            })();
            if let Err(e) = result {
                log::debug("helper", format!("connection {id} ended: {e}"));
            }
            release(id);
        });
    }
    Ok(())
}

/// The app's end of the channel.
pub fn open_channel() -> io::Result<(Box<dyn BufRead + Send>, Box<dyn Write + Send>)> {
    let text = std::fs::read_to_string(channel_file())?;
    let channel: Channel = serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, channel.port).into(), Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(40)))?;
    stream.write_all(format!("{}\n", channel.token).as_bytes())?;
    Ok((Box::new(BufReader::new(stream.try_clone()?)), Box::new(stream)))
}

pub fn installed() -> bool {
    platform::command("schtasks")
        .args(["/Query", "/TN", TASK])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Whether the core's TUN adapter exists (it may take a moment to appear).
pub fn tun_interface_up() -> bool {
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        let exists = platform::command("netsh")
            .args(["interface", "show", "interface", &format!("name={TUN_DEVICE}")])
            .output()
            .is_ok_and(|o| o.status.success());
        if exists {
            return true;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    false
}

/// Blocking: starts the installed helper (no UAC: the task runs elevated).
pub fn start() -> Result<(), String> {
    run_task(&["/Run", "/TN", TASK])?;
    wait_for_usable()
        .then_some(())
        .ok_or_else(|| "the network helper didn't start".into())
}

/// Blocking: restarts the helper (whatever it was running stops).
pub fn restart() -> Result<(), String> {
    let _ = run_task(&["/End", "/TN", TASK]);
    std::thread::sleep(Duration::from_millis(500));
    start()
}

fn run_task(args: &[&str]) -> Result<(), String> {
    let output = platform::command("schtasks")
        .args(args)
        .output()
        .map_err(|e| format!("can't run schtasks: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// Blocking: stops and removes the helper (UAC asks once).
pub fn uninstall() -> Result<(), String> {
    let dir = install_dir();
    let script = format!(
        "Stop-ScheduledTask -TaskName '{TASK}' -ErrorAction SilentlyContinue; \
         Unregister-ScheduledTask -TaskName '{TASK}' -Confirm:$false -ErrorAction SilentlyContinue; \
         Start-Sleep -Milliseconds 500; \
         Remove-Item -Recurse -Force -LiteralPath '{}' -ErrorAction SilentlyContinue",
        quote(&dir.display().to_string())
    );
    elevated(&script)?;
    std::fs::remove_file(channel_file()).ok();
    log::info("helper", "network helper removed");
    Ok(())
}

/// Blocking: installs (or updates) the helper. UAC asks once.
pub fn install() -> Result<(), String> {
    if WINTUN.is_empty() {
        return Err("this build of Astryx has no wintun.dll, which TUN needs (build with scripts/package-windows.sh)".into());
    }
    let exe = std::env::current_exe().map_err(|e| format!("can't find Astryx's executable: {e}"))?;
    // The driver DLL goes through a temporary file the elevated step copies.
    let staged = std::env::temp_dir().join("astryx-wintun.dll");
    std::fs::write(&staged, WINTUN).map_err(|e| format!("can't stage wintun.dll: {e}"))?;
    let dir = install_dir();
    let user = std::env::var("USERNAME").unwrap_or_default();
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    let account = if domain.is_empty() { user } else { format!("{domain}\\{user}") };
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         Stop-ScheduledTask -TaskName '{TASK}' -ErrorAction SilentlyContinue; \
         Start-Sleep -Milliseconds 500; \
         New-Item -ItemType Directory -Force -Path '{dir}' | Out-Null; \
         Copy-Item -Force -LiteralPath '{exe}' -Destination '{dir}\\Astryx.exe'; \
         Copy-Item -Force -LiteralPath '{dll}' -Destination '{dir}\\wintun.dll'; \
         $action = New-ScheduledTaskAction -Execute '{dir}\\Astryx.exe' -Argument '--helper' -WorkingDirectory '{dir}'; \
         $trigger = New-ScheduledTaskTrigger -AtLogOn -User '{account}'; \
         $principal = New-ScheduledTaskPrincipal -UserId '{account}' -LogonType Interactive -RunLevel Highest; \
         $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries \
             -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1); \
         Register-ScheduledTask -TaskName '{TASK}' -Action $action -Trigger $trigger -Principal $principal \
             -Settings $settings -Force | Out-Null; \
         Start-ScheduledTask -TaskName '{TASK}'",
        dir = quote(&dir.display().to_string()),
        exe = quote(&exe.display().to_string()),
        dll = quote(&staged.display().to_string()),
        account = quote(&account),
    );
    log::info("helper", "installing the network helper");
    let result = elevated(&script);
    std::fs::remove_file(&staged).ok();
    result?;
    if wait_for(Status::Ready) {
        log::info("helper", "network helper installed and running");
        Ok(())
    } else {
        Err("the network helper didn't start".into())
    }
}

/// Runs a PowerShell script elevated: Windows shows its UAC prompt.
fn elevated(script: &str) -> Result<(), String> {
    use base64::Engine;
    // -EncodedCommand: UTF-16LE base64, so no quoting survives two shells.
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    let launcher = format!(
        "$p = Start-Process powershell -Verb RunAs -Wait -PassThru -WindowStyle Hidden \
         -ArgumentList '-NoProfile','-NonInteractive','-EncodedCommand','{encoded}'; exit $p.ExitCode"
    );
    let output = platform::command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &launcher])
        .output()
        .map_err(|e| format!("can't ask for permission: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if error.contains("canceled by the user") || error.contains("cancelled") {
            "permission wasn't given".into()
        } else if error.is_empty() {
            format!("the elevated step failed (exit {:?})", output.status.code())
        } else {
            error
        })
    }
}

/// For a single-quoted PowerShell string.
fn quote(text: &str) -> String {
    text.replace('\'', "''")
}
