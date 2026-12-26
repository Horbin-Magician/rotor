//! Route runtime events to windows and execute shell commands.
use crate::{
    capture, pins,
    shell::{
        ShellState, WindowRole, apply_theme, quit_in_progress, request_quit, show_search,
        show_settings, show_translator,
    },
    system::Command,
};
use gpui_kit::*;
use rotor_common::{Settings, settings::keys};
use rotor_runtime::RuntimeEvent;

pub(crate) fn handle_event(event: RuntimeEvent, cx: &mut App) {
    if let RuntimeEvent::LongCapture { id, event } = event {
        capture::long_capture_event(id, event, cx);
        return;
    }
    if let RuntimeEvent::ScreenRecord { id, event } = event {
        capture::screen_record_event(id, event, cx);
        return;
    }
    if let RuntimeEvent::IndexState(state) = &event {
        match state {
            rotor_runtime::IndexState::Ready => crate::logging::startup_mark("index_ready"),
            rotor_runtime::IndexState::Partial => crate::logging::startup_mark("index_partial"),
            rotor_runtime::IndexState::Error => crate::logging::startup_mark("index_error"),
            _ => {}
        }
    }
    if matches!(&event, RuntimeEvent::Update(snapshot) if snapshot.phase == rotor_runtime::UpdatePhase::HandedOff)
    {
        request_quit(cx);
        return;
    }
    if let RuntimeEvent::ShortcutSyncNeeded { id, config, reason } = &event {
        let state = cx.global_mut::<ShellState>();
        if !std::sync::Arc::ptr_eq(config, &state.config) {
            return;
        }
        log::warn!("Retrying shortcut registration for {}: {reason}", id.0);
        if let Err(error) = state
            .system
            .prepare(*id, config)
            .and_then(|()| state.system.finish(*id, true))
        {
            let message = if config.locale().is_chinese() {
                format!("设置已保存，快捷键未生效。{error}")
            } else {
                format!("Settings saved, but shortcuts could not be applied. {error}")
            };
            crate::publish_warning(message, cx);
        }
        return;
    }
    if let RuntimeEvent::SettingsCoordination(request) = event {
        match request {
            rotor_runtime::SettingsCoordination::Prepare {
                id,
                candidate,
                reply,
            } => {
                let result = cx.global_mut::<ShellState>().system.prepare(id, &candidate);
                let _ = reply.send(result);
            }
            rotor_runtime::SettingsCoordination::Finish {
                id,
                committed,
                reply,
            } => {
                let result = cx.global_mut::<ShellState>().system.finish(id, committed);
                let _ = reply.send(result);
            }
        }
        return;
    }
    if let RuntimeEvent::CapturePreparing { id, monitors } = event {
        capture::prepare_masks(id, monitors, cx);
        return;
    }
    if let RuntimeEvent::CaptureFinished { id, result } = event {
        capture::completed(id, result, cx);
        return;
    }
    if matches!(
        event,
        RuntimeEvent::Pin(_)
            | RuntimeEvent::OcrFinished { .. }
            | RuntimeEvent::SettingsSaved { result: Ok(_), .. }
    ) {
        pins::handle_event(&event, cx);
    }
    if let RuntimeEvent::SelectionFinished { id, result } = event {
        if cx.global::<ShellState>().pending_selection != Some(id) {
            return;
        }
        cx.global_mut::<ShellState>().pending_selection = None;
        match result {
            Ok(selected) => {
                if let Err(error) = show_translator(cx) {
                    log::error!("Translator: {error}");
                    return;
                }
                if let Some((handle, view)) = cx.global::<ShellState>().translator() {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = view.update(cx, |view, cx| {
                            view.translate_text(selected.text, selected.restore_warning, window, cx)
                        });
                    });
                }
            }
            Err(error) => {
                cx.global_mut::<ShellState>().system.warning = Some(error);
                if let Err(error) = show_settings(cx) {
                    log::error!("Selection: {error}");
                }
            }
        }
        return;
    }
    if matches!(
        event,
        RuntimeEvent::Search(_)
            | RuntimeEvent::SearchIcons(_)
            | RuntimeEvent::Chat { .. }
            | RuntimeEvent::ChatFinished { .. }
            | RuntimeEvent::IndexState(_)
            | RuntimeEvent::IndexStatus { .. }
            | RuntimeEvent::FileOpened { .. }
            | RuntimeEvent::SettingsSaved { result: Ok(_), .. }
    ) && let Some((handle, view)) = cx.global::<ShellState>().search()
    {
        let _ = handle.update(cx, |_, window, cx| {
            let _ = view.update(cx, |view, cx| view.handle_event(&event, window, cx));
        });
    }
    if let RuntimeEvent::SettingsSaved {
        result: Ok(config), ..
    } = &event
    {
        let theme_changed = cx.global::<ShellState>().config.theme() != config.theme();
        let language_changed = cx.global::<ShellState>().config.language() != config.language();
        let exclusions_changed = cx
            .global::<ShellState>()
            .config
            .get(keys::SEARCH_EXCLUDED_DIRS)
            != config.get(keys::SEARCH_EXCLUDED_DIRS);
        cx.global_mut::<ShellState>().config = config.clone();
        capture::sync_record_settings(config, cx);
        if exclusions_changed {
            let services = cx.global::<ShellState>().services.clone();
            let rebuild = cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                services.rebuild_search();
            });
            cx.global_mut::<ShellState>().index_rebuild = Some(rebuild);
        }
        if theme_changed {
            apply_theme(config, cx);
            cx.refresh_windows();
        }
        if language_changed || theme_changed {
            let state = cx.global_mut::<ShellState>();
            if let Err(error) = state.system.update_menu(state.commands.clone(), config) {
                log::error!("Tray menu: {error}");
            }
        }
        if language_changed
            && let Some(handle) = cx.global::<ShellState>().window(WindowRole::Settings)
        {
            let _ = handle.update(cx, |_, window, _| {
                window.set_window_title(rotor_ui::settings_title(config))
            });
        }
    }
    if matches!(
        event,
        RuntimeEvent::Translation { .. }
            | RuntimeEvent::TranslationFinished { .. }
            | RuntimeEvent::SettingsSaved { result: Ok(_), .. }
    ) && let Some((handle, view)) = cx.global::<ShellState>().translator()
    {
        let _ = handle.update(cx, |_, window, cx| {
            let _ = view.update(cx, |view, cx| view.handle_event(&event, window, cx));
        });
    }
    if matches!(
        event,
        RuntimeEvent::Update(_)
            | RuntimeEvent::AiProviderTested { .. }
            | RuntimeEvent::Overview { .. }
            | RuntimeEvent::SearchUsageCleared { .. }
            | RuntimeEvent::StartupChanged { .. }
            | RuntimeEvent::SettingsSaved { .. }
            | RuntimeEvent::IndexState(_)
            | RuntimeEvent::IndexStatus { .. }
            | RuntimeEvent::QuickFinished { .. }
    ) && let Some((handle, view)) = cx.global::<ShellState>().settings()
    {
        let _ = handle.update(cx, |_, window, cx| {
            let _ = view.update(cx, |view, cx| view.handle_event(event, window, cx));
        });
    }
}

