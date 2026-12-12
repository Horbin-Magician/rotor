use super::{actions::Recording, *};
use crate::shortcut::{ModifierPress, display_label, recorded_key};
use rotor_runtime::shortcuts::{DOUBLE_TAP_WINDOW, SEQUENCE_WINDOW, Shortcut};
use std::time::{Duration, Instant};

/// The shell cancels a pending global sequence and, on Windows, can
/// temporarily receive PrintScreen while recording a global binding.
pub struct SettingsRecordingChanged {
    pub global: bool,
}

impl EventEmitter<SettingsRecordingChanged> for SettingsView {}

#[derive(Default)]
pub(super) struct Recorder {
    modifiers: ModifierPress,
    first: Option<(Shortcut, Instant, bool)>,
    timer: Option<Task<()>>,
}

fn recording_window(key: Shortcut) -> Duration {
    if matches!(key, Shortcut::Tap(_)) {
        DOUBLE_TAP_WINDOW
    } else {
        SEQUENCE_WINDOW
    }
}

impl SettingsView {
    pub fn with_development_shortcuts(mut self, development: bool) -> Self {
        self.development_shortcuts = development;
        self
    }

    pub(super) fn recording_label(&self, _: &App) -> String {
        match self.recorder.first {
            Some((first, ..)) => format!("{} …", display_label(&first.to_string())),
            None => self.t("请按快捷键…", "Press a shortcut…").to_owned(),
        }
    }

    pub(super) fn start_recording(
        &mut self,
        target: Recording,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.controls_locked() {
            return;
        }
        let global =
            !matches!(&target, Recording::Setting(key) if key.starts_with("shortcut_pinwin_"));
        self.recorder = Recorder::default();
        self.recording = Some(target);
        self.services.set_shortcut_recording(true);
        cx.emit(SettingsRecordingChanged { global });
        self.focus.focus(window, cx);
        self.message = self.t(
            "按一组键后稍等，或继续按第二组。修饰键可轻按或双击，Esc 取消。",
            "Press a shortcut and wait, or add a second chord. Tap a modifier once or twice. Esc cancels.",
        ).into();
        cx.notify();
    }

    pub(super) fn cancel_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording.take().is_some() {
            self.recorder = Recorder::default();
            self.services.set_shortcut_recording(false);
            cx.emit(SettingsRecordingChanged { global: false });
            self.saved_feedback();
            cx.notify();
        }
    }

    pub(super) fn record_modifiers(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recording.is_some()
            && let Some(key) = self
                .recorder
                .modifiers
                .changed(event.modifiers, Instant::now())
        {
            self.record_stroke(key, false, window, cx);
        }
    }

    pub(super) fn record_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = &self.recording else {
            return;
        };
        cx.stop_propagation();
        self.recorder.modifiers.interrupt();
        if event.is_held {
            return;
        }
        if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
            self.cancel_recording(cx);
            return;
        }
        let local =
            matches!(target, Recording::Setting(key) if key.starts_with("shortcut_pinwin_"));
        let second = matches!(self.recorder.first, Some((Shortcut::Chord(_), ..)));
        match recorded_key(&event.keystroke, local || second) {
            Ok(Some(key)) => self.record_stroke(Shortcut::Chord(key), false, window, cx),
            Ok(None) => {}
            Err(error) => {
                self.recorder = Recorder::default();
                self.message = self
                    .t(
                        "不支持这个按键。请用 Ctrl、Alt、Cmd/Win 组合键、功能键或 PrintScreen。",
                        error,
                    )
                    .into();
                cx.notify();
            }
        }
    }

    pub fn receive_recorded_shortcut(
        &mut self,
        key: Shortcut,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recorder.modifiers.interrupt();
        self.record_stroke(key, true, window, cx);
    }

    fn record_stroke(
        &mut self,
        key: Shortcut,
        native: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recording.is_none() {
            return;
        }
        let now = Instant::now();
        if let Some((first, at, was_native)) = self.recorder.first {
            if now.duration_since(at) > recording_window(first) {
                self.finish_recording(first, window, cx);
                return;
            }
            // The same registered chord may arrive through both GPUI and
            // the OS shortcut callback. A second physical press is valid.
            if first == key
                && native != was_native
                && now.duration_since(at) < Duration::from_millis(70)
            {
                return;
            }
            let value = match (first, key) {
                (Shortcut::Chord(a), Shortcut::Chord(b)) => Shortcut::Sequence(a, b),
                (Shortcut::Tap(a), Shortcut::Tap(b)) if a == b => Shortcut::DoubleTap(a),
                _ => {
                    self.recorder = Recorder::default();
                    self.message = self
                        .t(
                            "请连按两组组合键，或双击同一修饰键。",
                            "Use two chords or tap the same modifier twice.",
                        )
                        .into();
                    cx.notify();
                    return;
                }
            };
            self.finish_recording(value, window, cx);
            return;
        }
        let wait = recording_window(key);
        self.recorder.first = Some((key, now, native));
        self.recorder.timer = Some(cx.spawn_in(window, async move |view, cx| {
            cx.background_executor().timer(wait).await;
            let _ = view.update_in(cx, |this, window, cx| {
                if this.recorder.first == Some((key, now, native)) {
                    this.finish_recording(key, window, cx);
                }
            });
        }));
        cx.notify();
    }

    fn finish_recording(&mut self, key: Shortcut, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.recording.clone() {
            self.cancel_recording(cx);
            self.apply_shortcut(target, key.to_string(), window, cx);
        }
    }
}

#[cfg(test)]
mod tests;
