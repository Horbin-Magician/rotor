//! Process, volume, cursor and window-list queries used by search and capture.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
use macos as native;
#[cfg(target_os = "windows")]
use windows as native;

pub use native::{
    get_all_window_rect, get_cursor_position, get_permission_statuses, resident_bytes, search_roots,
};

/// Visible windows of other processes in front-to-back order.
/// Values are (x, y, z, width, height). Larger z is closer to the front.
pub type WindowRect = (i32, i32, i32, u32, u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Administrator,
    Accessibility,
    ScreenCapture,
    FileSearch,
}
