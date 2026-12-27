//! Desktop shell integration: link handling, Dock/application policy, elevation
//! and startup diagnostics.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{system_dark, AppearanceObserver};
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
use macos as native;
#[cfg(target_os = "windows")]
use windows as native;

pub fn open_url(value: &str) -> Result<(), String> {
    let url = url::Url::parse(value).map_err(|error| error.to_string())?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("Only HTTP and HTTPS links can be opened".into());
    }
    native::open_url(&url)
}

/// Sets the running application's icon, including launches outside an app bundle.
#[cfg(target_os = "macos")]
pub use native::set_application_icon;

/// Changes the macOS application policy on the desktop main thread.
#[cfg(target_os = "macos")]
pub use native::set_dock_visible;

pub use native::show_startup_error;

/// Keep the OS from blocking this process in a modal error dialog when a
/// corrupt executable or missing file is encountered. Intended for the
/// unattended recovery launcher, which reports failures itself.
#[cfg(target_os = "windows")]
pub use native::suppress_error_dialogs;

#[cfg(target_os = "windows")]
pub use native::is_elevated;

#[cfg(target_os = "windows")]
pub use native::launch_elevated;

#[cfg(target_os = "windows")]
pub use native::launch_update_installer;

#[cfg(target_os = "windows")]
pub use native::rollback_failed_install;

#[cfg(test)]
mod tests {
    #[test]
    fn external_link_handler_rejects_non_web_schemes_before_launch() {
        assert!(super::open_url("javascript:alert(1)").is_err());
        assert!(super::open_url("file:///C:/Windows/system.ini").is_err());
    }
}
