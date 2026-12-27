mod matcher;
mod shortcut;

use global_hotkey::hotkey::HotKey;
pub use matcher::{ShortcutMatch, ShortcutMatcher, DOUBLE_TAP_WINDOW, SEQUENCE_WINDOW};
use rotor_common::{config::shortcut_enabled, shortcuts, Config, Settings};
pub use rotor_platform::modifier_taps::MAX_HOLD;
pub(crate) use shortcut::ShortcutSet;
pub use shortcut::{Modifier, Shortcut};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShortcutAction {
    Settings,
    Search,
    Capture,
    TranslateSelection,
    TranslateInput,
    Quick(String),
}
#[derive(Clone, Debug)]
pub struct ShortcutBinding {
    pub key: Shortcut,
    pub action: ShortcutAction,
}

pub fn bindings(config: &Config, development: bool) -> Result<Vec<ShortcutBinding>, String> {
    let mut bindings = Vec::new();
    if development {
        bindings.push(ShortcutBinding {
            key: "Ctrl+Alt+Shift+G".parse()?,
            action: ShortcutAction::Settings,
        });
    }
    let configured = [
        (shortcuts::SEARCH.key, ShortcutAction::Search),
        (shortcuts::CAPTURE.key, ShortcutAction::Capture),
        (
            shortcuts::TRANSLATE_SELECTION.key,
            ShortcutAction::TranslateSelection,
        ),
        (
            shortcuts::TRANSLATE_INPUT.key,
            ShortcutAction::TranslateInput,
        ),
    ];
    for (setting, action) in configured {
        if !shortcut_enabled(config, setting) {
            continue;
        }
        let value = config
            .get(setting)
            .ok_or_else(|| format!("Missing shortcut setting: {setting}"))?;
        if !value.trim().is_empty() {
            bindings.push(ShortcutBinding {
                key: value.parse::<Shortcut>()?.effective(development),
                action,
            });
        }
    }
    for action in crate::quick::actions_from_config(config)? {
        if action.enabled {
            bindings.push(ShortcutBinding {
                key: action.shortcut.parse::<Shortcut>()?.effective(development),
                action: ShortcutAction::Quick(action.id),
            });
        }
    }
    let mut keys = ShortcutSet::default();
    for binding in &bindings {
        let key = binding.key;
        keys.insert(key).map_err(|other| {
            conflict_message(config, ("全局快捷键", "Global shortcut"), key, other)
        })?;
    }
    Ok(bindings)
}

/// Modifier taps are passively observed, so the same release could execute
/// both actions in the foreground pin. Check this when either scope changes.
pub(crate) fn validate_modifier_scopes(
    config: &Config,
    global: &[ShortcutBinding],
) -> Result<(), String> {
    for shortcut in shortcuts::PIN {
        let Some(modifier) = shortcut
            .binding(config)
            .and_then(|value| value.parse::<Shortcut>().ok())
            .and_then(Shortcut::tap_modifier)
        else {
            continue;
        };
        if global
            .iter()
            .any(|binding| binding.key.tap_modifier() == Some(modifier))
        {
            let name = Shortcut::Tap(modifier).label();
            return Err(if config.locale().is_chinese() {
                format!("全局和贴图快捷键不能同时使用轻按或双击 {name}，请更换其中一个修饰键。")
            } else {
                format!("A tap on {name} would trigger both a global and a pin shortcut. Choose another modifier.")
            });
        }
    }
    Ok(())
}

pub fn validate_pin_shortcuts(config: &Config) -> Result<(), String> {
    let mut keys = ShortcutSet::default();
    for shortcut in shortcuts::PIN {
        let Some(value) = shortcut.binding(config) else {
            continue;
        };
        let key = value.parse::<Shortcut>()?;
        keys.insert(key).map_err(|other| {
            conflict_message(config, ("贴图快捷键", "Pin shortcut"), key, other)
        })?;
    }
    Ok(())
}

fn conflict_message(
    config: &Config,
    (zh, en): (&str, &str),
    key: Shortcut,
    other: Shortcut,
) -> String {
    let chinese = config.locale().is_chinese();
    if key == other {
        let key = key.label();
        return if chinese {
            format!("{zh}“{key}”已被使用，请换一个快捷键。")
        } else {
            format!("{en} “{key}” is already in use. Choose a different shortcut.")
        };
    }
    let (first, full) = match key {
        Shortcut::Chord(_) | Shortcut::Tap(_) => (key, other),
        _ => (other, key),
    };
    let (first, full) = (first.label(), full.label());
    if chinese {
        format!("{zh}“{first}”也是“{full}”的第一步，请更换其中一个快捷键。")
    } else {
        format!("{en} “{first}” is also the first step of “{full}”. Change one of these shortcuts.")
    }
}

