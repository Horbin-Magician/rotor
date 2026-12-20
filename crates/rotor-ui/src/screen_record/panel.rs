use super::*;
use crate::visual::key_hint;

#[derive(Clone, Copy)]
enum ButtonTone {
    Primary,
    Danger,
    Secondary,
}

fn button(colors: &ThemeColor, id: &'static str, tone: ButtonTone) -> Stateful<Div> {
    let (background, foreground, hover) = match tone {
        ButtonTone::Primary => (
            colors.button_primary,
            colors.button_primary_foreground,
            colors.button_primary_hover,
        ),
        ButtonTone::Danger => (
            colors.button_danger,
            colors.button_danger_foreground,
            colors.button_danger_hover,
        ),
        ButtonTone::Secondary => (colors.background, colors.foreground, colors.list_hover),
    };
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
        .rounded_md()
        .cursor_pointer()
        .text_size(px(12.))
        .bg(background)
        .text_color(foreground)
        .hover(move |style| style.bg(hover))
        .when(matches!(tone, ButtonTone::Secondary), |button| {
            button.border_1().border_color(colors.border)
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
        .rounded_md()
        .cursor_pointer()
}

pub(super) fn segment(
    colors: &ThemeColor,
    id: &'static str,
    selected: bool,
    height: f32,
) -> Stateful<Div> {
    let hover = colors.list_hover;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(height))
        .rounded_sm()
        .cursor_pointer()
        .text_color(colors.muted_foreground)
        .when(selected, |tab| {
            tab.bg(colors.background)
                .text_color(colors.primary)
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!selected, |tab| tab.hover(move |style| style.bg(hover)))
}

pub(super) fn segments(colors: &ThemeColor) -> Div {
    div()
        .flex()
        .flex_none()
        .p(px(3.))
        .gap(px(3.))
        .rounded_md()
        .bg(colors.muted)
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
        let colors = cx.theme().colors;
        let (badge, badge_color) = self.badge(&colors);
        let hint_color = if self.error.is_some() {
            colors.danger
        } else if (self.format == ExportFormat::Mp4
            && (self.audio_errors.system.is_some() || self.audio_errors.microphone.is_some()))
            || self.confirm_discard
            || (self.limit.is_some() && self.last_export.is_none())
        {
            colors.warning
        } else {
            colors.muted_foreground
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
                    .bg(colors.muted)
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
                            .text_color(colors.muted_foreground)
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
                            .text_color(colors.muted_foreground)
                            .child(pick("GIF 画质", "GIF quality")),
                    )
                    .child(segments(&colors).w(px(166.)).text_size(px(12.)).children(
                        [GifPreset::Standard, GifPreset::High].map(|preset| {
                            let selected = self.gif_preset == preset;
                            let id = match preset {
                                GifPreset::Standard => "gif-preset-standard",
                                GifPreset::High => "gif-preset-high",
                            };
                            segment(&colors, id, selected, 22.)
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
                let formats = segments(&colors).text_size(px(12.)).children(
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
                        segment(&colors, id, selected, 28.)
                            .child(symbol(
                                icon,
                                15.,
                                if selected {
                                    colors.primary
                                } else {
                                    colors.muted_foreground
                                },
                            ))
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
                    .bg(colors.muted)
                    .child(
                        div()
                            .debug_selector(|| "export-progress-fill".into())
                            .h_full()
                            .w(relative(pct))
                            .bg(colors.progress_bar),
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
                    button(&colors, "keep-screen-record", ButtonTone::Primary)
                        .flex_1()
                        .child(pick("返回保存", "Back to save"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_discard = false;
                            cx.notify();
                        })),
                )
                .child(
                    button(&colors, "discard-screen-record", ButtonTone::Danger)
                        .child(pick("丢弃", "Discard"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            (this.callback)(ScreenRecordAction::Close, window, cx);
                        })),
                )
                .into_any_element(),
            Phase::Ready => {
                let disabled = self.dialog_open;
                let save = button(
                    &colors,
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
                            colors.muted_foreground
                        } else {
                            colors.button_primary_foreground
                        },
                    ))
                })
                .flex_1()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.request_export(this.format, window, cx);
                }));
                let close = button(&colors, "close-screen-record", ButtonTone::Secondary)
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
                    button(&colors, "cancel-export-record", ButtonTone::Secondary)
                        .flex_1()
                        .when(self.cancelling_export, |b| b.opacity(0.5).cursor_default())
                        .child(pick("取消保存", "Cancel save"))
                        .child(key_hint("Esc", colors.muted_foreground))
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
            .bg(colors.background)
            .text_color(colors.foreground)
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
                            .text_color(badge_color)
                            .when(badge_color == colors.success, |b| {
                                b.child(symbol(IconName::Check, 15., colors.success))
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
                                .text_color(colors.foreground)
                                .child(filename)
                                .tooltip(move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(full_path.clone())
                                        .build(window, cx)
                                }),
                        )
                        .child(
                            button(&colors, "open-exported-record", ButtonTone::Primary)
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
                            button(&colors, "reveal-exported-record", ButtonTone::Secondary)
                                .child(symbol(IconName::FolderOpen, 15., colors.foreground))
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
                    .text_color(hint_color)
                    .child(self.hint()),
            )
            .child(actions)
            .on_key_down(cx.listener(Self::on_key_down))
            .into_any_element()
    }
}
