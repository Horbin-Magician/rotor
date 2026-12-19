use super::*;

pub(super) fn key_hint(key: &'static str, color: u32) -> Div {
    div()
        .px(px(4.))
        .rounded(px(3.))
        .border_1()
        .border_color(rgba(color << 8 | 0x66))
        .text_size(px(10.))
        .text_color(rgba(color << 8 | 0xcc))
        .child(key)
}

pub(crate) fn selection_hint(
    locale: Locale,
    sources: AudioSources,
    cx: &mut Context<crate::MaskView>,
) -> Div {
    let shortcuts = [
        ("R", locale.pick("截图", "Screenshot")),
        ("L", locale.pick("长截图", "Long capture")),
        ("Esc", locale.pick("取消", "Cancel")),
    ];
    div()
        .debug_selector(|| "record-selection-hint".into())
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(10.))
        .bg(rgba(BACKGROUND << 8 | 0xf2))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(
                    div()
                        .flex_none()
                        .size(px(8.))
                        .rounded_full()
                        .bg(rgb(RECORD)),
                )
                .child(locale.pick("框选区域开始录屏", "Select an area to record")),
        )
        .child(audio::selection_controls(locale, sources, cx))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(12.))
                .pl(px(16.))
                .text_size(px(12.))
                .text_color(rgb(MUTED))
                .children(shortcuts.map(|(key, label)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(key_hint(key, TEXT))
                        .child(label)
                })),
        )
}

#[derive(Clone, Copy)]
enum ButtonTone {
    Primary,
    Danger,
    Secondary,
}

fn button(id: &'static str, tone: ButtonTone) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .h(px(32.))
        .px(px(10.))
        .rounded(px(8.))
        .cursor_pointer()
        .text_size(px(12.))
        .when(matches!(tone, ButtonTone::Primary), |button| {
            button
                .bg(rgb(ACCENT))
                .text_color(rgb(WELL))
                .hover(|style| style.bg(rgb(0xb1ddff)))
        })
        .when(matches!(tone, ButtonTone::Danger), |button| {
            button
                .bg(rgb(0xc84343))
                .text_color(rgb(0xffffff))
                .hover(|style| style.bg(rgb(0xdc5252)))
        })
        .when(matches!(tone, ButtonTone::Secondary), |button| {
            button
                .border_1()
                .border_color(rgb(LINE))
                .text_color(rgb(TEXT))
                .hover(|style| style.bg(rgb(LINE)))
        })
}

pub(super) fn recording_button(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .w(px(76.))
        .h(px(32.))
        .rounded(px(8.))
        .cursor_pointer()
}