pub trait HotkeyBackend {
    fn register(&mut self, key: HotKey) -> Result<(), String>;
    fn unregister(&mut self, key: HotKey) -> Result<(), String>;
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn production_bindings_do_not_add_the_development_settings_hotkey() {
        let directory = tempfile::tempdir().unwrap();
        let config = rotor_common::ConfigService::load_from(directory.path())
            .unwrap()
            .snapshot();
        let production = bindings(&config, false).unwrap();
        let development = bindings(&config, true).unwrap();
        assert!(development
            .iter()
            .any(|binding| binding.action == ShortcutAction::Settings));
        assert!(!production
            .iter()
            .any(|binding| binding.action == ShortcutAction::Settings));
        for field in shortcuts::GLOBAL {
            let key: Shortcut = field.binding(&config).unwrap().parse().unwrap();
            let action = &production
                .iter()
                .find(|binding| binding.key == key)
                .unwrap()
                .action;
            assert!(development
                .iter()
                .any(|binding| &binding.action == action && binding.key == key.effective(true)));
        }
    }

    #[test]
    fn quick_actions_and_builtins_share_the_effective_global_scope() {
        let mut config = Config::from([
            ("shortcut_search".into(), "Ctrl+K Ctrl+T".into()),
            ("shortcut_screenshot".into(), "Ctrl Ctrl".into()),
            ("shortcut_translate_select".into(), String::new()),
            ("shortcut_translate_input".into(), String::new()),
            (
                "quick_actions".into(),
                r#"[{"id":"test","name":"test","shortcut":"Ctrl+K Ctrl+S","command":"test"}]"#
                    .into(),
            ),
        ]);
        assert_eq!(bindings(&config, false).unwrap().len(), 3);
        for conflict in ["Ctrl+K", "Control+K Ctrl+S", "Ctrl"] {
            config.insert("shortcut_search".into(), conflict.into());
            assert!(bindings(&config, false).is_err(), "{conflict}");
        }
        config.insert("shortcut_search".into(), "Ctrl+Alt+K".into());
        assert!(bindings(&config, false).is_ok());
        assert!(bindings(&config, true).is_err());
    }
}

#[derive(Default)]
pub struct ShortcutRecording {
    active: std::sync::atomic::AtomicBool,
    session: std::sync::atomic::AtomicU64,
    quiet_until: std::sync::Mutex<Option<std::time::Instant>>,
}
impl ShortcutRecording {
    pub fn set(&self, active: bool) {
        if active {
            // Publish a new target before allowing native events to reach it.
            self.session
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
        let previous = self
            .active
            .swap(active, std::sync::atomic::Ordering::AcqRel);
        if previous && !active {
            *self
                .quiet_until
                .lock()
                .unwrap_or_else(|error| error.into_inner()) =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(500));
        }
    }
    pub fn active(&self) -> bool {
        self.active.load(std::sync::atomic::Ordering::Acquire)
    }
    pub fn session(&self) -> u64 {
        self.session.load(std::sync::atomic::Ordering::Acquire)
    }
    pub fn quiet(&self, now: std::time::Instant) -> bool {
        self.quiet_until
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some_and(|until| now < until)
    }
}

#[derive(Default)]
pub struct ShortcutDebounce {
    pressed: HashSet<u32>,
    last: std::collections::HashMap<u32, std::time::Instant>,
}
impl ShortcutDebounce {
    pub fn release(&mut self, id: u32) {
        self.pressed.remove(&id);
    }
    /// Consecutive chords may use the same key. A real release ends the
    /// debounce period, while repeats from a held key remain suppressed.
    pub fn press_sequence(&mut self, id: u32, now: std::time::Instant) -> bool {
        if !self.pressed.contains(&id) {
            self.last.remove(&id);
        }
        self.press(id, now)
    }
    pub fn press(&mut self, id: u32, now: std::time::Instant) -> bool {
        let elapsed = self
            .last
            .get(&id)
            .map(|last| now.saturating_duration_since(*last));
        if self.pressed.contains(&id)
            && elapsed.is_some_and(|elapsed| elapsed < std::time::Duration::from_secs(3))
        {
            return false;
        }
        if elapsed.is_some_and(|elapsed| elapsed < std::time::Duration::from_millis(500)) {
            return false;
        }
        self.pressed.insert(id);
        self.last.insert(id, now);
        true
    }
}

