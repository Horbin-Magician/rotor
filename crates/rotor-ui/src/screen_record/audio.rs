use super::*;
use crate::visual::{segment, segments};

pub(crate) fn audio_shortcut(key: &str) -> Option<AudioSource> {
    match key {
        "s" | "S" => Some(AudioSource::System),
        "m" | "M" => Some(AudioSource::Microphone),
        _ => None,
    }
}

fn label(source: AudioSource, locale: Locale) -> (&'static str, &'static str) {
    match source {
        AudioSource::System => (locale.pick("系统声音", "System"), "S"),
        AudioSource::Microphone => (locale.pick("麦克风", "Microphone"), "M"),
    }
}

fn icon(source: AudioSource, on: bool) -> IconName {
    match (source, on) {
        (AudioSource::System, true) => IconName::Volume2,
        (AudioSource::System, false) => IconName::VolumeX,
        (AudioSource::Microphone, true) => IconName::Mic,
        (AudioSource::Microphone, false) => IconName::MicOff,
    }
}

pub(crate) fn selection_controls(
    locale: Locale,
    sources: AudioSources,
    cx: &mut Context<crate::MaskView>,
) -> Div {
    let colors = cx.theme().colors;
    div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .children(AudioSource::ALL.map(|source| {
            let (name, key) = label(source, locale);
            let on = sources[source];
            let id = match source {
                AudioSource::System => "select-record-system",
                AudioSource::Microphone => "select-record-mic",
            };
            let color = if on {
                colors.primary
            } else {
                colors.muted_foreground
            };
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(6.))
                .bg(if on {
                    colors.primary.opacity(0.12)
                } else {
                    colors.muted
                })
                .text_color(color)
                .text_size(px(12.))
                .px(px(8.))
                .h(px(28.))
                .cursor_pointer()
                .hover(move |s| s.bg(colors.primary.opacity(if on { 0.2 } else { 0.08 })))
                .child(symbol(icon(source, on), 14., color))
                .child(name)
                .child(if on {
                    locale.pick("开", "On")
                } else {
                    locale.pick("关", "Off")
                })
                .child(crate::visual::key_hint(key, color))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_record_audio(source, cx);
                    }),
                )
        }))
}

impl ScreenRecordView {
    pub(super) fn toggle_audio(
        &mut self,
        source: AudioSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_active_recording() {
            return;
        }
        let enabled = !self.audio[source];
        self.audio[source] = enabled;
        self.pending_audio[source] = enabled;
        self.audio_revision[source] += 1;
        self.audio_errors[source] = None;
        self.levels[source] = 0;
        (self.callback)(
            ScreenRecordAction::Audio {
                source,
                enabled,
                revision: self.audio_revision[source],
            },
            window,
            cx,
        );
        cx.notify();
    }

    pub fn audio_result(
        &mut self,
        source: AudioSource,
        revision: u64,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if self.audio_revision[source] != revision || !self.audio[source] {
            return;
        }
        self.pending_audio[source] = false;
        if let Err(error) = result {
            self.audio[source] = false;
            self.audio_errors[source] = Some(error);
        }
        cx.notify();
    }

