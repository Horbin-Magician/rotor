use super::{Permission, WindowRect};
use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem;
use windows::Win32::System::{ProcessStatus, Threading};

/// The journal index accepts NTFS drive letters without a colon or separator.
pub fn search_roots() -> Vec<String> {
    let drives = unsafe { FileSystem::GetLogicalDrives() };
    (b'A'..=b'Z')
        .filter(|drive| drives & (1 << (drive - b'A')) != 0 && is_ntfs(*drive))
        .map(|drive| char::from(drive).to_string())
        .collect()
}

fn is_ntfs(drive: u8) -> bool {
    let root = [drive, b':', b'\\', 0];
    let mut name = [0u8; windows::Win32::Foundation::MAX_PATH as usize];
    // Only the filesystem name is needed. Both buffers live through the call.
    unsafe {
        FileSystem::GetVolumeInformationA(
            windows::core::PCSTR(root.as_ptr()),
            None,
            None,
            None,
            None,
            Some(&mut name),
        )
        .is_ok()
            && name.starts_with(b"NTFS\0")
    }
}

// On Windows, enumerate top-level windows directly so the rects cover the full
// visible frame (title bar included) in physical pixels, and a single bad
// window cannot fail the whole list.
pub fn get_all_window_rect() -> Result<Vec<WindowRect>, Box<dyn std::error::Error>> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
    };

    unsafe extern "system" fn enum_window_callback(hwnd: HWND, state: LPARAM) -> BOOL {
        let hwnds = &mut *(state.0 as *mut Vec<HWND>);
        hwnds.push(hwnd);
        BOOL(1)
    }

    let mut hwnds: Vec<HWND> = Vec::new();
    unsafe {
        EnumWindows(
            Some(enum_window_callback),
            LPARAM(&mut hwnds as *mut Vec<HWND> as isize),
        )?;
    }

    let current_pid = unsafe { Threading::GetCurrentProcessId() };
    let window_count = hwnds.len() as i32;
    let mut res = Vec::new();

    // EnumWindows enumerates top-level windows in Z order, topmost first
    for (index, hwnd) in hwnds.into_iter().enumerate() {
        let rect = unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                continue;
            }

            // Skip windows owned by the current process (mask/pin windows)
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == current_pid {
                continue;
            }

            // Skip Program Manager
            let mut class_name = [0u16; 256];
            let class_name_len = GetClassNameW(hwnd, &mut class_name) as usize;
            if String::from_utf16_lossy(&class_name[..class_name_len]) == "Progman" {
                continue;
            }

            // Skip cloaked windows (other virtual desktops, hidden UWP windows)
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut std::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                continue;
            }

            // Visible frame bounds in physical pixels, title bar included
            let mut rect = RECT::default();
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut rect as *mut RECT as *mut std::ffi::c_void,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_err()
            {
                continue;
            }
            rect
        };

        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width <= 0 || height <= 0 {
            continue;
        }

        let z = window_count - index as i32;
        res.push((rect.left, rect.top, z, width as u32, height as u32));
    }

    Ok(res)
}

pub fn get_cursor_position() -> Result<(i32, i32), Box<dyn std::error::Error>> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let mut point = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut point)?;
    }
    Ok((point.x, point.y))
}

/// Private working set in bytes.
pub fn resident_bytes() -> Result<u64, Box<dyn std::error::Error>> {
    let mut counters = ProcessStatus::PROCESS_MEMORY_COUNTERS_EX2 {
        cb: std::mem::size_of::<ProcessStatus::PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };

    unsafe {
        ProcessStatus::GetProcessMemoryInfo(
            Threading::GetCurrentProcess(),
            // EX2 extends the C-layout base structure; pass the full buffer size.
            std::ptr::from_mut(&mut counters).cast(),
            std::mem::size_of::<ProcessStatus::PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        )?;
    }

    // PrivateUsage measures commit, not resident private pages.
    Ok(counters.PrivateWorkingSetSize as u64)
}

pub fn get_permission_statuses() -> [(Permission, bool); 3] {
    [
        (Permission::Administrator, crate::desktop::is_elevated()),
        (Permission::ScreenCapture, true),
        (Permission::FileSearch, true),
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn current_process_private_working_set_is_available() {
        let memory = super::resident_bytes().expect("private working set query failed");
        assert!(memory > 0);
    }

    #[test]
    fn get_all_window_rect_returns_valid_rects() {
        let rects = super::get_all_window_rect().expect("get_all_window_rect failed");
        assert!(!rects.is_empty(), "expected at least one visible window");
        for &(x, y, z, width, height) in &rects {
            assert!(
                width > 0 && height > 0,
                "invalid rect: {x},{y},{z},{width}x{height}"
            );
        }
    }
}
