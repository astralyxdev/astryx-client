//! Per-user login item for the desktop app. The privileged network helper
//! has its own lifecycle and never enters this code.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Unavailable,
    Disabled,
    Enabled,
    #[cfg(target_os = "macos")]
    NeedsApproval,
    #[cfg(any(windows, test))]
    Moved,
}

#[derive(Clone, Copy)]
pub enum Request {
    Launch(Option<bool>),
    Refresh,
    Set(bool),
}

impl Request {
    fn change(self, status: Status) -> Option<bool> {
        match (self, status) {
            (_, Status::Unavailable) => None,
            // Apply the default only once. Respect removals in system settings.
            (Self::Launch(None), Status::Disabled) => Some(true),
            // The Windows download includes the version in the filename.
            #[cfg(any(windows, test))]
            (Self::Launch(Some(true)), Status::Moved) => Some(true),
            (Self::Set(true), Status::Disabled) => Some(true),
            (Self::Set(false), Status::Enabled) => Some(false),
            #[cfg(any(windows, test))]
            (Self::Set(enabled), Status::Moved) => Some(enabled),
            _ => None,
        }
    }
}

pub fn update(request: Request) -> Result<Status, String> {
    if cfg!(any(test, debug_assertions)) {
        return Ok(Status::Unavailable);
    }
    // GPUI runs this on a worker thread.
    #[cfg(target_os = "macos")]
    {
        objc2::rc::autoreleasepool(|_| apply(request))
    }
    #[cfg(windows)]
    apply(request)
}

fn apply(request: Request) -> Result<Status, String> {
    let current = native::status()?;
    if let Some(enabled) = request.change(current) {
        native::set(enabled)?;
        return native::status();
    }
    Ok(current)
}

#[cfg(target_os = "macos")]
mod native {
    use super::Status;
    use objc2_foundation::NSBundle;
    use objc2_service_management::{SMAppService, SMAppServiceStatus};

    pub(super) fn status() -> Result<Status, String> {
        let bundle = NSBundle::mainBundle();
        // The installer volume and Gatekeeper's temporary copy disappear.
        let path = bundle.bundlePath().to_string();
        if !objc2::available!(macos = 13.0)
            || bundle
                .bundleIdentifier()
                .is_none_or(|id| id.to_string() != "dev.astralyx.astryx")
            || path.contains("/AppTranslocation/")
            || path.starts_with("/Volumes/Astryx ")
        {
            return Ok(Status::Unavailable);
        }
        // SAFETY: macOS 13+ and the signed Astryx application bundle.
        match unsafe { SMAppService::mainAppService().status() } {
            SMAppServiceStatus::Enabled => Ok(Status::Enabled),
            SMAppServiceStatus::NotRegistered => Ok(Status::Disabled),
            SMAppServiceStatus::RequiresApproval => Ok(Status::NeedsApproval),
            _ => Err("macOS couldn't find the Astryx login item.".into()),
        }
    }

    pub(super) fn set(enabled: bool) -> Result<(), String> {
        // SAFETY: update checks availability and the bundle before changing it.
        unsafe {
            let item = SMAppService::mainAppService();
            if enabled {
                item.registerAndReturnError()
            } else {
                item.unregisterAndReturnError()
            }
        }
        .map_err(|error| error.localizedDescription().to_string())
    }
}

#[cfg(target_os = "macos")]
pub fn open_login_settings() {
    // SAFETY: called from the Settings button on the app's main thread.
    if objc2::available!(macos = 13.0) {
        unsafe { objc2_service_management::SMAppService::openSystemSettingsLoginItems() };
    }
}

#[cfg(windows)]
mod native {
    use super::Status;
    use std::{ffi::OsString, io, os::windows::ffi::OsStrExt};
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, KEY_SET_VALUE},
    };

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "Astryx";

    fn command() -> io::Result<OsString> {
        let mut line = OsString::from("\"");
        line.push(std::env::current_exe()?);
        line.push("\"");
        Ok(line)
    }

    pub(super) fn status() -> Result<Status, String> {
        let entry = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(RUN)
            .and_then(|key| key.get_value::<OsString, _>(NAME));
        match entry {
            Ok(value) if value == command().map_err(|e| e.to_string())? => Ok(Status::Enabled),
            Ok(_) => Ok(Status::Moved),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Status::Disabled),
            Err(e) => Err(e.to_string()),
        }
    }

    pub(super) fn set(enabled: bool) -> Result<(), String> {
        let user = RegKey::predef(HKEY_CURRENT_USER);
        if enabled {
            let line = command().map_err(|e| e.to_string())?;
            if line.encode_wide().count() > 260 {
                return Err("Move Astryx to a shorter path to enable startup.".into());
            }
            user.create_subkey_with_flags(RUN, KEY_SET_VALUE)
                .and_then(|(key, _)| key.set_value(NAME, &line))
        } else {
            user.open_subkey_with_flags(RUN, KEY_SET_VALUE)
                .and_then(|key| key.delete_value(NAME))
        }
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::store::Store;

    #[test]
    fn new_and_existing_profiles_get_the_default_once() {
        let older: Store = serde_json::from_str(r#"{"tun_mode":false}"#).unwrap();
        for store in [Store::default(), older] {
            let launch = Request::Launch(store.open_at_login);
            assert_eq!(launch.change(Status::Disabled), Some(true));
            assert_eq!(launch.change(Status::Enabled), None);
            assert_eq!(launch.change(Status::Unavailable), None);
        }
    }

    #[test]
    fn opt_out_survives_saving_and_external_removal_is_respected() {
        let store = Store {
            open_at_login: Some(false),
            ..Default::default()
        };
        let saved: Store = serde_json::from_str(&serde_json::to_string(&store).unwrap()).unwrap();
        assert_eq!(saved.open_at_login, Some(false));
        assert_eq!(Request::Launch(saved.open_at_login).change(Status::Disabled), None);
        assert_eq!(Request::Launch(Some(true)).change(Status::Disabled), None);
        assert_eq!(Request::Refresh.change(Status::Disabled), None);
    }

    #[test]
    fn settings_can_enable_and_disable_without_repeating_a_write() {
        assert_eq!(Request::Set(true).change(Status::Disabled), Some(true));
        assert_eq!(Request::Set(true).change(Status::Enabled), None);
        assert_eq!(Request::Set(false).change(Status::Enabled), Some(false));
        assert_eq!(Request::Set(false).change(Status::Disabled), None);
    }

    #[test]
    fn only_move_a_windows_entry_that_was_enabled() {
        assert_eq!(Request::Launch(Some(true)).change(Status::Moved), Some(true));
        assert_eq!(Request::Launch(Some(false)).change(Status::Moved), None);
        assert_eq!(Request::Refresh.change(Status::Moved), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn never_override_macos_approval() {
        assert_eq!(Request::Launch(None).change(Status::NeedsApproval), None);
        assert_eq!(Request::Launch(Some(true)).change(Status::NeedsApproval), None);
    }

    #[test]
    fn test_builds_cannot_register_at_login() {
        assert_eq!(update(Request::Launch(None)), Ok(Status::Unavailable));
        assert_eq!(update(Request::Set(true)), Ok(Status::Unavailable));
    }
}
