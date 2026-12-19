//! The tray: the connection's state at a glance and a menu to pick a server
//! or rule set, connect, disconnect, open or quit. Its clicks come back to
//! the app as commands. AppKit's menu bar item on macOS, the notification
//! area icon on Windows.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::Tray;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Tray;

#[derive(Clone, Debug, PartialEq)]
pub enum TrayCommand {
    Connect(String),
    Disconnect,
    UseRules(Option<String>),
    SetTun(bool),
    Open,
    Quit,
}

#[derive(Clone, Copy, PartialEq)]
pub enum TrayStatus {
    Off,
    Connecting,
    ProxyOff,
    Connected,
}

#[derive(Clone, PartialEq)]
pub struct TrayServer {
    pub id: String,
    pub name: String,
    /// The server Astryx is (or would be) connected to.
    pub current: bool,
}

#[derive(Clone, PartialEq)]
pub struct TrayState {
    #[cfg(windows)]
    pub tint: crate::theme::Tint,
    pub status: TrayStatus,
    /// "Connected to … · 1.2.3.4 NL", or "Not connected".
    pub summary: String,
    /// Servers by source: (source name, its servers).
    pub groups: Vec<(String, Vec<TrayServer>)>,
    /// Rule sets: (id, name, in use).
    pub rule_sets: Vec<(String, String, bool)>,
    /// Routing every app through TUN (else the system proxy).
    pub tun: bool,
}

