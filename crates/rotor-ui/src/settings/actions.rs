use super::action_change::{ActionChange, plan_action_change};
use super::*;
#[cfg(test)]
use crate::shortcut::recorded_key;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonCustomVariant;
use rotor_runtime::QuickAction;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_ACTION: AtomicU64 = AtomicU64::new(1);

fn action_icon_button(button: Button, danger: bool, cx: &App) -> Button {
    let colors = appearance::palette(cx);
    button
        .compact()
        .w(px(32.))
        .h(px(32.))
        .rounded(px(16.))
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(if danger {
                    cx.theme().danger
                } else {
                    colors.secondary
                })
                .hover(colors.foreground.opacity(0.08))
                .active(colors.foreground.opacity(0.12)),
        )
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Recording {
    Setting(&'static str),
    Action(String),
}
impl Recording {
    pub(super) fn is_pin(&self) -> bool {
        matches!(self, Self::Setting(key) if shortcuts::is_pin(key))
    }
}

pub(super) struct ActionFields {
    extra: rotor_runtime::quick::ActionExtensions,
    id: String,
    name: Entity<InputState>,
    shortcut: String,
    command: Entity<TextareaState>,
    enabled: bool,
    _input_events: Vec<Subscription>,
}
impl ActionFields {
    pub(super) fn new(
        action: QuickAction,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(action.name));
        let command = cx.new(|cx| TextareaState::new(window, cx).default_value(action.command));
        let input_events = vec![
            cx.subscribe_in(&name, window, |this, _, event, window, cx| {
                if matches!(event, gpui_kit::component::input::InputEvent::Change) {
                    this.schedule_action_save(window, cx);
                }
            }),
            cx.subscribe_in(&command, window, |this, _, event, window, cx| {
                if matches!(event, gpui_kit::component::input::InputEvent::Change) {
                    this.schedule_action_save(window, cx);
                }
            }),
        ];
        Self {
            extra: action.extra,
            id: action.id,
            name,
            shortcut: action.shortcut,
            command,
            enabled: action.enabled,
            _input_events: input_events,
        }
    }
    fn value(&self, cx: &App) -> QuickAction {
        QuickAction {
            extra: self.extra.clone(),
            id: self.id.clone(),
            name: self.name.read(cx).value().to_string(),
            shortcut: self.shortcut.clone(),
            command: self.command.read(cx).value().to_string(),
            enabled: self.enabled,
        }
    }
}
impl SettingsView {
    pub(super) fn action_has_marked_text(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.actions.iter().any(|action| {
            action.name.update(cx, |input, cx| {
                input.marked_text_range(window, cx).is_some()
            }) || action.command.update(cx, |input, cx| {
                input.marked_text_range(window, cx).is_some()
            })
        })
    }
    pub(super) fn sync_saved_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Ok(actions) = self.services.quick_actions() {
            if self
                .actions
                .iter()
                .map(|action| &action.id)
                .eq(actions.iter().map(|action| &action.id))
            {
                for (field, saved) in self.actions.iter_mut().zip(actions) {
                    field.enabled = saved.enabled;
                }
                return;
            }
            self.actions = actions
                .into_iter()
                .map(|action| ActionFields::new(action, window, cx))
                .collect();
            self.editing_action = None;
        }
    }
    fn schedule_action_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing.is_pending() {
            return;
        }
        self.action_save = Some(cx.spawn_in(window, async move |view, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(350))
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                // Closing drains this draft after the in-flight receipt arrives.
                if this.closing.is_pending() {
                    return;
                }
                this.action_save = None;
                if this.pending.is_some() || this.action_has_marked_text(window, cx) {
                    this.schedule_action_save(window, cx);
                } else {
                    this.flush_actions(window, cx);
                }
            });
        }));
        cx.notify();
    }
    pub(super) fn flush_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() || self.action_has_marked_text(window, cx) {
            self.schedule_action_save(window, cx);
            return;
        }
        self.action_save = None;
        let actions = self
            .actions
            .iter()
            .map(|action| action.value(cx))
            .collect::<Vec<_>>();
        self.submit_actions(actions, cx);
    }
    fn submit_actions(&mut self, actions: Vec<QuickAction>, cx: &mut Context<Self>) {
        if self.controls_locked() {
            return;
        }
        match self.services.save_quick_actions_if_changed(actions) {
            Ok(None) => self.manual_failed = false,
            Ok(Some(id)) => {
                self.manual_failed = false;
                self.pending = Some((id, SaveKind::QuickActions));
                self.message.clear();
            }
            Err(error) => {
                self.manual_failed = true;
                self.message = error;
            }
        }
        cx.notify();
    }
    fn change_action(&mut self, change: ActionChange, window: &mut Window, cx: &mut Context<Self>) {
        if self.controls_locked() {
            return;
        }
        let saved = match self.services.quick_actions() {
            Ok(saved) => saved,
            Err(error) => {
                self.show_message(error, cx);
                return;
            }
        };
        let drafts = self
            .actions
            .iter()
            .map(|action| action.value(cx))
            .collect::<Vec<_>>();
        let Some(plan) = plan_action_change(drafts, &saved, self.editing_action.is_some(), &change)
        else {
            return;
        };
        if plan.save_immediately {
            // Keep the current rows until the existing registration/disk
            // transaction succeeds; a failed delete therefore leaves its row.
            self.submit_actions(plan.actions, cx);
        } else {
            let enabled = plan
                .actions
                .iter()
                .map(|action| (action.id.as_str(), action.enabled))
                .collect::<std::collections::HashMap<_, _>>();
            self.actions.retain_mut(|action| {
                if let Some(value) = enabled.get(action.id.as_str()) {
                    action.enabled = *value;
                    true
                } else {
                    false
                }
            });
            if self
                .editing_action
                .as_ref()
                .is_some_and(|id| !self.actions.iter().any(|action| &action.id == id))
            {
                self.editing_action = None;
            }
            self.flush_actions(window, cx);
            cx.notify();
        }
    }
    fn collapse_action_edit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.controls_locked() || self.editing_action.as_deref() != Some(id) {
            return;
        }
        self.editing_action = None;
        self.cancel_recording(cx);
        self.flush_actions(window, cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn add_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        self.actions.push(ActionFields::new(
            QuickAction {
                extra: Default::default(),
                id: format!(
                    "action-{stamp}-{}",
                    NEXT_ACTION.fetch_add(1, Ordering::Relaxed)
                ),
                name: self.t("新快捷操作", "New quick action").into(),
                shortcut: String::new(),
                command: String::new(),
                enabled: false,
            },
            window,
            cx,
        ));
        self.editing_action = self.actions.last().map(|action| action.id.clone());
        self.flush_actions(window, cx);
        cx.notify();
    }
    pub(super) fn action_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let disabled = self.controls_locked();
        let saved = self.services.quick_actions().unwrap_or_default();
        let header = self.action_header(disabled, cx);
        let mut page = div().flex().flex_col().min_w_0().gap(px(6.)).child(header);
        for (index, action) in self.actions.iter().enumerate() {
            let card = self.action_card(index, action, &saved, disabled, cx);
            page = page.child(card);
        }
        page
    }

    fn action_header(&self, disabled: bool, cx: &mut Context<Self>) -> Div {
        let enabled = self.actions.iter().filter(|action| action.enabled).count();
        let title = div()
            .text_size(px(14.))
            .font_weight(FontWeight::BOLD)
            .child(self.t("快捷操作", "Quick actions"));
        let count = appearance::caption(format!("{enabled}/{}", self.actions.len()), cx);
        let colors = appearance::palette(cx);
        let add_icon = div()
            .id("add-action-icon")
            .flex()
            .items_center()
            .when(!disabled, |icon| {
                icon.group_hover("add-action-button", |style| style.text_color(colors.accent))
            })
            .child(Icon::new(IconName::CirclePlus).size(px(18.)));
        let add = appearance::button("add-action")
            .group("add-action-button")
            .custom(ButtonCustomVariant::new(cx).foreground(colors.secondary))
            .compact()
            .child(add_icon)
            .accessibility_label(self.t("添加操作", "Add action"))
            .tooltip(self.t("添加操作", "Add action"))
            .disabled(disabled)
            .on_click(cx.listener(|this, _, window, cx| this.add_action(window, cx)));
        div()
            .flex()
            .items_center()
            .gap_2()
            .pb(px(4.))
            .border_b_1()
            .border_color(appearance::palette(cx).border)
            .child(title)
            .child(count)
            .child(div().flex_1())
            .child(add)
    }
    // Separate builder frames keep expanded editors within the Windows main stack.
    fn action_card(
        &self,
        index: usize,
        action: &ActionFields,
        saved: &[QuickAction],
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let editing = self.editing_action.as_ref() == Some(&action.id);
        let controls = self.action_controls(index, action, saved, disabled, cx);
        let toggle_id = action.id.clone();
        let description = self.action_description(action, cx);
        let toggle = gpui_kit::component::switch::Switch::new(("toggle-action", index))
            .checked(action.enabled)
            .accessibility_label(self.t("启用操作", "Enable action"))
            .disabled(disabled)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.change_action(ActionChange::Toggle(toggle_id.clone()), window, cx);
            }));
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .min_h(px(38.))
            .child(appearance::interactive(toggle))
            .child(description)
            .child(controls);
        let mut card = appearance::card(cx)
            .border_0()
            .px(px(10.))
            .py(px(8.))
            .child(row);
        if editing {
            let fields = self.action_fields(index, action, cx);
            card = card.child(fields);
        }
        card
    }

    fn action_description(&self, action: &ActionFields, cx: &App) -> Div {
        let colors = appearance::palette(cx);
        let shortcut =
            crate::shortcut::effective_label(&action.shortcut, self.development_shortcuts);
        let name = div()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::BOLD)
            .child(action.name.read(cx).value());
        let mut title = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(name);
        if !shortcut.is_empty() {
            let badge = div()
                .max_w_full()
                .truncate()
                .px(px(6.))
                .py(px(2.))
                .rounded_sm()
                .text_size(px(12.))
                .text_color(colors.accent)
                .bg(colors.accent.opacity(0.12))
                .child(shortcut);
            title = title.child(badge);
        }
        let command = appearance::caption(action.command.read(cx).value(), cx).truncate();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(title)
            .child(command)
    }

    fn action_controls(
        &self,
        index: usize,
        action: &ActionFields,
        saved: &[QuickAction],
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = action.id.clone();
        let editing = self.editing_action.as_ref() == Some(&id);
        let edit_id = id.clone();
        let delete_id = id.clone();
        let normalized = rotor_runtime::quick::normalize_actions(vec![action.value(cx)])
            .ok()
            .and_then(|mut actions| actions.pop());
        let runnable = normalized
            .as_ref()
            .is_some_and(|draft| draft.enabled && saved.iter().any(|saved| saved == draft));
        let run = action_icon_button(appearance::button(("run-action", index)), false, cx)
            .icon(IconName::Play)
            .accessibility_label(self.t("运行已保存操作", "Run saved action"))
            .tooltip(self.t("运行已保存操作", "Run saved action"))
            .disabled(disabled || !runnable || self.pending_run.is_some())
            .on_click(cx.listener(move |this, _, _, cx| {
                match this.services.run_quick_action(id.clone()) {
                    Ok(id) => this.pending_run = Some(id),
                    Err(error) => this.message = error,
                }
                cx.notify();
            }));
        let edit = action_icon_button(appearance::button(("edit-action", index)), false, cx)
            .when(editing, |button| button.icon(IconName::Close))
            .when(!editing, |button| {
                button.child(Icon::new(IconName::Pencil).size(px(16.)))
            })
            .accessibility_label(if editing {
                self.t("收起编辑", "Collapse editor")
            } else {
                self.t("编辑操作", "Edit action")
            })
            .tooltip(if editing {
                self.t("收起编辑", "Collapse editor")
            } else {
                self.t("编辑操作", "Edit action")
            })
            .disabled(disabled)
            .on_click(cx.listener(move |this, _, window, cx| {
                if editing {
                    this.collapse_action_edit(&edit_id, window, cx);
                } else {
                    this.editing_action = Some(edit_id.clone());
                    cx.notify();
                }
            }));
        let delete = action_icon_button(appearance::button(("remove-action", index)), true, cx)
            .child(Icon::new(IconName::Trash).size(px(16.)))
            .accessibility_label(self.t("删除操作", "Delete action"))
            .tooltip(self.t("删除操作", "Delete action"))
            .disabled(disabled)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.change_action(ActionChange::Delete(delete_id.clone()), window, cx);
            }));
        div()
            .flex()
            .flex_shrink_0()
            .gap_2()
            .items_center()
            .child(run)
            .child(edit)
            .child(delete)
    }

    fn action_fields(&self, index: usize, action: &ActionFields, cx: &mut Context<Self>) -> Div {
        let name = appearance::control_row(
            self.t("名称", "Name"),
            appearance::interactive(
                Input::new(&action.name)
                    .text_size(px(13.))
                    .aria_label(self.t("名称", "Name"))
                    .disabled(self.controls_locked()),
            ),
        );
        let shortcut = self.action_shortcut(index, action, cx);
        let command = appearance::control_row(
            self.t("命令", "Command"),
            appearance::interactive(
                Textarea::new(&action.command)
                    .text_size(px(13.))
                    .h(px(72.))
                    .disabled(self.controls_locked()),
            ),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(name)
            .child(shortcut)
            .child(command)
    }

    fn action_shortcut(&self, index: usize, action: &ActionFields, cx: &mut Context<Self>) -> Div {
        let label = self.t("快捷键", "Shortcut");
        appearance::control_row(
            label,
            self.shortcut_control(
                ("record-action", index),
                label,
                Recording::Action(action.id.clone()),
                &action.shortcut,
                cx,
            ),
        )
    }

    pub(super) fn apply_shortcut(
        &mut self,
        target: Recording,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing.is_pending() {
            return;
        }
        match target {
            Recording::Setting(key) => self.submit_field(key, value, false, true, cx),
            Recording::Action(id) => {
                let Some(action) = self.actions.iter_mut().find(|action| action.id == id) else {
                    return;
                };
                // An enabled action requires a shortcut. Submit both edits together.
                if value.is_empty() {
                    action.enabled = false;
                }
                action.shortcut = value;
                self.flush_actions(window, cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{RuntimeEvent, SettingsView, recorded_key};
    use gpui::{Entity, VisualTestContext};
    use gpui_kit::Keystroke;
    use std::time::{Duration, Instant};

    fn receive_save(
        view: &Entity<SettingsView>,
        cx: &mut VisualTestContext,
        mut next: impl FnMut() -> Option<RuntimeEvent>,
    ) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(Instant::now() < deadline, "settings receipt timed out");
            if let Some(event) = next() {
                let saved = matches!(&event, RuntimeEvent::SettingsSaved { .. });
                cx.update(|window, cx| {
                    view.update(cx, |view, cx| view.handle_event(event, window, cx))
                });
                if saved {
                    break;
                }
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    fn action_edits_autosave_without_replacing_the_editor() {
        use super::*;
        use gpui::AppContext;
        use gpui_kit::component::Root;
        let (_profile, services, events) = crate::test_services(&[]);
        let mut app = gpui::TestAppContext::single();
        app.update(gpui_kit::component::init);
        let mut view = None;
        let (_, cx) = app.add_window_view(|window, cx| {
            let settings = cx.new(|cx| {
                SettingsView::new(services.settings_snapshot(), services.clone(), window, cx)
            });
            view = Some(settings.clone());
            Root::new(settings, window, cx)
        });
        let view = view.unwrap();
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.add_action(window, cx);
                assert!(view.pending.is_some());
            })
        });
        receive_save(&view, cx, || events.try_recv().ok());
        let (id, name) = view.read_with(cx, |view, _| {
            let action = view.actions.last().unwrap();
            assert_eq!(view.editing_action.as_ref(), Some(&action.id));
            (action.id.clone(), action.name.clone())
        });
        cx.update(|window, cx| {
            name.update(cx, |name, cx| {
                name.set_value("Synthetic action", window, cx);
                cx.emit(InputEvent::Change);
            })
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        receive_save(&view, cx, || events.try_recv().ok());
        assert!(
            services
                .quick_actions()
                .unwrap()
                .iter()
                .any(|action| action.id == id && action.name == "Synthetic action")
        );
        view.read_with(cx, |view, _| {
            assert_eq!(view.editing_action.as_ref(), Some(&id));
            assert_eq!(view.actions.last().unwrap().name, name);
        });
        services.shutdown();
    }

    #[gpui::test]
    fn failed_shortcut_preserves_the_draft_and_retries_after_the_conflict_is_removed(
        app: &mut gpui::TestAppContext,
    ) {
        use super::*;
        use gpui::AppContext;
        use gpui_kit::component::Root;
        let save = "shortcut_pinwin_save";
        let copy = "shortcut_pinwin_copy";
        let (profile, services, events) = crate::test_services(&[(save, "S"), (copy, "Enter")]);
        app.update(gpui_kit::component::init);
        let mut view = None;
        let (_, cx) = app.add_window_view(|window, cx| {
            let settings = cx.new(|cx| {
                SettingsView::new(services.settings_snapshot(), services.clone(), window, cx)
            });
            view = Some(settings.clone());
            Root::new(settings, window, cx)
        });
        let view = view.unwrap();
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.apply_shortcut(Recording::Setting(save), "Enter".into(), window, cx);
            })
        });
        receive_save(&view, cx, || events.try_recv().ok());
        let stored = || {
            rotor_common::ConfigService::load_from(profile.path())
                .unwrap()
                .snapshot()
        };
        assert_eq!(services.settings_snapshot()[save], "S");
        assert_eq!(stored()[save], "S");
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                assert!(view.autosave.failed(save));
                assert_eq!(view.autosave.value(save), "Enter");
                view.apply_shortcut(Recording::Setting(copy), "F9".into(), window, cx);
            })
        });
        receive_save(&view, cx, || events.try_recv().ok());
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.observe_all_fields(true, window, cx))
        });
        receive_save(&view, cx, || events.try_recv().ok());
        view.read_with(cx, |view, _| {
            assert!(!view.autosave.has_failures());
            assert_eq!(view.config[save], "Enter");
            assert_eq!(view.config[copy], "F9");
            assert_eq!(stored()[save], "Enter");
            assert!(Arc::ptr_eq(&view.config, &services.settings_snapshot()));
        });
        services.shutdown();
    }

    #[gpui::test]
    fn disabled_shortcuts_keep_their_binding_and_can_be_edited_before_enabling(
        app: &mut gpui::TestAppContext,
    ) {
        use super::*;
        use gpui::AppContext;
        use gpui_kit::component::Root;
        use rotor_common::{ConfigService, config::shortcut_enabled};

        let key = "shortcut_pinwin_close";
        let (profile, services, events) = crate::test_services(&[(key, "F9")]);
        app.update(gpui_kit::component::init);
        let mut view = None;
        let (_, cx) = app.add_window_view(|window, cx| {
            let settings = cx.new(|cx| {
                let mut settings =
                    SettingsView::new(services.settings_snapshot(), services.clone(), window, cx);
                settings.section = Section::Pin;
                settings
            });
            view = Some(settings.clone());
            Root::new(settings, window, cx)
        });
        let view = view.unwrap();
        // The last item toggles activation. Restore and clear only change the binding.
        for (keys, enabled, binding) in [
            ("up enter", false, "F9"),
            ("down down enter", false, "Escape"),
            ("up enter", true, "Escape"),
            ("up enter", false, "Escape"),
            ("down enter", false, ""),
            ("up enter", true, ""),
            // Empty and enabled: keyboard navigation skips Disable and reaches Restore.
            ("up enter", true, "Escape"),
        ] {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let button = cx
                .debug_bounds("shortcut-options-shortcut_pinwin_close")
                .unwrap();
            cx.simulate_click(button.center(), Default::default());
            cx.simulate_keystrokes(keys);
            receive_save(&view, cx, || events.try_recv().ok());
            let saved = ConfigService::load_from(profile.path()).unwrap().snapshot();
            assert_eq!(shortcut_enabled(&saved, key), enabled);
            assert_eq!(saved[key], binding);
        }
        services.shutdown();
    }

    #[test]
    fn shortcut_changes_persist_and_clearing_an_action_also_disables_it() {
        use super::*;
        use gpui::AppContext;
        use gpui_kit::component::Root;
        use rotor_common::ConfigService;

        let key = "shortcut_pinwin_close";
        let (profile, services, _events) = crate::test_services(&[(key, "F9")]);
        let mut actions = services.quick_actions().unwrap();
        assert!(actions[0].enabled);
        let mut app = gpui::TestAppContext::single();
        app.update(gpui_kit::component::init);
        let mut view = None;
        let (_, cx) = app.add_window_view(|window, cx| {
            let settings = cx.new(|cx| {
                SettingsView::new(services.settings_snapshot(), services.clone(), window, cx)
            });
            view = Some(settings.clone());
            Root::new(settings, window, cx)
        });
        let view = view.unwrap();
        for (section, button, keys) in [
            (
                Section::Pin,
                "shortcut-options-shortcut_pinwin_close",
                "down down enter",
            ),
            (
                Section::General,
                "shortcut-options-shortcut_search",
                "down enter",
            ),
            (
                Section::Quick,
                "action-shortcut-options-terminal",
                "down enter",
            ),
        ] {
            view.update(cx, |view, cx| {
                view.section = section;
                view.editing_action = Some(actions[0].id.clone());
                cx.notify();
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let button = cx.debug_bounds(button).expect(button);
            cx.simulate_click(button.center(), Default::default());
            cx.simulate_keystrokes(keys);
        }
        view.read_with(cx, |view, _| {
            assert!(view.pending.is_some());
            assert!(!view.manual_failed);
        });
        assert!(services.finish_shutdown().settings_drained);
        let saved = ConfigService::load_from(profile.path()).unwrap().snapshot();
        assert_eq!(saved["shortcut_pinwin_close"], "Escape");
        assert_eq!(saved["shortcut_search"], "");
        actions[0].enabled = false;
        actions[0].shortcut.clear();
        assert_eq!(
            rotor_runtime::quick::actions_from_config(&saved).unwrap(),
            actions
        );
    }

    #[test]
    fn recording_distinguishes_local_keys_from_global_chords() {
        assert!(recorded_key(&Keystroke::parse("s").unwrap(), false).is_err());
        assert!(
            recorded_key(&Keystroke::parse("s").unwrap(), true)
                .unwrap()
                .is_some()
        );
        assert!(
            recorded_key(&Keystroke::parse("ctrl-shift-s").unwrap(), false)
                .unwrap()
                .is_some()
        );
        assert!(
            recorded_key(&Keystroke::parse("escape").unwrap(), true)
                .unwrap()
                .is_some()
        );
    }
}
