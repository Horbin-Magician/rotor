//! File launching and icon helpers shared by search and the shell.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
use macos as native;
#[cfg(target_os = "windows")]
use windows as native;

pub use native::available_space;

use file_icon_provider::get_file_icon;
use image::RgbaImage;
use std::error::Error;
use std::path::Path;

pub enum FileAction {
    Open,
    Reveal,
    #[cfg(target_os = "windows")]
    OpenAsAdmin,
}

impl FileAction {
    pub fn run(self, path: &str) -> Result<(), Box<dyn Error>> {
        if !Path::new(path).exists() {
            return Err(format!("File does not exist: {path}").into());
        }
        match self {
            Self::Open => native::open_file(path),
            Self::Reveal => native::reveal_in_folder(path),
            #[cfg(target_os = "windows")]
            Self::OpenAsAdmin => native::open_file_as_admin(path),
        }
    }
}

/// Native RGBA pixels; callers can share them without PNG/Base64 round trips.
pub fn file_icon(file_path: &str) -> Option<RgbaImage> {
    let path = Path::new(file_path);
    if !path.exists() {
        return None;
    }
    let icon = get_file_icon(path, 64).ok()?;
    RgbaImage::from_raw(icon.width, icon.height, icon.pixels)
}
