use super::*;
use actions::Recording;
use gpui_kit::component::{
    menu::{DropdownMenu, PopupMenuItem},
    switch::Switch,
};
use rotor_common::config::shortcut_enabled;

#[derive(Clone, Copy)]
enum ShortcutChoice {
    Assign(&'static str),
    SetEnabled { key: &'static str, enabled: bool },
}

impl SettingsView {
    pub(super) fn zoom_step_slider(&self, cx: &mut Context<Self>) -> Div {
        appearance::control_row(
            self.t("滚轮缩放步长", "Scroll zoom step"),
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px_2()
                        .child(appearance::interactive(
                            Slider::new(&self.zoom_step).disabled(self.controls_locked()),
                        )),
                )
                .child(
                    div()
                        .w(px(24.))
                        .text_right()
                        .child(self.zoom_step.read(cx).value().to_string()),
                ),
        )
        .when(self.autosave.failed("zoom_delta"), |row| {
            row.child(
                appearance::caption(self.t("未保存", "Not saved"), cx)
                    .text_color(cx.theme().danger),
            )
        })
    }

    pub(super) fn dropdown(
        &self,
        key: &'static str,
        label: (&'static str, &'static str),
        options: &'static [(&'static str, &'static str, &'static str)],
        cx: &mut Context<Self>,
    ) -> Div {
        let current = self.config.get(key).map(String::as_str).unwrap_or("0");
        let current = if key == "translator_engine" && matches!(current, "deepseek" | "custom") {
            "ai"
        } else {
            current
        };
        let selected = options
            .iter()
            .find(|option| option.0 == current)
            .unwrap_or(&options[0]);
        let view = cx.entity().downgrade();
        let items: Vec<_> = options
            .iter()
            .map(|&(value, zh, en)| (value, self.t(zh, en), value == selected.0))
            .collect();
        appearance::control_row(
            self.t(label.0, label.1),
            appearance::control_button(appearance::button(key), cx)
                .h(px(34.))
                .px_3()
                .accessibility_label(self.t(label.0, label.1))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .w_full()
                        .child(
                            if key == "translator_engine"
                                && self.config.get(key).is_some_and(|value| value == "custom")
                            {
                                self.t("自定义（旧配置）", "Custom (legacy configuration)")
                            } else {
                                self.t(selected.1, selected.2)
                            },
                        )
                        .child(Icon::new(IconName::ChevronDown).size(px(14.))),
                )
                .disabled(self.controls_locked())
                .dropdown_menu(move |mut menu, _, _| {
                    for &(value, label, checked) in &items {
                        let view = view.clone();
                        menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                            move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.save(vec![(key.into(), value.into())], cx);
                                });
                            },
                        ));
                    }
                    menu
                }),
        )
        .when(self.autosave.failed(key), |row| {
            row.child(
                appearance::caption(self.t("未保存", "Not saved"), cx)
                    .text_color(cx.theme().danger),
            )
        })
    }

    pub(super) fn shortcut_field(&self, field: &Field, cx: &mut Context<Self>) -> Div {
        let key = field.key;
        let label = self.t(field.label.0, field.label.1);
        let label: SharedString = if shortcut_enabled(&self.config, key) {
            label.into()
        } else {
            format!("{label} · {}", self.t("已停用", "Disabled")).into()
        };
        appearance::control_row(
            label.clone(),
            self.shortcut_control(
                key,
                &label,
                Recording::Setting(key),
                &field.state.read(cx).value(),
                cx,
            ),
        )
        .when(self.autosave.failed(key), |row| {
            row.child(
                appearance::caption(self.t("未保存", "Not saved"), cx)
                    .text_color(cx.theme().danger),
            )
        })
    }

    pub(super) fn shortcut_control(
        &self,
        id: impl Into<ElementId>,
        label: &str,
        target: Recording,
        value: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let local =
            matches!(&target, Recording::Setting(key) if key.starts_with("shortcut_pinwin_"));
        let development = self.development_shortcuts && !local;
        let empty = value.trim().is_empty();
        let recording = self.recording.as_ref() == Some(&target);
        let display = if recording {
            self.recording_label(cx)
        } else if empty {
            self.t("未绑定", "Unassigned").to_owned()
        } else {
            crate::shortcut::effective_label(value, development)
        };
        let mut hint = format!(
            "{display} · {}",
            self.t(
                "点击录制，按 Esc 取消",
                "Click to record. Press Esc to cancel."
            )
        );
        if development && !empty && !recording {
            let configured = crate::shortcut::display_label(value);
            if configured != display {
                hint = format!(
                    "{hint}\n{} {configured}",
                    self.t("开发版自动加 Alt，配置值为", "Development adds Alt to")
                );
            }
        }
        let record_target = target.clone();
        let record = appearance::control_button(appearance::button(id), cx)
            .label(display.clone())
            .accessibility_label(format!("{label} · {display}"))
            .tooltip(hint)
            .disabled(self.controls_locked())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.start_recording(record_target.clone(), window, cx);
            }));
        let menu = self.shortcut_menu(target, label, empty, local, cx);
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w_0().child(record))
            .child(menu)
    }

    fn shortcut_menu(
        &self,
        target: Recording,
        label: &str,
        empty: bool,
        local: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use ShortcutChoice::{Assign, SetEnabled};

        let development = self.development_shortcuts && !local;
        let (menu_id, default, clear) = match &target {
            Recording::Setting(key) => (
                format!("shortcut-options-{key}"),
                rotor_common::config::default_value(key),
                self.t("清除快捷键", "Clear shortcut"),
            ),
            Recording::Action(id) => (
                format!("action-shortcut-options-{id}"),
                None,
                self.t("清除快捷键并停用操作", "Clear shortcut and disable action"),
            ),
        };
        let mut options = vec![(Assign(""), clear.to_owned(), empty)];
        if let Some(default) = default {
            let reset = self.t("恢复默认", "Restore default");
            let name = crate::shortcut::effective_label(default, development);
            options.push((Assign(default), format!("{reset} · {name}"), false));
        }
        if local && default != Some("Escape") {
            options.push((
                Assign("Escape"),
                self.t("绑定 Esc", "Use Esc").to_owned(),
                false,
            ));
        }
        if cfg!(target_os = "windows") && !local {
            let name = crate::shortcut::effective_label("PrintScreen", development);
            options.push((
                Assign("PrintScreen"),
                format!("{} {name}", self.t("绑定", "Use")),
                false,
            ));
        }
        if let Recording::Setting(key) = &target {
            let enabled = shortcut_enabled(&self.config, key);
            let title = if enabled {
                self.t("停用并保留快捷键", "Disable and keep shortcut")
            } else {
                self.t("启用快捷键", "Enable shortcut")
            };
            options.push((
                SetEnabled {
                    key,
                    enabled: !enabled,
                },
                title.to_owned(),
                empty && enabled,
            ));
        }
        let apply = std::rc::Rc::new(cx.listener(
            move |this, choice: &ShortcutChoice, window, cx| {
                if !this.controls_locked() {
                    this.cancel_recording(cx);
                    match *choice {
                        Assign(value) => {
                            this.apply_shortcut(target.clone(), value.to_owned(), window, cx)
                        }
                        SetEnabled { key, enabled } => {
                            this.save(vec![(format!("{key}_enabled"), enabled.to_string())], cx);
                        }
                    }
                }
            },
        ));
        let more = self.t("快捷键选项", "Shortcut options");
        appearance::quiet_button(appearance::button(menu_id.clone()), cx)
            .debug_selector(|| menu_id)
            .compact()
            .w(px(30.))
            .h(px(30.))
            .icon(IconName::Ellipsis)
            .accessibility_label(format!("{label} · {more}"))
            .tooltip(more)
            .disabled(self.controls_locked())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for &(choice, ref title, disabled) in &options {
                    let apply = apply.clone();
                    menu = menu.item(
                        PopupMenuItem::new(title.clone())
                            .disabled(disabled)
                            .on_click(move |_, window, cx| apply(&choice, window, cx)),
                    );
                }
                menu
            })
    }

    pub(super) fn toggle(
        &self,
        key: &'static str,
        label: (&'static str, &'static str),
        cx: &mut Context<Self>,
    ) -> Div {
        appearance::control_row(
            self.t(label.0, label.1),
            div().flex().justify_end().child(appearance::interactive(
                Switch::new(key)
                    .accessibility_label(self.t(label.0, label.1))
                    .checked(self.config.get(key).is_some_and(|value| value == "true"))
                    .disabled(self.controls_locked())
                    .on_click(cx.listener(move |this, enabled: &bool, _, cx| {
                        this.save(vec![(key.into(), enabled.to_string())], cx);
                    })),
            )),
        )
        .when(self.autosave.failed(key), |row| {
            row.child(
                appearance::caption(self.t("未保存", "Not saved"), cx)
                    .text_color(cx.theme().danger),
            )
        })
    }
}
