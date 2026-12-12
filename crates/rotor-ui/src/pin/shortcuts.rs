use super::{menu::Command, *};
use crate::shortcut::{ModifierPress, recorded_key};
use rotor_runtime::shortcuts::{Shortcut, ShortcutMatch, ShortcutMatcher};
use std::time::Instant;

pub(super) struct PinShortcuts {
    bindings: Vec<(Shortcut, Command)>,
    matcher: ShortcutMatcher,
    pub(super) modifiers: ModifierPress,
}

impl PinShortcuts {
    pub(super) fn new(config: &Config) -> Self {
        let bindings = [
            ("shortcut_pinwin_save", Command::Save),
            ("shortcut_pinwin_copy", Command::Copy),
            ("shortcut_pinwin_close", Command::Close),
            ("shortcut_pinwin_hide", Command::Minimize),
        ]
        .into_iter()
        .filter(|(key, _)| rotor_common::config::shortcut_enabled(config, key))
        .filter_map(|(key, command)| Some((config.get(key)?.parse().ok()?, command)))
        .collect();
        Self {
            bindings,
            matcher: Default::default(),
            modifiers: Default::default(),
        }
    }

    pub(super) fn reset(&mut self) {
        self.matcher.reset();
        self.modifiers = ModifierPress::default();
    }

    pub(super) fn press(&mut self, key: Shortcut) -> ShortcutMatch {
        self.matcher.press(
            key,
            Instant::now(),
            self.bindings.iter().map(|(binding, _)| *binding),
        )
    }
}

impl PinView {
    pub(super) fn pin_modifiers(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mode.captures_input() || self.mode.canvas_drag() {
            self.shortcuts.reset();
        } else if let Some(input) = self
            .shortcuts
            .modifiers
            .changed(event.modifiers, Instant::now())
        {
            self.dispatch_pin_shortcut(input, window, cx);
        }
    }

    pub(super) fn pin_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mode.captures_input() || event.is_held {
            return;
        }
        if let Ok(Some(key)) = recorded_key(&event.keystroke, true) {
            self.dispatch_pin_shortcut(Shortcut::Chord(key), window, cx);
        } else {
            self.shortcuts.reset();
        }
    }

    fn dispatch_pin_shortcut(
        &mut self,
        input: Shortcut,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self.shortcuts.press(input);
        if result == ShortcutMatch::None {
            return;
        }
        if let ShortcutMatch::Trigger(key) = result
            && let Some(&(_, command)) = self
                .shortcuts
                .bindings
                .iter()
                .find(|(binding, _)| *binding == key)
        {
            self.execute_command(command, window, cx);
        }
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, PinShortcuts, Shortcut, ShortcutMatch};

    #[test]
    fn pin_bindings_follow_settings_and_do_not_carry_pending_input_across_resets() {
        let mut config = Config::from([
            ("shortcut_pinwin_save".into(), "G S".into()),
            ("shortcut_pinwin_copy".into(), "Ctrl Ctrl".into()),
            ("shortcut_pinwin_close".into(), "Escape".into()),
            ("shortcut_pinwin_hide".into(), "".into()),
            ("shortcut_pinwin_close_enabled".into(), "false".into()),
        ]);
        let mut keys = PinShortcuts::new(&config);
        assert_eq!(keys.bindings.len(), 2);
        let key = |value: &str| value.parse::<Shortcut>().unwrap();
        assert_eq!(keys.press(key("G")), ShortcutMatch::Pending);
        keys.reset();
        assert_eq!(keys.press(key("S")), ShortcutMatch::None);
        assert_eq!(keys.press(key("G")), ShortcutMatch::Pending);
        assert_eq!(keys.press(key("S")), ShortcutMatch::Trigger(key("G S")));
        assert_eq!(keys.press(key("Ctrl")), ShortcutMatch::Pending);
        assert_eq!(
            keys.press(key("Ctrl")),
            ShortcutMatch::Trigger(key("Ctrl Ctrl"))
        );
        assert_eq!(keys.press(key("Esc")), ShortcutMatch::None);
        config.insert("shortcut_pinwin_close_enabled".into(), "true".into());
        let mut keys = PinShortcuts::new(&config);
        assert_eq!(
            keys.press(key("Esc")),
            ShortcutMatch::Trigger(key("Escape"))
        );
    }
}