/// Execute one command from the tray or a hotkey.
pub(crate) fn dispatch_command(command: Command, cx: &mut App) {
    // Keep draining runtime coordination while a save
    // finishes, but don't begin another tool operation.
    if quit_in_progress(cx) && !matches!(command, Command::Quit) {
        return;
    }
    #[cfg(target_os = "macos")]
    if command == Command::RefreshTrayIcon {
        if let Err(error) = cx.global::<ShellState>().system.refresh_tray_icon() {
            log::warn!("Could not refresh tray icon: {error}");
        }
        return;
    }
    let started = match command {
        Command::Shortcut { press, .. } => press.at,
        _ => std::time::Instant::now(),
    };
    if let Command::RecordedShortcut {
        key,
        generation,
        session,
    } = command
    {
        let state = cx.global::<ShellState>();
        if state.system.accept_recording(generation, session)
            && let Some((handle, view)) = state.settings()
        {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.receive_recorded_shortcut(key, window, cx)
                });
            });
        }
        return;
    }
    let command = if let Command::Shortcut { press, generation } = command {
        use rotor_runtime::shortcuts::ShortcutAction;
        let system = &mut cx.global_mut::<ShellState>().system;
        let action = system.resolve(press, generation);
        if let Some(deadline) = system.sequence_deadline() {
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(std::time::Instant::now()))
                    .await;
                cx.update(|cx| {
                    if cx.try_global::<ShellState>().is_some() {
                        cx.global_mut::<ShellState>()
                            .system
                            .expire_sequence(deadline);
                    }
                });
            })
            .detach();
        }
        let action = match action {
            Ok(action) => action,
            Err(error) => {
                log::warn!("Shortcut: {error}");
                crate::publish_warning(error, cx);
                return;
            }
        };
        match action {
            Some(ShortcutAction::Settings) => Command::ShowSettings,
            Some(ShortcutAction::Search) => Command::ShowSearch,
            Some(ShortcutAction::Capture) => Command::Capture,
            Some(ShortcutAction::TranslateSelection) => Command::SelectText,
            Some(ShortcutAction::TranslateInput) => Command::ShowTranslator,
            Some(ShortcutAction::Quick(id)) => {
                if let Err(error) = cx.global::<ShellState>().services.run_quick_action(id) {
                    log::error!("Quick action: {error}");
                }
                return;
            }
            None => return,
        }
    } else {
        command
    };
    if !matches!(command, Command::Capture | Command::Quit)
        && cx
            .global::<ShellState>()
            .capture
            .session
            .generation()
            .is_some()
    {
        let _ = capture::cancel(None, cx);
    }
    if !matches!(command, Command::SelectText) {
        let state = cx.global_mut::<ShellState>();
        state.services.cancel_selection();
        state.pending_selection = None;
    }
    match command {
        Command::ShowSettings => {
            if let Err(error) = show_settings(cx) {
                log::error!("Settings: {error}");
            }
        }
        Command::Quit => request_quit(cx),
        Command::ShowTranslator => {
            if let Err(error) = show_translator(cx) {
                log::error!("Translator: {error}");
            }
        }
        Command::ShowSearch => {
            if let Err(error) = show_search(cx) {
                log::error!("Search: {error}");
            }
        }
        Command::SelectText => {
            let state = cx.global_mut::<ShellState>();
            if state.pending_selection.is_none() {
                match state.services.capture_selection() {
                    Ok(id) => state.pending_selection = Some(id),
                    Err(error) => {
                        state.system.warning = Some(error);
                        let _ = show_settings(cx);
                    }
                }
            }
        }
        Command::Capture => {
            if capture::finish_long_capture(cx) || capture::stop_screen_record(cx) {
                return;
            }
            if let Err(error) = capture::begin(started, cx) {
                capture::report(error, cx);
            }
        }
        #[cfg(target_os = "macos")]
        Command::RefreshTrayIcon => unreachable!(),
        Command::Shortcut { .. } | Command::RecordedShortcut { .. } => {
            unreachable!("shortcut was resolved before dispatch")
        }
    }
}
