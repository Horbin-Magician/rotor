//! Adapt the tray library's menu to the platform's owner drawing.
//!
//! Lifecycle (attach/detach with the tray owner window) stays here; every
//! Win32 call lives in `rotor_platform::tray_menu`.
use rotor_platform::tray_menu::{MenuAppearance, MenuColors, OwnerDrawnMenu};
use tray_icon::{
    TrayIcon,
    menu::{ContextMenu, Menu},
};

// muda seals ContextMenu. Keep the painter alongside the tray that owns the
// menu, and detach it before replacing the HMENU or destroying the owner.
pub struct NativeTray {
    native: Option<OwnerDrawnMenu>,
    tray: TrayIcon,
}

impl NativeTray {
    pub fn new(tray: TrayIcon) -> Self {
        Self { native: None, tray }
    }

    fn detach(&mut self) {
        if let Some(native) = self.native.take() {
            // SAFETY: the tray still owns the same window on this UI thread.
            unsafe { native.detach_owner(self.tray.window_handle() as isize) };
        }
    }

    pub fn set_menu(&mut self, menu: Menu, config: &rotor_common::Config) -> Result<(), String> {
        let forced_dark = rotor_common::Settings::theme(config).forced_dark();
        let native = OwnerDrawnMenu::new(
            menu.hpopupmenu(),
            MenuAppearance {
                light: menu_colors(false),
                dark: menu_colors(true),
                forced_dark,
            },
        )?;
        // Finish all fallible preparation before touching the current menu.
        self.detach();
        self.tray.set_menu(Some(Box::new(menu)));
        // SAFETY: set_menu has installed muda's subclass. The tray keeps the
        // window alive until detach runs here or in Drop.
        unsafe { native.attach_owner(self.tray.window_handle() as isize) };
        self.native = Some(native);
        Ok(())
    }
}

fn menu_colors(dark: bool) -> MenuColors {
    let palette = rotor_ui::surface_palette(dark);
    MenuColors {
        background: palette.background,
        foreground: palette.foreground,
        hover: palette.hover,
        border: palette.border,
    }
}

impl Drop for NativeTray {
    fn drop(&mut self) {
        self.detach();
    }
}
