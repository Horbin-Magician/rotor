use super::*;

fn key_hint(key: &'static str, color: u32) -> Div {
    div()
        .px(px(4.))
        .rounded(px(3.))
        .border_1()
        .border_color(rgba(color << 8 | 0x66))
        .text_size(px(10.))
        .text_color(rgba(color << 8 | 0xcc))
        .child(key)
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
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(12.))
        .when(matches!(tone, ButtonTone::Primary), |button| {
            button
                .bg(rgb(0x2f7fc1))
                .text_color(rgb(0xffffff))
                .hover(|style| style.bg(rgb(0x3a8fd4)))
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
                .hover(|style| style.bg(rgb(0x1e2935)))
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
        .gap(px(6.))
        .w(px(66.))
        .h(px(32.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|style| style.bg(rgba(0xffffff1f)))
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
            || self.confirm_discard
            || (self.limit.is_some() && self.last_export.is_none())
        {
            WARNING
        } else if self.last_export.is_some() && self.phase == Phase::Ready {
            SUCCESS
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
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(pick("录屏", "Recording")),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .child(format!(
                                "{} · {} × {}",
                                format_duration(self.elapsed_ms),
                                self.dimensions.0,
                                self.dimensions.1
                            )),
                    ),
            );

        let extra_row =
            match self.phase {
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
                        .child(
                            div()
                                .flex()
                                .p(px(2.))
                                .gap(px(2.))
                                .rounded(px(6.))
                                .bg(rgb(WELL))
                                .children([GifPreset::Standard, GifPreset::High].map(|preset| {
                                    let selected = self.gif_preset == preset;
                                    let id = match preset {
                                        GifPreset::Standard => "gif-preset-standard",
                                        GifPreset::High => "gif-preset-high",
                                    };
                                    div()
                                        .id(id)
                                        .debug_selector(move || id.into())
                                        .px(px(8.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .text_size(px(11.))
                                        .cursor_pointer()
                                        .when(selected, |tab| {
                                            tab.bg(rgb(0x243242)).text_color(rgb(TEXT))
                                        })
                                        .when(!selected, |tab| {
                                            tab.text_color(rgb(MUTED))
                                                .hover(|s| s.text_color(rgb(TEXT)))
                                        })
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
                                })),
                        );
                    let formats = div().flex().gap(px(6.)).children(
                        [ExportFormat::Mp4, ExportFormat::Gif].map(|format| {
                            let selected = self.format == format;
                            let id = match format {
                                ExportFormat::Mp4 => "format-mp4",
                                ExportFormat::Gif => "format-gif",
                            };
                            button(id, ButtonTone::Secondary)
                                .when(selected, |tab| {
                                    tab.border_color(rgb(ACCENT)).bg(rgba(ACCENT << 8 | 0x22))
                                })
                                .flex_1()
                                .child(match format {
                                    ExportFormat::Mp4 => pick("MP4 视频", "MP4 video"),
                                    ExportFormat::Gif => pick("GIF 动图", "GIF animation"),
                                })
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
                            .into_any_element(),
                    )
                }
                Phase::Exporting { progress, .. } => {
                    let pct = progress.fraction();
                    let bar = div()
                        .flex_none()
                        .w_full()
                        .h(px(6.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(rgb(WELL))
                        .border_1()
                        .border_color(rgb(LINE))
                        .child(div().h_full().w(relative(pct)).bg(rgb(ACCENT)));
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
                        .child(pick("返回保存", "Keep recording"))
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
                .child(key_hint("↵", 0xffffff))
                .flex_1()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.request_export(this.format, window, cx);
                }));
                let close = button("close-screen-record", ButtonTone::Secondary)
                    .child(pick("关闭", "Close"))
                    .when(disabled, |b| b.opacity(0.5).cursor_default())
                    .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx)));
                let mut stack = div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(6.))
                    .child(div().flex().gap(px(6.)).child(save).child(close));
                let mut footer = div().flex().gap(px(6.));
                if let Some((_, path)) = self.last_export.clone() {
                    let open_path = path.clone();
                    let reveal_path = path;
                    footer = footer
                        .child(
                            button("open-exported-record", ButtonTone::Primary)
                                .flex_1()
                                .child(pick("打开", "Open"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    (this.callback)(
                                        ScreenRecordAction::OpenFile(open_path.clone()),
                                        window,
                                        cx,
                                    )
                                })),
                        )
                        .child(
                            button("reveal-exported-record", ButtonTone::Secondary)
                                .flex_1()
                                .child(pick("显示文件", "Reveal"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    (this.callback)(
                                        ScreenRecordAction::RevealFile(reveal_path.clone()),
                                        window,
                                        cx,
                                    )
                                })),
                        );
                }
                if self.last_export.is_some() {
                    stack = stack.child(footer);
                }
                stack.into_any_element()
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
                            .px(px(8.))
                            .py(px(2.))
                            .rounded_full()
                            .bg(rgba(badge_color << 8 | 0x22))
                            .text_size(px(11.))
                            .text_color(rgb(badge_color))
                            .child(div().size(px(6.)).rounded_full().bg(rgb(badge_color)))
                            .child(badge),
                    ),
            )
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
