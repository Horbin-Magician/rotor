use std::error::Error;

pub(super) fn open_file(file_path: &str) -> Result<(), Box<dyn Error>> {
    std::process::Command::new("open").arg(file_path).spawn()?;
    Ok(())
}

pub(super) fn open_file_as_admin(file_path: &str) -> Result<(), Box<dyn Error>> {
    log::info!("macOS does not support elevated open; opening normally instead");
    open_file(file_path)
}

pub(super) fn reveal_in_folder(file_path: &str) -> Result<(), Box<dyn Error>> {
    std::process::Command::new("open")
        .arg("-R")
        .arg(file_path)
        .spawn()?;
    Ok(())
}

pub fn available_space(directory: &std::path::Path) -> std::io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(directory.as_os_str().as_bytes())?;
    let mut stats = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: path is NUL-terminated and statfs initializes stats on success.
    let stats = unsafe {
        if libc::statfs(path.as_ptr(), stats.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        stats.assume_init()
    };
    Ok(stats.f_bavail.saturating_mul(u64::from(stats.f_bsize)))
}
