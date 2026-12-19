//! Pointing the system's proxy settings at the core (when TUN isn't used):
//! `networksetup` on macOS, the registry (WinINet) on Windows. The settings
//! from before are saved, also to disk, and put back on release or, after a
//! crash, on the next launch.

use std::{fs, io::{self, Write}, path::{Path, PathBuf}, sync::Mutex};

use serde::{Deserialize, Serialize};
use crate::log;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "macos")]
pub use macos::run_as_admin_script;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

pub use platform::{apply, points_at};

/// Why pointing the system at the core failed.
#[derive(Debug)]
pub enum ApplyError {
    /// The system wants an administrator's approval (macOS).
    #[cfg_attr(windows, allow(dead_code))]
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

/// Where the settings from before are kept while Astryx is connected.
fn marker_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Astryx")
        .join("system-proxy.json")
}

#[derive(Debug, Serialize, Deserialize)]
struct Applied {
    port: u16,
    before: platform::Snapshot,
    // A crash mid-handover may leave some services on the previous port.
    #[serde(default)]
    previous_ports: Vec<u16>,
}

impl Applied {
    fn owns(&self, port: u16) -> bool {
        port == self.port || self.previous_ports.contains(&port)
    }
}

static STATE: Mutex<Option<Applied>> = Mutex::new(None);

/// Persist a complete snapshot before making any system changes. Never
/// replace a previous run's unprocessed or unreadable recovery file.
fn record(state: &mut Option<Applied>, port: u16, before: platform::Snapshot) -> Result<(), ApplyError> {
    let path = marker_path();
    let fail = |e| ApplyError::Other(format!("can't save the previous proxy settings: {e}"));
    if state.is_none() && path.try_exists().map_err(fail)? {
        return Err(ApplyError::Other("Previous proxy settings still need recovery. Check the logs and restart Astryx.".into()));
    }
    let mut previous_ports = Vec::new();
    if let Some(old) = state {
        previous_ports.clone_from(&old.previous_ports);
        if old.port != port && !previous_ports.contains(&old.port) {
            previous_ports.push(old.port);
        }
    }
    let applied = Applied { port, before, previous_ports };
    write_marker(&path, &applied).map_err(fail)?;
    *state = Some(applied);
    Ok(())
}

fn write_marker(path: &Path, applied: &Applied) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let bytes = serde_json::to_vec(applied).map_err(io::Error::other)?;
    let temp = path.with_extension(format!("{}.partial", uuid::Uuid::new_v4()));
    let mut file = fs::File::create_new(&temp)?;
    let result = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn finish_restore(path: &Path, result: Result<(), String>) {
    match result {
        Ok(()) => {
            if let Err(e) = fs::remove_file(path) {
                log::error("system-proxy", format!("can't remove the recovery snapshot: {e}"));
            }
        }
        Err(e) => log::error("system-proxy", format!("recovery incomplete; keeping the snapshot: {e}")),
    }
}

/// Reapply is meaningful only while the original local session is active.
pub(super) fn is_current(port: u16) -> bool {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.port == port)
}

/// A late close must never undo a newer session.
pub fn release(port: u16) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.as_ref().is_some_and(|s| s.port == port)
        && let Some(applied) = state.take()
    {
        finish_restore(&marker_path(), platform::restore(&applied));
    }
}

pub fn recover() {
    let path = marker_path();
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return,
        Err(e) => {
            log::error("system-proxy", format!("can't read saved proxy settings: {e}"));
            return;
        }
    };
    let result = serde_json::from_slice(&bytes)
        .map_err(|e| format!("invalid saved proxy settings: {e}"))
        .and_then(|applied| platform::restore(&applied));
    finish_restore(&path, result);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_restore_preserves_the_original_snapshot() {
        let dir = std::env::temp_dir().join(format!("astryx-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("proxy.json");
        let applied = Applied { port: 1080, before: Default::default(), previous_ports: vec![1081] };
        write_marker(&path, &applied).unwrap();
        finish_restore(&path, Err("one service failed".into()));
        let saved: Applied = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(saved.owns(1080) && saved.owns(1081) && !saved.owns(1082));
        finish_restore(&path, Ok(()));
        assert!(!path.exists());
        fs::remove_dir(dir).unwrap();
    }
}
