mod gestures;
#[cfg(target_os = "windows")]
use crate::tray_menu::NativeTray as TrayIcon;
use async_channel::{Receiver, Sender};
use gestures::{Gestures, Press, needs_observer, permanent, prefix};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use rotor_common::Settings;
use rotor_platform::modifier_taps::Observer;
use rotor_runtime::{
    OperationId,
    shortcuts::{
        self, HotkeyBackend, Shortcut, ShortcutAction, ShortcutBinding, ShortcutDebounce,
        ShortcutTransaction,
    },
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Instant,
};
#[cfg(target_os = "macos")]
use tray_icon::TrayIcon;
use tray_icon::TrayIconBuilder;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    #[cfg(target_os = "macos")]
    RefreshTrayIcon,
    ShowSettings,
    ShowTranslator,
    ShowSearch,
    SelectText,
    Capture,
    Quit,
    Shortcut {
        press: Press,
        generation: u64,
    },
    RecordedShortcut {
        key: Shortcut,
        generation: u64,
        session: u64,
    },
}
const CONTROLS: &[(u8, Command)] = &[
    (1, Command::Quit),
    (2, Command::Capture),
    (4, Command::ShowSearch),
    (8, Command::ShowTranslator),
    (16, Command::SelectText),
    (32, Command::ShowSettings),
    #[cfg(target_os = "macos")]
    (64, Command::RefreshTrayIcon),
];

#[derive(Clone)]
pub struct CommandBus {
    wake: Sender<()>,
    pending: Arc<AtomicU8>,
    shortcuts: Arc<Mutex<VecDeque<Command>>>,
}
impl CommandBus {
    pub fn new() -> (Self, Receiver<()>) {
        let (wake, receiver) = async_channel::bounded(1);
        (
            Self {
                wake,
                pending: Arc::new(AtomicU8::new(0)),
                shortcuts: Arc::new(Mutex::new(VecDeque::new())),
            },
            receiver,
        )
    }
    pub fn request(&self, command: Command) {
        if let Some((bit, _)) = CONTROLS.iter().find(|(_, value)| *value == command) {
            self.pending.fetch_or(*bit, Ordering::Release);
        } else {
            let mut queued = self
                .shortcuts
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if queued.len() == 32 {
                log::warn!("Shortcut dispatch queue is full");
                return;
            }
            queued.push_back(command);
        }
        let _ = self.wake.try_send(());
    }
    pub fn take(&self) -> Option<Command> {
        let pending = self.pending.swap(0, Ordering::AcqRel);
        let mut chosen = None;
        for &(bit, command) in CONTROLS {
            if pending & bit == 0 {
                continue;
            }
            if chosen.is_none() {
                chosen = Some(command);
            } else {
                self.pending.fetch_or(bit, Ordering::Release);
            }
        }
        let mut queued = self
            .shortcuts
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if chosen == Some(Command::Quit) {
            queued.clear();
            self.pending.store(0, Ordering::Release);
            return chosen;
        }
        if chosen.is_none() {
            chosen = queued.pop_front();
        }
        if !queued.is_empty() || self.pending.load(Ordering::Acquire) != 0 {
            let _ = self.wake.try_send(());
        }
        chosen
    }
    pub fn close(&self) {
        self.wake.close();
    }
}
struct NativeBackend {
    manager: GlobalHotKeyManager,
    enabled: bool,
}
impl HotkeyBackend for NativeBackend {
    fn register(&mut self, key: HotKey) -> Result<(), String> {
        if self.enabled {
            self.manager
                .register(key)
                .map_err(|error| format!("{key}: {error}"))?;
        }
        Ok(())
    }
    fn unregister(&mut self, key: HotKey) -> Result<(), String> {
        if self.enabled {
            self.manager
                .unregister(key)
                .map_err(|error| format!("{key}: {error}"))?;
        }
        Ok(())
    }
}
struct ActiveBindings {
    generation: u64,
    bindings: Vec<ShortcutBinding>,
}
impl ActiveBindings {
    fn native_key(&self, id: u32) -> Option<HotKey> {
        use global_hotkey::hotkey::Code;
        self.bindings
            .iter()
            .find_map(|binding| match binding.key {
                Shortcut::Sequence(_, b) if b.id() == id => Some(b),
                key => prefix(key).filter(|k| k.id() == id),
            })
            .or_else(|| {
                [Code::Escape, Code::PrintScreen]
                    .into_iter()
                    .map(|code| HotKey::new(None, code))
                    .find(|key| key.id() == id)
            })
    }
    fn retain_registered(&mut self, registered: &[HotKey]) {
        // Invalidate queued events from before an aborted transaction. If a
        // rollback could not restore a key, do not dispatch its old action.
        self.generation = self.generation.wrapping_add(1);
        self.bindings
            .retain(|binding| prefix(binding.key).is_none_or(|key| registered.contains(&key)));
    }
}
struct Pending {
    id: OperationId,
    transaction: ShortcutTransaction,
    bindings: Vec<ShortcutBinding>,
}
#[cfg(target_os = "macos")]
fn tint_tray_icon(image: &mut image::RgbaImage, dark: bool) {
    let color = if dark { 255 } else { 0 };
    for pixel in image.pixels_mut() {
        pixel.0[..3].fill(color);
    }
}

