//! macOS: a launchd daemon running as root, reached over a Unix socket that
//! only the installing user can open.

use std::io::{self, BufReader};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::{Status, build_id, handle, release, wait_for, wait_for_usable};
use crate::log;
use crate::proxy::system_proxy;

pub const LABEL: &str = "dev.astralyx.astryx.helper";
pub const SOCKET: &str = "/var/run/dev.astralyx.astryx.helper.sock";
const INSTALLED: &str = "/Library/PrivilegedHelperTools/dev.astralyx.astryx.helper";
const PLIST: &str = "/Library/LaunchDaemons/dev.astralyx.astryx.helper.plist";
const LOG: &str = "/var/log/astryx-helper.log";
/// The interface the core creates (macOS requires the `utun` prefix).
pub const TUN_DEVICE: &str = "utun1989";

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
            let result = stream
                .try_clone()
                .and_then(|reader| handle(BufReader::new(reader), stream, id));
            if let Err(e) = result {
                log::debug("helper", format!("connection {id} ended: {e}"));
            }
            release(id);
        });
    }
    Ok(())
}

/// The app's end of the channel.
pub fn open_channel() -> io::Result<(Box<dyn io::BufRead + Send>, Box<dyn io::Write + Send>)> {
    let stream = UnixStream::connect(SOCKET)?;
    // Starting the core (and its check) can take a while.
    stream.set_read_timeout(Some(Duration::from_secs(40)))?;
    Ok((Box::new(BufReader::new(stream.try_clone()?)), Box::new(stream)))
}

pub fn installed() -> bool {
    Path::new(PLIST).exists()
}

/// Whether the core's TUN interface exists (it may take a moment to appear).
pub fn tun_interface_up() -> bool {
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