/// Applied on the shell's main thread. Config is written only after this stage.
pub struct ShortcutTransaction {
    added: Vec<HotKey>,
    removed: Vec<HotKey>,
}
impl ShortcutTransaction {
    /// Keep the caller's registration inventory aligned with each successful
    /// backend operation, including partially failed preparation and rollback.
    pub fn prepare(
        backend: &mut impl HotkeyBackend,
        registered: &mut Vec<HotKey>,
        new: &[HotKey],
    ) -> Result<Self, String> {
        let old_ids: HashSet<_> = registered.iter().map(HotKey::id).collect();
        let new_ids: HashSet<_> = new.iter().map(HotKey::id).collect();
        let remove: Vec<_> = registered
            .iter()
            .filter(|key| !new_ids.contains(&key.id()))
            .copied()
            .collect();
        let mut transaction = Self {
            added: Vec::new(),
            removed: Vec::new(),
        };
        let change = (|| {
            for key in remove {
                backend.unregister(key)?;
                registered.retain(|registered| registered.id() != key.id());
                transaction.removed.push(key);
            }
            for key in new.iter().filter(|key| !old_ids.contains(&key.id())) {
                backend.register(*key)?;
                registered.push(*key);
                transaction.added.push(*key);
            }
            Ok::<_, String>(())
        })();
        if let Err(error) = change {
            return Err(match transaction.rollback(backend, registered) {
                Ok(()) => error,
                Err(rollback) => format!("{error}; rollback: {rollback}"),
            });
        }
        Ok(transaction)
    }
    pub fn rollback(
        &self,
        backend: &mut impl HotkeyBackend,
        registered: &mut Vec<HotKey>,
    ) -> Result<(), String> {
        let mut errors = Vec::new();
        for key in self.added.iter().rev() {
            if !registered
                .iter()
                .any(|registered| registered.id() == key.id())
            {
                continue;
            }
            if let Err(error) = backend.unregister(*key) {
                errors.push(error);
            } else {
                registered.retain(|registered| registered.id() != key.id());
            }
        }
        for key in &self.removed {
            if registered
                .iter()
                .any(|registered| registered.id() == key.id())
            {
                continue;
            }
            if let Err(error) = backend.register(*key) {
                errors.push(error);
            } else {
                registered.push(*key);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;
    #[derive(Default)]
    struct Registry {
        keys: HashSet<u32>,
        fail: HashSet<u32>,
        fail_unregister: Option<u32>,
    }
    impl HotkeyBackend for Registry {
        fn register(&mut self, key: HotKey) -> Result<(), String> {
            if self.fail.contains(&key.id()) {
                return Err("shortcut occupied".into());
            }
            self.keys.insert(key.id());
            Ok(())
        }
        fn unregister(&mut self, key: HotKey) -> Result<(), String> {
            if self.fail_unregister == Some(key.id()) {
                return Err("unregister failed".into());
            }
            self.keys.remove(&key.id());
            Ok(())
        }
    }
    #[test]
    fn partial_registration_failure_restores_old_keys() {
        let a = HotKey::from_str("Ctrl+A").unwrap();
        let b = HotKey::from_str("Ctrl+B").unwrap();
        let c = HotKey::from_str("Ctrl+C").unwrap();
        let mut backend = Registry {
            keys: HashSet::from([a.id()]),
            fail: HashSet::from([c.id()]),
            ..Default::default()
        };
        let mut registered = vec![a];
        assert!(ShortcutTransaction::prepare(&mut backend, &mut registered, &[b, c]).is_err());
        assert_eq!(backend.keys, HashSet::from([a.id()]));
        assert_eq!(registered, vec![a]);
    }
    #[test]
    fn disk_failure_can_roll_back_a_successfully_staged_change() {
        let a = HotKey::from_str("Ctrl+A").unwrap();
        let b = HotKey::from_str("Ctrl+B").unwrap();
        let mut backend = Registry {
            keys: HashSet::from([a.id()]),
            ..Default::default()
        };
        let mut registered = vec![a];
        let transaction =
            ShortcutTransaction::prepare(&mut backend, &mut registered, &[b]).unwrap();
        assert_eq!(backend.keys, HashSet::from([b.id()]));
        assert_eq!(registered, vec![b]);
        transaction.rollback(&mut backend, &mut registered).unwrap();
        assert_eq!(backend.keys, HashSet::from([a.id()]));
        assert_eq!(registered, vec![a]);
    }

    #[test]
    fn failed_rollback_tracks_a_missing_key_so_the_next_save_can_restore_it() {
        let a = HotKey::from_str("Ctrl+A").unwrap();
        let b = HotKey::from_str("Ctrl+B").unwrap();
        let c = HotKey::from_str("Ctrl+C").unwrap();
        let mut backend = Registry {
            keys: HashSet::from([a.id()]),
            fail: HashSet::from([a.id(), c.id()]),
            ..Default::default()
        };
        let mut registered = vec![a];
        let error = ShortcutTransaction::prepare(&mut backend, &mut registered, &[b, c])
            .err()
            .expect("new registration and restoring the old key both fail");
        assert!(error.contains("rollback"));
        assert!(backend.keys.is_empty());
        assert!(
            registered.is_empty(),
            "the missing old key must not be advertised as registered"
        );
        backend.fail.clear();
        ShortcutTransaction::prepare(&mut backend, &mut registered, &[a]).unwrap();
        assert_eq!(backend.keys, HashSet::from([a.id()]));
        assert_eq!(registered, vec![a]);
    }

    #[test]
    fn failed_disk_rollback_tracks_an_extra_key_until_cleanup_succeeds() {
        let a = HotKey::from_str("Ctrl+A").unwrap();
        let b = HotKey::from_str("Ctrl+B").unwrap();
        let mut backend = Registry {
            keys: HashSet::from([a.id()]),
            ..Default::default()
        };
        let mut registered = vec![a];
        let transaction =
            ShortcutTransaction::prepare(&mut backend, &mut registered, &[b]).unwrap();
        backend.fail.insert(a.id());
        backend.fail_unregister = Some(b.id());
        assert!(transaction.rollback(&mut backend, &mut registered).is_err());
        assert_eq!(registered, vec![b]);
        assert_eq!(backend.keys, HashSet::from([b.id()]));

        backend.fail.clear();
        assert!(ShortcutTransaction::prepare(&mut backend, &mut registered, &[a]).is_err());
        assert_eq!(registered, vec![b]);
        assert_eq!(backend.keys, HashSet::from([b.id()]));

        backend.fail_unregister = None;
        ShortcutTransaction::prepare(&mut backend, &mut registered, &[a]).unwrap();
        assert_eq!(registered, vec![a]);
        assert_eq!(backend.keys, HashSet::from([a.id()]));
    }

    #[test]
    fn debounce_preserves_release_and_recovers_a_stale_press() {
        let now = std::time::Instant::now();
        let mut state = ShortcutDebounce::default();
        assert!(state.press(1, now));
        assert!(!state.press(1, now + std::time::Duration::from_secs(1)));
        state.release(1);
        assert!(state.press(1, now + std::time::Duration::from_secs(1)));
        assert!(!state.press(1, now + std::time::Duration::from_secs(2)));
        assert!(state.press(1, now + std::time::Duration::from_secs(4)));
    }

    #[test]
    fn sequence_debounce_accepts_immediate_repeats_only_after_release() {
        let now = std::time::Instant::now();
        let mut state = ShortcutDebounce::default();
        assert!(state.press_sequence(1, now));
        assert!(!state.press_sequence(1, now));
        state.release(1);
        assert!(state.press_sequence(1, now));
        state.release(1);
        assert!(!state.press(1, now));
    }

    #[test]
    fn recording_exit_has_a_quiet_period_without_muting_ordinary_window_closes() {
        let state = ShortcutRecording::default();
        state.set(false);
        assert!(!state.quiet(std::time::Instant::now()));
        state.set(true);
        assert!(state.active());
        state.set(false);
        assert!(!state.active());
        assert!(state.quiet(std::time::Instant::now()));
        assert!(!state.quiet(std::time::Instant::now() + std::time::Duration::from_secs(1)));
    }

    #[test]
    fn recording_sessions_change_on_start_and_target_switch_only() {
        let state = ShortcutRecording::default();
        assert_eq!(state.session(), 0);
        state.set(true);
        assert_eq!(state.session(), 1);
        state.set(true);
        assert_eq!(state.session(), 2);
        state.set(false);
        state.set(false);
        assert_eq!(state.session(), 2);
        state.set(true);
        assert_eq!(state.session(), 3);
    }
}
