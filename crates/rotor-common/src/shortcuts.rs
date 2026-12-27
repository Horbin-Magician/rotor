//! Built-in shortcut settings, in display order. Quick actions are user-defined.
use crate::{config::shortcut_enabled, Config, Settings};

#[derive(Clone, Copy)]
pub struct ShortcutSetting {
    pub key: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
    default: &'static str,
}

impl ShortcutSetting {
    /// Inactive shortcuts keep their stored values, but never participate in matching.
    pub fn binding(self, config: &Config) -> Option<&str> {
        let value = config.text(self.key).trim();
        (!value.is_empty() && shortcut_enabled(config, self.key)).then_some(value)
    }
}

const fn setting(
    key: &'static str,
    zh: &'static str,
    en: &'static str,
    default: &'static str,
) -> ShortcutSetting {
    ShortcutSetting {
        key,
        zh,
        en,
        default,
    }
}

pub const CAPTURE: ShortcutSetting = setting("shortcut_screenshot", "截图", "Screenshot", "S");
pub const SEARCH: ShortcutSetting = setting("shortcut_search", "搜索", "Search", "F");
pub const TRANSLATE_SELECTION: ShortcutSetting = setting(
    "shortcut_translate_select",
    "划词翻译",
    "Selection translation",
    "D",
);
pub const TRANSLATE_INPUT: ShortcutSetting = setting(
    "shortcut_translate_input",
    "输入翻译",
    "Input translation",
    "W",
);
pub const PIN_SAVE: ShortcutSetting =
    setting("shortcut_pinwin_save", "贴图保存", "Save pinned image", "S");
pub const PIN_COPY: ShortcutSetting = setting(
    "shortcut_pinwin_copy",
    "贴图复制",
    "Copy pinned image",
    "Enter",
);
pub const PIN_CLOSE: ShortcutSetting = setting(
    "shortcut_pinwin_close",
    "贴图关闭",
    "Close pinned image",
    "Escape",
);
pub const PIN_MINIMIZE: ShortcutSetting = setting(
    "shortcut_pinwin_hide",
    "贴图最小化",
    "Minimize pinned image",
    "H",
);

pub const GLOBAL: &[ShortcutSetting] = &[CAPTURE, SEARCH, TRANSLATE_SELECTION, TRANSLATE_INPUT];
pub const PIN: &[ShortcutSetting] = &[PIN_SAVE, PIN_COPY, PIN_CLOSE, PIN_MINIMIZE];

pub fn all() -> impl Iterator<Item = &'static ShortcutSetting> {
    GLOBAL.iter().chain(PIN)
}

pub fn is_pin(key: &str) -> bool {
    PIN.iter().any(|setting| setting.key == key)
}

pub(crate) fn add_defaults(config: &mut Config) {
    let modifier = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    for setting in GLOBAL {
        config.insert(
            setting.key.into(),
            format!("{modifier}+Shift+{}", setting.default),
        );
    }
    for setting in PIN {
        config.insert(setting.key.into(), setting.default.into());
    }
}
