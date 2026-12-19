//! The few things that differ between macOS and Windows outside the UI:
//! starting child processes, executable names, the default network
//! interface, stopping leftovers, and what a subscription panel is told
//! about this device.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

/// A command that, on Windows, opens no console window.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// `xray` → `xray.exe` on Windows.
pub fn executable(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// The interface the default route leaves through (`en0`, `Wi-Fi`): Xray
/// and mihomo bind to it in TUN mode so their own traffic skips the tunnel.
pub fn default_interface() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let output = command("/sbin/route").args(["-n", "get", "default"]).output().ok()?;
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|l| l.trim().strip_prefix("interface:"))
            .map(|i| i.trim().to_string())
            .filter(|i| !i.starts_with("utun"))
    }
    #[cfg(windows)]
    {
        let script = "Get-NetRoute -DestinationPrefix 0.0.0.0/0 | Where-Object { $_.InterfaceAlias -ne 'Astryx' } \
                      | Sort-Object RouteMetric | Select-Object -First 1 -ExpandProperty InterfaceAlias";
        let output = command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .output()
            .ok()?;
        Some(String::from_utf8_lossy(&output.stdout).trim().to_string()).filter(|i| !i.is_empty())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        None
    }
}

/// Stops processes of `binary` that a crashed Astryx left running.
pub fn stop_leftovers(binary: &Path) {
    #[cfg(unix)]
    {
        let _ = command("/usr/bin/pkill").arg("-f").arg(format!("^{}", binary.display())).status();
    }
    #[cfg(windows)]
    {
        // A first launch has no local core to clean up. Avoid starting
        // PowerShell twice before the first window can open.
        if !binary.exists() {
            return;
        }
        // Only processes started from Astryx's own copy, by full path.
        let path = binary.display().to_string().replace('\'', "''");
        let script = format!("Get-Process | Where-Object {{ $_.Path -eq '{path}' }} | Stop-Process -Force");
        let _ = command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status();
    }
}

/// What subscription panels show in their device list: OS name, version
/// and model ("macOS", "27.2", "Mac16,5").
pub fn device_info() -> (String, String, String) {
    let run = |cmd: &str, args: &[&str]| {
        command(cmd)
            .args(args)
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    #[cfg(target_os = "macos")]
    {
        (
            "macOS".into(),
            run("/usr/bin/sw_vers", &["-productVersion"]).unwrap_or_default(),
            run("/usr/sbin/sysctl", &["-n", "hw.model"]).unwrap_or_else(|| "Mac".into()),
        )
    }
    #[cfg(windows)]
    {
        let _ = run;
        use winreg::RegKey;
        use winreg::enums::HKEY_LOCAL_MACHINE;
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let read = |path: &str, name: &str| -> Option<String> { hklm.open_subkey(path).ok()?.get_value(name).ok() };
        let build = read(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuild").unwrap_or_default();
        let version = read(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "DisplayVersion")
            .map(|v| format!("{v} ({build})"))
            .unwrap_or(build);
        let model = read(r"HARDWARE\DESCRIPTION\System\BIOS", "SystemProductName").unwrap_or_else(|| "PC".into());
        ("Windows".into(), version, model)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = run;
        ("Unknown".into(), String::new(), String::new())
    }
}

// The main window: closing it hides Astryx to the tray (the connection
// keeps running); the tray's Open brings it back.

#[cfg(windows)]
static WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Keeps the main window's native handle (Windows hides it by handle).
pub fn remember_window(_window: &gpui::Window) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(_window)
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            WINDOW.store(win32.hwnd.get(), std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Hides Astryx (macOS: the whole app; Windows: the window, to the tray).
pub fn hide_window(_cx: &mut gpui::App) {
    #[cfg(target_os = "macos")]
    _cx.hide();
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
        let hwnd = WINDOW.load(std::sync::atomic::Ordering::Relaxed);
        if hwnd != 0 {
            // SAFETY: the handle is the app's own live main window.
            unsafe { ShowWindow(hwnd as _, SW_HIDE) };
        }
    }
}

/// Shows the main window again and brings it to the front (Windows; macOS
/// does this through `cx.activate`).
pub fn show_window() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow};
        let hwnd = WINDOW.load(std::sync::atomic::Ordering::Relaxed);
        if hwnd != 0 {
            // SAFETY: as above.
            unsafe {
                ShowWindow(hwnd as _, SW_SHOW);
                ShowWindow(hwnd as _, SW_RESTORE);
                SetForegroundWindow(hwnd as _);
            }
        }
    }
}

/// Change the running application's Dock / window icon. The installed
/// bundle and executable stay untouched, including their signatures.
#[cfg(target_os = "macos")]
pub fn apply_app_icon(tint: crate::theme::Tint) {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let Some(main) = MainThreadMarker::new() else { return };
    let data = NSData::with_bytes(tint.icon_png());
    if let Some(icon) = NSImage::initWithData(NSImage::alloc(), &data) {
        // SAFETY: GPUI runs on AppKit's main thread. NSApplication retains
        // the decoded image beyond this call.
        unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(Some(&icon)) };
    }
}

#[cfg(windows)]
pub fn apply_app_icon(tint: crate::theme::Tint) {
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, DestroyIcon, ICON_BIG, ICON_SMALL, SendMessageW, WM_SETICON,
    };

    static OWNED: AtomicIsize = AtomicIsize::new(0);
    let hwnd = WINDOW.load(Ordering::Relaxed);
    if hwnd == 0 {
        return;
    }
    let png = tint.icon_png();
    // SAFETY: the embedded PNG stays live. Both slots in our own window
    // are replaced synchronously before releasing our previous HICON.
    unsafe {
        let handle = CreateIconFromResourceEx(png.as_ptr(), png.len() as u32, 1, 0x30000, 256, 256, 0);
        if !handle.is_null() {
            for slot in [ICON_BIG, ICON_SMALL] {
                SendMessageW(hwnd as _, WM_SETICON, slot as usize, handle as isize);
            }
            let previous = OWNED.swap(handle as isize, Ordering::Relaxed);
            if previous != 0 {
                DestroyIcon(previous as _);
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn apply_app_icon(_: crate::theme::Tint) {}
