//! Windows: the per-user Internet Settings in the registry (what browsers
//! and most apps read), then a WinINet notice so running apps pick them up.
//! No administrator rights are needed.

use std::io;

use serde::{Deserialize, Serialize};
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

use winreg::types::{FromRegValue, ToRegValue};

use super::{Applied, ApplyError, STATE, record};
use crate::log;

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

/// Hosts and ranges that never go through the proxy (`<local>`: names
/// without a dot).
const BYPASS: &str = concat!(
    "<local>;localhost;127.*;10.*;",
    "172.16.*;172.17.*;172.18.*;172.19.*;172.20.*;172.21.*;172.22.*;172.23.*;",
    "172.24.*;172.25.*;172.26.*;172.27.*;172.28.*;172.29.*;172.30.*;172.31.*;",
    "192.168.*;169.254.*",
);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Snapshot {
    enabled: Option<u32>,
    server: Option<String>,
    bypass: Option<String>,
    /// A PAC script would override the proxy; it's set aside meanwhile.
    auto_config: Option<String>,
}

fn key(write: bool) -> Result<RegKey, String> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(KEY, if write { KEY_READ | KEY_WRITE } else { KEY_READ })
        .map_err(|e| format!("can't open the Internet Settings: {e}"))
}

fn read<T: FromRegValue>(key: &RegKey, name: &str) -> Result<Option<T>, String> {
    match key.get_value(name) {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("can't read {name}: {e}")),
    }
}

fn write<T: ToRegValue>(key: &RegKey, name: &str, value: Option<&T>) -> Result<(), String> {
    let result = match value {
        Some(value) => key.set_value(name, value),
        None => match key.delete_value(name) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        },
    };
    result.map_err(|e| format!("can't update {name}: {e}"))
}

fn snapshot() -> Result<Snapshot, String> {
    let key = key(false)?;
    Ok(Snapshot {
        enabled: read(&key, "ProxyEnable")?,
        server: read(&key, "ProxyServer")?,
        bypass: read(&key, "ProxyOverride")?,
        auto_config: read(&key, "AutoConfigURL")?,
    })
}

/// Tells running apps (and WinINet's cache) the settings changed.
fn notify() {
    use windows_sys::Win32::Networking::WinInet::{
        INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, InternetSetOptionW,
    };
    // SAFETY: null handle and no buffer are valid for these two options.
    unsafe {
        InternetSetOptionW(std::ptr::null_mut(), INTERNET_OPTION_SETTINGS_CHANGED, std::ptr::null(), 0);
        InternetSetOptionW(std::ptr::null_mut(), INTERNET_OPTION_REFRESH, std::ptr::null(), 0);
    }
}

/// Points Windows at `port` (saving the old settings the first time).
/// `_as_admin` is for macOS; Windows needs no approval for this.
pub fn apply(port: u16, _as_admin: bool) -> Result<(), ApplyError> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let key = key(true).map_err(ApplyError::Other)?;
    let before = match state.as_ref() {
        Some(applied) => applied.before.clone(),
        None => snapshot().map_err(ApplyError::Other)?,
    };
    record(&mut state, port, before)?;
    // Set the endpoint first so even a partial update has an ownership marker.
    write(&key, "ProxyServer", Some(&format!("127.0.0.1:{port}"))).map_err(ApplyError::Other)?;
    write(&key, "ProxyOverride", Some(&BYPASS.to_string())).map_err(ApplyError::Other)?;
    write::<String>(&key, "AutoConfigURL", None).map_err(ApplyError::Other)?;
    write(&key, "ProxyEnable", Some(&1u32)).map_err(ApplyError::Other)?;
    notify();
    log::info("system-proxy", format!("Windows now uses 127.0.0.1:{port}"));
    Ok(())
}

/// Whether Windows currently sends web traffic to 127.0.0.1:`port`.
pub fn points_at(port: u16) -> bool {
    snapshot().is_ok_and(|s| s.enabled == Some(1) && s.server.as_deref() == Some(format!("127.0.0.1:{port}").as_str()))
}

pub(super) fn restore(applied: &Applied) -> Result<(), String> {
    let current = snapshot()?;
    let port = current.server.as_deref()
        .and_then(|v| v.strip_prefix("127.0.0.1:"))
        .and_then(|v| v.parse().ok());
    if !port.is_some_and(|p| applied.owns(p)) {
        return Ok(()); // A different application or the user took over.
    }
    let before = &applied.before;
    let key = key(true)?;
    let restore_values = || {
        if current.enabled == Some(1) {
            write(&key, "ProxyEnable", before.enabled.as_ref())?;
        }
        // Older versions used a wider bypass list. Recognise it only on recovery.
        const LEGACY: &str = "<local>;localhost;127.*;10.*;172.16.*;172.17.*;172.18.*;172.19.*;172.2*;172.30.*;172.31.*;192.168.*;169.254.*";
        if matches!(current.bypass.as_deref(), Some(BYPASS | LEGACY)) {
            write(&key, "ProxyOverride", before.bypass.as_ref())?;
        }
        if current.auto_config.is_none() && before.auto_config.is_some() {
            write(&key, "AutoConfigURL", before.auto_config.as_ref())?;
        }
        // Restore this last so a failure above can be retried on next launch.
        write(&key, "ProxyServer", before.server.as_ref())
    };
    let result = restore_values();
    notify();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bypass_only_private_172_ranges() {
        let ranges: Vec<_> = BYPASS.split(';').filter(|v| v.starts_with("172.")).collect();
        let private: Vec<_> = (16..=31).map(|n| format!("172.{n}.*")).collect();
        assert_eq!(ranges, private);
    }
}