    pub(super) fn audio_hint(&self) -> &'static str {
        let pick = |zh, en| self.locale.pick(zh, en);
        match (
            self.audio_errors.system.is_some(),
            self.audio_errors.microphone.is_some(),
        ) {
            (true, true) => {
                return pick(
                    "音源不可用，请检查设备和录音权限",
                    "Audio unavailable. Check devices and permissions.",
                );
            }
            (true, false) => {
                return pick(
                    "系统声音采集失败，请检查输出设备和权限",
                    "System audio failed. Check output and permissions.",
                );
            }
            (false, true) => {
                return pick(
                    "麦克风采集失败，请检查输入设备和权限",
                    "Microphone failed. Check input and permissions.",
                );
            }
            _ => {}
        }
        match (
            self.recorded.system && self.mix.system > 0,
            self.recorded.microphone && self.mix.microphone > 0,
        ) {
            (true, true) => pick(
                "系统声音 + 麦克风 · AAC 混音",
                "System + microphone · AAC mix",
            ),
            (true, false) => pick("系统声音 · AAC", "System audio · AAC"),
            (false, true) => pick("麦克风 · AAC", "Microphone · AAC"),
            (false, false) => pick("原始分辨率 · 无声音", "Original resolution · No audio"),
        }
    }

    pub(super) fn audio_button(
        &self,
        source: AudioSource,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let colors = cx.theme().colors;
        let locale = self.locale;
        let (name, key) = label(source, locale);
        let id = match source {
            AudioSource::System => "record-system",
            AudioSource::Microphone => "record-mic",
        };
        let enabled = self.audio[source];
        let pending = self.pending_audio[source];
        let failed = self.audio_errors[source].is_some();
        let color = if failed || pending {
            colors.warning
        } else if enabled {
            colors.primary
        } else {
            colors.muted_foreground
        };
        let hint = if let Some(error) = &self.audio_errors[source] {
            format!(
                "{name} · {}\n{error}",
                locale.pick(
                    "检查权限与设备，点击重试",
                    "Check access and device, click to retry"
                )
            )
        } else {
            let action = if pending {
                locale.pick("正在连接，点击取消", "Starting, click to cancel")
            } else if enabled {
                locale.pick("关闭", "Turn off")
            } else {
                locale.pick("开启", "Turn on")
            };
            format!("{name} · {action} · {key}")
        };
        let level = if self.phase == Phase::Recording && enabled {
            (f32::from(self.levels[source]) / 100.).sqrt()
        } else {
            0.
        };
        recording_button(id)
            .w(px(36.))
            .relative()
            .when(enabled, |b| b.bg(colors.primary.opacity(0.12)))
            .when(failed, |b| b.bg(colors.warning.opacity(0.12)))
            .hover(move |s| s.bg(color.opacity(0.2)))
            .when(!self.is_active_recording(), |b| {
                b.opacity(0.5).cursor_default()
            })
            .child(symbol(icon(source, enabled), 16., color))
            .when(failed || pending, |b| {
                b.child(
                    div()
                        .absolute()
                        .top_0()
                        .right(px(2.))
                        .text_size(px(11.))
                        .text_color(colors.warning)
                        .child(if failed { "!" } else { "…" }),
                )
            })
            .when(enabled && !pending, |b| {
                b.child(
                    div()
                        .absolute()
                        .bottom(px(3.))
                        .left(px(6.))
                        .w(px(24.))
                        .h(px(2.))
                        .rounded_full()
                        .bg(colors.border)
                        .child(
                            div()
                                .h_full()
                                .w(relative(level))
                                .rounded_full()
                                .bg(colors.success),
                        ),
                )
            })
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(hint.clone()).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, window, cx| this.toggle_audio(source, window, cx)))
    }

    pub(super) fn gain_row(&self, source: AudioSource, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let (name, _) = label(source, self.locale);
        let ids = match source {
            AudioSource::System => [
                "system-0",
                "system-25",
                "system-50",
                "system-75",
                "system-100",
            ],
            AudioSource::Microphone => ["mic-0", "mic-25", "mic-50", "mic-75", "mic-100"],
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(28.))
            .text_size(px(11.))
            .child(div().text_color(colors.muted_foreground).child(name))
            .child(
                segments(&colors)
                    .w(px(210.))
                    .children(ids.into_iter().enumerate().map(|(i, id)| {
                        let gain = i as u8 * 25;
                        segment(&colors, id, self.mix[source] == gain, 22.)
                            .child(format!("{gain}%"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.dialog_open && this.phase == Phase::Ready {
                                    this.mix[source] = gain;
                                    cx.notify();
                                }
                            }))
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AudioMix, AudioSource, AudioSources, Config, ExportFormat, Locale, Rc,
        SCREEN_RECORD_PANEL_HEIGHT, SCREEN_RECORD_PANEL_WIDTH, SCREEN_RECORD_REVIEW_WIDTH,
        ScreenRecordAction, ScreenRecordView,
    };
    use gpui_kit::{MouseButton, px, size};
    use std::cell::RefCell;

    #[gpui::test]
    fn live_audio_toggles_reject_stale_results_and_export_independent_gains(
        cx: &mut gpui::TestAppContext,
    ) {
        let actions = Rc::new(RefCell::new(Vec::new()));
        let recorded = actions.clone();
        cx.update(gpui_kit::component::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let view = ScreenRecordView::new(
                Locale::English,
                Config::from([
                    ("save_path".into(), "/tmp".into()),
                    ("if_ask_save_path".into(), "false".into()),
                ]),
                Rc::new(move |action, _, _| recorded.borrow_mut().push(action)),
                cx,
            );
            view.focus(window, cx);
            view
        });
        cx.simulate_resize(size(
            px(SCREEN_RECORD_PANEL_WIDTH),
            px(SCREEN_RECORD_PANEL_HEIGHT),
        ));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let sys = cx.debug_bounds("record-system").unwrap();
        let mic = cx.debug_bounds("record-mic").unwrap();
        assert!(cx.debug_bounds("screen-record-status").unwrap().right() < sys.left());
        assert!(sys.right() < mic.left());
        assert!(mic.right() < cx.debug_bounds("pause-screen-record").unwrap().left());
        cx.simulate_mouse_down(sys.center(), MouseButton::Left, Default::default());
        cx.simulate_mouse_up(sys.center(), MouseButton::Left, Default::default());
        cx.simulate_keystrokes("m m m");
        assert_eq!(actions.borrow().len(), 4);
        assert_eq!(
            actions.borrow().last(),
            Some(&ScreenRecordAction::Audio {
                source: AudioSource::Microphone,
                enabled: true,
                revision: 3
            })
        );
        view.update(cx, |view, cx| {
            view.audio_result(AudioSource::Microphone, 1, Err("stale".into()), cx);
            assert!(view.audio.microphone && view.pending_audio.microphone);
            view.audio_result(AudioSource::Microphone, 3, Err("denied".into()), cx);
            assert!(!view.audio.microphone && view.audio.system);
            assert!(view.audio_hint().contains("Microphone failed"));
        });
        cx.simulate_keystrokes("m");
        let height = view.update(cx, |view, cx| {
            view.audio_result(AudioSource::Microphone, 4, Ok(()), cx);
            view.stopped(
                2500,
                40,
                None,
                AudioSources {
                    system: true,
                    microphone: true,
                },
                cx,
            );
            view.review_height().unwrap()
        });
        cx.simulate_resize(size(px(SCREEN_RECORD_REVIEW_WIDTH), px(height)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("save-screen-record").unwrap().bottom() <= px(height));
        for selector in ["system-25", "mic-0"] {
            let pos = cx.debug_bounds(selector).unwrap().center();
            cx.simulate_mouse_down(pos, MouseButton::Left, Default::default());
            cx.simulate_mouse_up(pos, MouseButton::Left, Default::default());
        }
        cx.simulate_keystrokes("enter");
        assert!(matches!(
            actions.borrow().last(),
            Some(ScreenRecordAction::Export {
                format: ExportFormat::Mp4,
                mix: AudioMix {
                    system: 25,
                    microphone: 0
                },
                ..
            })
        ));
    }
}