pub(super) fn segment(id: &'static str, selected: bool, height: f32) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(height))
        .rounded(px(6.))
        .cursor_pointer()
        .text_color(rgb(MUTED))
        .when(selected, |tab| {
            tab.bg(rgb(0x29445e))
                .text_color(rgb(ACCENT))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!selected, |tab| {
            tab.hover(|style| style.bg(rgb(BACKGROUND)).text_color(rgb(TEXT)))
        })
}

pub(super) fn segments() -> Div {
    div()
        .flex()
        .flex_none()
        .p(px(3.))
        .gap(px(3.))
        .rounded(px(9.))
        .bg(rgb(WELL))
}

impl Render for ScreenRecordView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(
            self.phase,
            Phase::Recording | Phase::Paused | Phase::Stopping
        ) {
            return self.recording_bar(cx).into_any_element();
        }
        let locale = self.locale;
        let pick = move |zh, en| locale.pick(zh, en);
        let (badge, badge_color) = self.badge();
        let hint_color = if self.error.is_some()
            || (self.format == ExportFormat::Mp4
                && (self.audio_errors.system.is_some() || self.audio_errors.microphone.is_some()))
            || self.confirm_discard
            || (self.limit.is_some() && self.last_export.is_none())
        {
            WARNING
        } else {
            0xc3d0dc
        };

        // A small still frame is useful context, but an absent preview must
        // never reserve a large empty well after recording has already stopped.
        let summary = div()
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .gap(px(8.))
            .children(self.preview.clone().map(|image| {
                div()
                    .w(px(48.))
                    .h(px(34.))
                    .flex_none()
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(rgb(WELL))
                    .child(img(image).size_full().object_fit(ObjectFit::Contain))
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .line_height(px(19.))
                            .child(format_duration(self.elapsed_ms)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(15.))
                            .text_color(rgb(MUTED))
                            .child(format!("{} × {}", self.dimensions.0, self.dimensions.1)),
                    ),
            );

        let extra_row = match self.phase {
            Phase::Ready if !self.confirm_discard => {
                let preset_bar = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .child(pick("GIF 画质", "GIF quality")),
                    )
                    .child(segments().w(px(166.)).text_size(px(12.)).children(
                        [GifPreset::Standard, GifPreset::High].map(|preset| {
                            let selected = self.gif_preset == preset;
                            let id = match preset {
                                GifPreset::Standard => "gif-preset-standard",
                                GifPreset::High => "gif-preset-high",
                            };
                            segment(id, selected, 22.)
                                .child(match preset {
                                    GifPreset::Standard => pick("标准", "Standard"),
                                    GifPreset::High => pick("高清", "High"),
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.dialog_open || this.confirm_discard {
                                        return;
                                    }
                                    this.gif_preset = preset;
                                    cx.notify();
                                }))
                        }),
                    ));
                let formats = segments().text_size(px(12.)).children(
                    [ExportFormat::Mp4, ExportFormat::Gif].map(|format| {
                        let selected = self.format == format;
                        let id = match format {
                            ExportFormat::Mp4 => "format-mp4",
                            ExportFormat::Gif => "format-gif",
                        };
                        let (icon, label) = match format {
                            ExportFormat::Mp4 => (IconName::Film, pick("MP4 视频", "MP4 video")),
                            ExportFormat::Gif => {
                                (IconName::Image, pick("GIF 动图", "GIF animation"))
                            }
                        };
                        segment(id, selected, 28.)
                            .child(symbol(icon, 15., if selected { ACCENT } else { MUTED }))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.dialog_open && !this.confirm_discard {
                                    this.format = format;
                                    cx.notify();
                                }
                            }))
                    }),
                );
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .gap(px(8.))
                        .child(formats)
                        .when(self.format == ExportFormat::Gif, |stack| {
                            stack.child(preset_bar)
                        })
                        .when(self.format == ExportFormat::Mp4, |stack| {
                            stack.children(
                                AudioSource::ALL
                                    .into_iter()
                                    .filter(|&source| self.recorded[source])
                                    .map(|source| self.gain_row(source, cx)),
                            )
                        })
                        .into_any_element(),
                )
            }
            Phase::Exporting { progress, .. } => {
                let pct = progress.fraction();
                let bar = div()
                    .flex_none()
                    .w_full()
                    .h(px(6.))
                    .debug_selector(|| "export-progress".into())
                    .rounded_full()
                    .overflow_hidden()
                    .bg(rgb(WELL))
                    .child(
                        div()
                            .debug_selector(|| "export-progress-fill".into())
                            .h_full()
                            .w(relative(pct))
                            .bg(rgb(ACCENT)),
                    );
                Some(bar.into_any_element())
            }
            _ => None,
        };

        let actions = match self.phase {
            Phase::Recording | Phase::Paused | Phase::Stopping => {
                unreachable!("recording uses the compact bar")
            }
            Phase::Ready if self.confirm_discard => div()
                .flex()
                .flex_none()
                .gap(px(6.))
                .child(
                    button("keep-screen-record", ButtonTone::Primary)
                        .flex_1()
                        .child(pick("返回保存", "Back to save"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_discard = false;
                            cx.notify();
                        })),
                )
                .child(
                    button("discard-screen-record", ButtonTone::Danger)
                        .child(pick("丢弃", "Discard"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            (this.callback)(ScreenRecordAction::Close, window, cx);
                        })),
                )
                .into_any_element(),
            Phase::Ready => {
                let disabled = self.dialog_open;
                let save = button(
                    "save-screen-record",
                    if self.last_export.is_some() {
                        ButtonTone::Secondary
                    } else {
                        ButtonTone::Primary
                    },
                )
                .when(disabled, |b| b.opacity(0.5).cursor_default())
                .child(if disabled {
                    pick("选择保存位置…", "Choose a location…")
                } else {
                    match self.format {
                        ExportFormat::Mp4 => pick("保存 MP4", "Save MP4"),
                        ExportFormat::Gif => pick("保存 GIF", "Save GIF"),
                    }
                })
                .when(!disabled, |b| {
                    b.child(key_hint(
                        "↵",
                        if self.last_export.is_some() {
                            MUTED
                        } else {
                            WELL
                        },
                    ))
                })
                .flex_1()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.request_export(this.format, window, cx);
                }));
                let close = button("close-screen-record", ButtonTone::Secondary)
                    .child(pick("关闭", "Close"))
                    .when(disabled, |b| b.opacity(0.5).cursor_default())
                    .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx)));
                div()
                    .flex()
                    .flex_none()
                    .gap(px(8.))
                    .child(close)
                    .child(save)
                    .into_any_element()
            }
            Phase::Exporting { .. } => div()
                .flex()
                .flex_none()
                .child(
                    button("cancel-export-record", ButtonTone::Secondary)
                        .flex_1()
                        .when(self.cancelling_export, |b| b.opacity(0.5).cursor_default())
                        .child(pick("取消保存", "Cancel save"))
                        .child(key_hint("Esc", MUTED))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.cancel_export(window, cx);
                        })),
                )
                .into_any_element(),
        };

        // The native window owns the sole outer outline and corner mask.
        div()
            .id("screen-record-control")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(13.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.focus.focus(window, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(px(36.))
                    .cursor(CursorStyle::OpenHand)
                    .gap(px(8.))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            (this.callback)(ScreenRecordAction::Move, window, cx);
                        }),
                    )
                    .child(summary)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(rgb(badge_color))
                            .when(badge_color == SUCCESS, |b| {
                                b.child(symbol(IconName::Check, 15., SUCCESS))
                            })
                            .child(badge),
                    ),
            )
            .when(self.phase == Phase::Ready, |stack| {
                stack.children(self.last_export.as_ref().map(|(_, path)| {
                    let open = path.clone();
                    let reveal = path.clone();
                    let filename = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let full_path = path.display().to_string();
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .h(px(32.))
                        .child(
                            div()
                                .id("saved-record-name")
                                .debug_selector(|| "saved-record-name".into())
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(TEXT))
                                .child(filename)
                                .tooltip(move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(full_path.clone())
                                        .build(window, cx)
                                }),
                        )
                        .child(
                            button("open-exported-record", ButtonTone::Primary)
                                .child(pick("打开", "Open"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    (this.callback)(
                                        ScreenRecordAction::OpenFile(open.clone()),
                                        window,
                                        cx,
                                    )
                                })),
                        )
                        .child(
                            button("reveal-exported-record", ButtonTone::Secondary)
                                .child(symbol(IconName::FolderOpen, 15., TEXT))
                                .child(pick("显示文件", "Reveal"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    (this.callback)(
                                        ScreenRecordAction::RevealFile(reveal.clone()),
                                        window,
                                        cx,
                                    )
                                })),
                        )
                }))
            })
            .children(extra_row)
            .child(
                div()
                    .id("screen-record-status")
                    .debug_selector(|| "screen-record-status".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(rgb(hint_color))
                    .child(self.hint()),
            )
            .child(actions)
            .on_key_down(cx.listener(Self::on_key_down))
            .into_any_element()
    }
}
