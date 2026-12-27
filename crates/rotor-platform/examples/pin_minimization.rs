//! Run on macOS's main thread: cargo run -p rotor-platform --example pin_minimization --locked
//! Uses only a synthetic native panel and does not initialize a Rotor profile.
#[cfg(target_os = "macos")]
fn main() {
    use objc2_app_kit::{NSApplication, NSBackingStoreType, NSPanel, NSWindowStyleMask};
    use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};
    use raw_window_handle::{AppKitWindowHandle, RawWindowHandle, WindowHandle};
    use rotor_platform::overlay::{
        client_bounds, disable_window_rounding, enable_pin_minimization, window_minimized,
    };

    let main = MainThreadMarker::new().expect("Run on the main thread");
    let application = NSApplication::sharedApplication(main);
    rotor_platform::desktop::set_dock_visible(true).unwrap();
    application.finishLaunching();
    // Match GPUI's titlebar-less, nonactivating pin panel.
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::FullSizeContentView
        | NSWindowStyleMask::NonactivatingPanel;
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        main.alloc(),
        NSRect::new(NSPoint::new(100., 100.), NSSize::new(64., 64.)),
        style,
        NSBackingStoreType::Buffered,
        false,
    );
    unsafe { panel.setReleasedWhenClosed(false) };
    let view = panel.contentView().expect("Panel content view");
    let raw = AppKitWindowHandle::new(std::ptr::NonNull::from(&*view).cast());
    // The panel and content view stay alive for the entire borrowed handle use.
    let handle = unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(raw)) };
    assert_eq!(window_minimized(handle), None);
    enable_pin_minimization(handle).unwrap();
    assert_eq!(panel.styleMask(), style | NSWindowStyleMask::Miniaturizable);
    let bounds = client_bounds(handle, 2.).unwrap();
    for _ in 0..2 {
        disable_window_rounding(handle).unwrap();
        assert_eq!(
            panel.styleMask(),
            NSWindowStyleMask::NonactivatingPanel | NSWindowStyleMask::Miniaturizable,
        );
        assert_eq!(client_bounds(handle, 2.).unwrap(), bounds);
    }
    enable_pin_minimization(handle).unwrap();
    assert_eq!(
        panel.styleMask(),
        NSWindowStyleMask::NonactivatingPanel | NSWindowStyleMask::Miniaturizable
    );
    for kind in [
        objc2_app_kit::NSWindowButton::CloseButton,
        objc2_app_kit::NSWindowButton::MiniaturizeButton,
        objc2_app_kit::NSWindowButton::ZoomButton,
    ] {
        if let Some(button) = panel.standardWindowButton(kind) {
            assert!(button.isHidden());
        }
    }
    let roundtrip = || {
        panel.miniaturize(None);
        wait_for_minimized(handle, true);
        panel.deminiaturize(None);
        wait_for_minimized(handle, false);
    };
    panel.orderFront(None);
    assert_eq!(window_minimized(handle), Some(false));
    roundtrip();
    panel.orderOut(None);
    assert_eq!(window_minimized(handle), None);
    // Restoring a saved minimized pin starts from an unshown native window.
    roundtrip();
    // Rotor can also run as a tray-only accessory before Settings is opened.
    rotor_platform::desktop::set_dock_visible(false).unwrap();
    panel.orderFront(None);
    roundtrip();
    panel.orderOut(None);
    println!("Synthetic square pin geometry, minimization and restoration passed");
}

#[cfg(target_os = "macos")]
fn wait_for_minimized(handle: raw_window_handle::WindowHandle<'_>, expected: bool) {
    use objc2_foundation::{NSDate, NSRunLoop};
    use rotor_platform::overlay::window_minimized;
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(5);
    let run_loop = NSRunLoop::mainRunLoop();
    // A hidden panel can report miniaturized before its Dock transition ends.
    // Do not immediately reverse the animation with a synthetic restore.
    let settle = if expected {
        Duration::from_millis(600)
    } else {
        Duration::ZERO
    };
    let mut since = None;
    loop {
        run_loop.runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));
        let state = window_minimized(handle);
        if state != Some(expected) {
            since = None;
        } else if since.get_or_insert_with(Instant::now).elapsed() >= settle {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Timed out waiting for minimized={expected}, got {state:?}"
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("This native check requires macOS");
}
