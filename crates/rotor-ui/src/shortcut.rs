use global_hotkey::hotkey::{HotKey, Modifiers};
use gpui_kit::Keystroke;
use rotor_runtime::shortcuts::{MAX_HOLD, Modifier, Shortcut};
use std::time::Instant;

pub(crate) fn display_label(value: &str) -> String {
    effective_label(value, false)
}

pub(crate) fn effective_label(value: &str, development: bool) -> String {
    let Ok(shortcut) = value.parse::<Shortcut>() else {
        return value.to_owned();
    };
    shortcut.effective(development).label()
}

// GPUI reports shifted punctuation as the resulting character, clearing
// Shift. Recover the underlying US key before constructing a native HotKey.
fn physical_key(key: &str) -> (&str, bool) {
    const SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?";
    const BASE: &str = "`1234567890-=[]\\;',./";
    if key.len() == 1
        && let Some(index) = SHIFTED.find(key)
    {
        return (&BASE[index..index + 1], true);
    }
    match key {
        " " => ("Space", false),
        "print-screen" | "print_screen" | "snapshot" => ("PrintScreen", false),
        _ => (key, false),
    }
}

pub(crate) fn recorded_key(event: &Keystroke, local: bool) -> Result<Option<HotKey>, &'static str> {
    let key = event.key.to_ascii_lowercase();
    if [
        "control", "ctrl", "alt", "shift", "cmd", "super", "platform", "win", "fn", "function",
    ]
    .contains(&key.as_str())
    {
        return Ok(None);
    }
    let (name, shifted) = physical_key(&key);
    let function_key = name
        .strip_prefix('f')
        .and_then(|key| key.parse::<u8>().ok())
        .is_some_and(|key| (1..=24).contains(&key));
    if event.modifiers.function {
        return Err("Fn combinations are unavailable");
    }
    if !local
        && !event.modifiers.control
        && !event.modifiers.platform
        && !event.modifiers.alt
        && !function_key
        && !name.eq_ignore_ascii_case("PrintScreen")
    {
        return Err("Use Ctrl, Alt, Cmd/Win, a function key or PrintScreen");
    }
    let mut mods = Modifiers::empty();
    mods.set(Modifiers::CONTROL, event.modifiers.control);
    mods.set(Modifiers::ALT, event.modifiers.alt);
    mods.set(Modifiers::SHIFT, event.modifiers.shift || shifted);
    mods.set(Modifiers::SUPER, event.modifiers.platform);
    let key = name
        .parse::<HotKey>()
        .map_err(|_| "Unsupported shortcut key")?;
    Ok(Some(HotKey::new(Some(mods), key.key)))
}

/// A modifier is a tap only on a clean release. In particular, pressing a
/// second modifier and releasing it must not arm the still-held first one.
#[derive(Default)]
pub(crate) struct ModifierPress {
    held: bool,
    pending: Option<(Modifier, Instant)>,
}

impl ModifierPress {
    pub(crate) fn interrupt(&mut self) {
        self.pending = None;
    }

    pub(crate) fn changed(&mut self, keys: gpui_kit::Modifiers, now: Instant) -> Option<Shortcut> {
        if !keys.modified() {
            self.held = false;
            let (key, down) = self.pending.take()?;
            return (now.saturating_duration_since(down) <= MAX_HOLD).then_some(Shortcut::Tap(key));
        }
        if !self.held && keys.number_of_modifiers() == 1 && !keys.function {
            let key = if keys.control {
                Modifier::Control
            } else if keys.alt {
                Modifier::Alt
            } else if keys.platform {
                Modifier::Platform
            } else {
                Modifier::Shift
            };
            self.pending = Some((key, now));
        } else if keys.number_of_modifiers() != 1 {
            self.interrupt();
        }
        self.held = true;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn shifted_symbols_roundtrip_as_shift_and_a_base_key() {
        for (symbol, base) in [
            ("!", "1"),
            ("@", "2"),
            (")", "0"),
            ("~", "`"),
            ("_", "-"),
            ("+", "="),
            ("{", "["),
            ("}", "]"),
            ("|", "\\"),
            (":", ";"),
            ("\"", "'"),
            ("<", ","),
            (">", "."),
            ("?", "/"),
        ] {
            let mut event = Keystroke::parse("ctrl-s").unwrap();
            event.key = symbol.into();
            assert_eq!(
                recorded_key(&event, false).unwrap().unwrap(),
                format!("Ctrl+Shift+{base}").parse().unwrap()
            );
            event.modifiers = gpui_kit::Modifiers::command();
            assert_eq!(
                recorded_key(&event, false).unwrap().unwrap(),
                format!("Cmd+Shift+{base}").parse().unwrap()
            );
        }
        assert_eq!(
            recorded_key(&Keystroke::parse("printscreen").unwrap(), false)
                .unwrap()
                .unwrap(),
            "PrintScreen".parse().unwrap()
        );
    }

    #[test]
    fn labels_distinguish_sequences_taps_and_development_prefixes() {
        assert_eq!(
            effective_label("Ctrl+K Ctrl+S", true),
            "Ctrl+Alt+K → Ctrl+S"
        );
        assert_eq!(display_label("shift+control+KeyA"), "Ctrl+Shift+A");
        assert_eq!(effective_label("Ctrl Ctrl", true), "Ctrl ×2");
        assert_eq!(
            display_label("Super"),
            if cfg!(target_os = "macos") {
                "Cmd"
            } else {
                "Win"
            }
        );
        assert_eq!(display_label(""), "");
    }

    #[test]
    fn a_short_clean_release_is_required_for_a_tap() {
        use gpui_kit::Modifiers as Keys;
        let mut press = ModifierPress::default();
        let now = Instant::now();
        for interrupt in [true, false] {
            press.changed(Keys::control(), now);
            if interrupt {
                press.interrupt();
            } else {
                press.changed(
                    Keys {
                        shift: true,
                        ..Keys::control()
                    },
                    now,
                );
                press.changed(Keys::control(), now);
            }
            assert_eq!(press.changed(Keys::none(), now), None);
        }
        press.changed(Keys::control(), now);
        assert_eq!(
            press.changed(Keys::none(), now + Duration::from_secs(1)),
            None
        );
        press.changed(Keys::control(), now);
        assert_eq!(
            press.changed(Keys::none(), now),
            Some(Shortcut::Tap(Modifier::Control))
        );
    }
}