fn tray_icon() -> Result<tray_icon::Icon, String> {
    let image = image::load_from_memory(include_bytes!("../../../assets/icons/32x32.png"))
        .map_err(|error| error.to_string())?
        .into_rgba8();
    // Template images follow the menu bar background, which can differ from the system theme.
    #[cfg(target_os = "macos")]
    let image = {
        let mut image = image;
        tint_tray_icon(&mut image, rotor_platform::desktop::system_dark());
        image
    };
    let (width, height) = image.dimensions();
    // macOS uses pixels per point for menu bar icons. Windows ignores the scale.
    const MENU_BAR_ICON_SIZE_PT: f64 = 20.0;
    let scale = f64::from(height) / MENU_BAR_ICON_SIZE_PT;
    tray_icon::Icon::from_rgba_with_scale(image.into_raw(), width, height, scale)
        .map_err(|error| error.to_string())
}

pub struct SystemServices {
    #[cfg(target_os = "macos")]
    _appearance: rotor_platform::desktop::AppearanceObserver,
    tray: TrayIcon,
    backend: NativeBackend,
    registered: Vec<HotKey>,
    active: Arc<Mutex<ActiveBindings>>,
    paused: Arc<AtomicBool>,
    pending: Option<Pending>,
    gestures: Gestures,
    observer: Option<Observer>,
    commands: CommandBus,
    recording: Arc<shortcuts::ShortcutRecording>,
    pub development: bool,
    pub warning: Option<String>,
}
impl SystemServices {
    pub fn new(
        commands: CommandBus,
        config: &rotor_common::Config,
        enable_hotkeys: bool,
        development: bool,
        recording: Arc<shortcuts::ShortcutRecording>,
    ) -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        let appearance = {
            let commands = commands.clone();
            rotor_platform::desktop::AppearanceObserver::new(move || {
                commands.request(Command::RefreshTrayIcon)
            })
        };
        let builder = TrayIconBuilder::new()
            .with_tooltip(rotor_common::native_app::PRODUCT_NAME)
            .with_icon(tray_icon()?);
        let tray = builder.build().map_err(|error| error.to_string())?;
        #[cfg(target_os = "windows")]
        let tray = TrayIcon::new(tray);
        let mut backend = NativeBackend {
            manager: GlobalHotKeyManager::new().map_err(|error| error.to_string())?,
            enabled: enable_hotkeys,
        };
        let mut warnings = Vec::new();
        let planned = shortcuts::bindings(config, development).unwrap_or_else(|error| {
            warnings.push(error);
            vec![ShortcutBinding {
                key: "Ctrl+Alt+Shift+G".parse().expect("fixed settings shortcut"),
                action: ShortcutAction::Settings,
            }]
        });
        let mut registered = Vec::new();
        for key in permanent(&planned) {
            match backend.register(key) {
                Ok(()) => registered.push(key),
                Err(error) => warnings.push(error),
            }
        }
        let bindings = planned
            .into_iter()
            .filter(|binding| prefix(binding.key).is_none_or(|key| registered.contains(&key)))
            .collect();
        let active = Arc::new(Mutex::new(ActiveBindings {
            generation: 1,
            bindings,
        }));
        let paused = Arc::new(AtomicBool::new(false));
        let callback_active = active.clone();
        let callback_paused = paused.clone();
        let debounce = Mutex::new(ShortcutDebounce::default());
        let dispatch = commands.clone();
        let callback_recording = recording.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            let pressed_at = Instant::now();
            let mut debounce = debounce.lock().unwrap_or_else(|error| error.into_inner());
            if event.state == HotKeyState::Released {
                debounce.release(event.id);
                return;
            }
            if callback_paused.load(Ordering::Acquire) {
                return;
            }
            let active = callback_active
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let recording_now = callback_recording.active();
            let Some(key) = active.native_key(event.id) else {
                return;
            };
            if !recording_now {
                if callback_recording.quiet(pressed_at) {
                    return;
                }
                // Temporary suffixes are removed on press and can miss their
                // native release. Only debounce permanent registrations.
                let permanent = active.bindings.iter().find(|b| prefix(b.key) == Some(key));
                let accepted = match permanent.map(|b| b.key) {
                    Some(Shortcut::Sequence(..)) => debounce.press_sequence(event.id, pressed_at),
                    Some(_) => debounce.press(event.id, pressed_at),
                    None => true,
                };
                if !accepted {
                    return;
                }
            }
            dispatch.request(if recording_now {
                Command::RecordedShortcut {
                    key: Shortcut::Chord(key),
                    generation: active.generation,
                    session: callback_recording.session(),
                }
            } else {
                Command::Shortcut {
                    press: Press::new(Shortcut::Chord(key), pressed_at, true),
                    generation: active.generation,
                }
            });
        }));
        let mut system = Self {
            #[cfg(target_os = "macos")]
            _appearance: appearance,
            tray,
            backend,
            registered,
            active,
            paused,
            pending: None,
            gestures: Gestures::default(),
            observer: None,
            recording,
            commands: commands.clone(),
            development,
            warning: None,
        };
        if let Err(error) = system.sync_observer() {
            warnings.push(error);
        }
        system.warning = (!warnings.is_empty()).then(|| warnings.join("\n"));
        system.update_menu(commands, config)?;
        Ok(system)
    }
    fn ensure_observer(&mut self) -> Result<(), String> {
        if self.backend.enabled && self.observer.is_none() {
            self.observer = Some(gestures::observe(
                self.active.clone(),
                self.paused.clone(),
                self.recording.clone(),
                self.commands.clone(),
            )?);
        }
        Ok(())
    }
    fn sync_observer(&mut self) -> Result<(), String> {
        let required = needs_observer(
            &self
                .active
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .bindings,
        );
        if required {
            self.ensure_observer()
        } else {
            // Drop joins the observer thread. Never hold the active lock here.
            self.observer = None;
            Ok(())
        }
    }

    pub fn recording_changed(&mut self, global: bool) {
        if let Err(error) =
            self.gestures
                .recording_changed(global, &mut self.backend, &self.registered)
        {
            log::warn!("Shortcut recording: {error}");
        }
    }
    pub fn accept_recording(&self, generation: u64, session: u64) -> bool {
        !self.paused.load(Ordering::Acquire)
            && self.recording.active()
            && self.recording.session() == session
            && self
                .active
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .generation
                == generation
    }

    pub fn sequence_deadline(&self) -> Option<Instant> {
        self.gestures.deadline
    }
    pub fn expire_sequence(&mut self, deadline: Instant) {
        if self.gestures.deadline == Some(deadline)
            && let Err(error) = self.gestures.cancel(&mut self.backend)
        {
            log::warn!("Release shortcut: {error}");
            self.warning = Some(error);
        }
    }

    pub fn resolve(
        &mut self,
        press: Press,
        generation: u64,
    ) -> Result<Option<ShortcutAction>, String> {
        if self.paused.load(Ordering::Acquire)
            || self.recording.active()
            || self.recording.quiet(Instant::now())
        {
            return Ok(None);
        }
        let active = self
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if active.generation != generation {
            return Ok(None);
        }
        self.gestures
            .press(press, &active.bindings, &mut self.backend, &self.registered)
    }
    pub fn prepare(
        &mut self,
        id: OperationId,
        config: &rotor_common::Config,
    ) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("Another shortcut transaction is active".into());
        }
        let bindings = shortcuts::bindings(config, self.development)?;
        self.gestures.cancel(&mut self.backend)?;
        if needs_observer(&bindings) {
            self.ensure_observer()?;
        }
        let desired = permanent(&bindings);
        self.paused.store(true, Ordering::Release);
        match ShortcutTransaction::prepare(&mut self.backend, &mut self.registered, &desired) {
            Ok(transaction) => {
                self.pending = Some(Pending {
                    id,
                    transaction,
                    bindings,
                });
                Ok(())
            }
            Err(error) => {
                self.reconcile_active_bindings();
                let _ = self.sync_observer();
                self.paused.store(false, Ordering::Release);
                self.warning = Some(error.clone());
                Err(error)
            }
        }
    }
    pub fn finish(&mut self, id: OperationId, committed: bool) -> Result<(), String> {
        if self.pending.as_ref().is_none_or(|pending| pending.id != id) {
            return Err("Shortcut transaction no longer exists".into());
        }
        let pending = self.pending.take().unwrap();
        let result = if committed {
            let mut active = self
                .active
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            active.generation = active.generation.wrapping_add(1);
            active.bindings = pending.bindings;
            Ok(())
        } else {
            let result = pending
                .transaction
                .rollback(&mut self.backend, &mut self.registered);
            self.reconcile_active_bindings();
            result
        };
        let result = result.and(self.sync_observer());
        self.paused.store(false, Ordering::Release);
        if let Err(error) = &result {
            self.warning = Some(error.clone());
        }
        result
    }
    fn reconcile_active_bindings(&mut self) {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        active.retain_registered(&self.registered);
    }
    #[cfg(target_os = "macos")]
    pub fn refresh_tray_icon(&self) -> Result<(), String> {
        self.tray
            .set_icon(Some(tray_icon()?))
            .map_err(|error| error.to_string())
    }

    pub fn update_menu(
        &mut self,
        commands: CommandBus,
        config: &rotor_common::Config,
    ) -> Result<(), String> {
        let menu = Menu::new();
        let chinese = config.locale().is_chinese();
        let items: Vec<_> = [
            ("设置", "Settings", Command::ShowSettings),
            ("退出", "Quit", Command::Quit),
        ]
        .into_iter()
        .map(|(zh, en, command)| {
            (
                MenuItem::new(if chinese { zh } else { en }, true, None),
                command,
            )
        })
        .collect();
        for (item, _) in &items {
            menu.append(item).map_err(|error| error.to_string())?;
        }
        let actions: Vec<_> = items
            .iter()
            .map(|(item, command)| (item.id().clone(), *command))
            .collect();
        #[cfg(target_os = "windows")]
        self.tray.set_menu(menu, config)?;
        #[cfg(target_os = "macos")]
        self.tray.set_menu(Some(Box::new(menu)));
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some((_, command)) = actions.iter().find(|(id, _)| *id == event.id) {
                commands.request(*command);
            }
        })));
        Ok(())
    }
    pub fn stop_events(&mut self) {
        self.paused.store(true, Ordering::Release);
        self.observer = None;
        let _ = self.gestures.cancel(&mut self.backend);
        for key in self.registered.drain(..) {
            let _ = self.backend.unregister(key);
        }
        self.pending = None;
        GlobalHotKeyEvent::set_event_handler(None::<fn(GlobalHotKeyEvent)>);
        MenuEvent::set_event_handler(None);
    }
}
impl Drop for SystemServices {
    fn drop(&mut self) {
        self.stop_events();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rollback_invalidates_old_events_and_keeps_only_registered_old_actions() {
        let retained: HotKey = "Ctrl+A".parse().unwrap();
        let missing: HotKey = "Ctrl+B".parse().unwrap();
        let leftover: HotKey = "Ctrl+C".parse().unwrap();
        let mut active = ActiveBindings {
            generation: 7,
            bindings: vec![
                ShortcutBinding {
                    key: Shortcut::Chord(retained),
                    action: ShortcutAction::Search,
                },
                ShortcutBinding {
                    key: Shortcut::Chord(missing),
                    action: ShortcutAction::Capture,
                },
            ],
        };
        active.retain_registered(&[retained, leftover]);
        assert_eq!(active.generation, 8);
        assert_eq!(active.bindings.len(), 1);
        assert_eq!(active.bindings[0].key, Shortcut::Chord(retained));
        assert_eq!(active.bindings[0].action, ShortcutAction::Search);
    }
    #[test]
    fn exit_is_not_lost_when_activation_wakeups_are_coalesced() {
        let (bus, receiver) = CommandBus::new();
        for _ in 0..100 {
            bus.request(Command::ShowSettings);
        }
        bus.request(Command::Shortcut {
            press: Press::new("Ctrl+1".parse().unwrap(), Instant::now(), true),
            generation: 1,
        });
        bus.request(Command::Quit);
        assert_eq!(receiver.len(), 1);
        assert_eq!(bus.take(), Some(Command::Quit));
        assert!(bus.take().is_none());
    }
    #[test]
    fn distinct_window_requests_survive_a_single_wakeup() {
        let (bus, receiver) = CommandBus::new();
        bus.request(Command::ShowSettings);
        bus.request(Command::ShowTranslator);
        receiver.try_recv().unwrap();
        assert_eq!(bus.take(), Some(Command::ShowTranslator));
        receiver.try_recv().unwrap();
        assert_eq!(bus.take(), Some(Command::ShowSettings));
    }
    #[test]
    fn shortcut_payloads_keep_generation_and_order() {
        let (bus, _) = CommandBus::new();
        let first = Command::Shortcut {
            press: Press::new("Ctrl+4".parse().unwrap(), Instant::now(), true),
            generation: 7,
        };
        let second = Command::Shortcut {
            press: Press::new("Ctrl+5".parse().unwrap(), Instant::now(), true),
            generation: 8,
        };
        bus.request(first);
        bus.request(second);
        assert_eq!(bus.take(), Some(first));
        assert_eq!(bus.take(), Some(second));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn tray_icon_follows_system_theme_and_preserves_alpha() {
        let mut image = image::RgbaImage::from_raw(2, 1, vec![4, 5, 6, 0, 9, 8, 7, 127]).unwrap();
        for (dark, color) in [(false, 0), (true, 255), (false, 0)] {
            tint_tray_icon(&mut image, dark);
            for (pixel, alpha) in image.pixels().zip([0, 127]) {
                assert_eq!(pixel.0, [color, color, color, alpha]);
            }
        }
    }
}
