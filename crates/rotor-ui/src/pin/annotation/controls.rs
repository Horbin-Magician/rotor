use super::*;

impl PinView {
    pub(in crate::pin) fn canvas_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let disabled = self.busy() || self.mode.is_cropping();
        let selected = self.mode.editing().map(Editing::tool);
        let tools = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .child(
                toolbar::button("canvas-back", toolbar::Glyph::Back, cx)
                    .accessibility_label(self.t("返回", "Back"))
                    .tooltip(self.t("返回", "Back"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.cancel_editing(window, cx);
                    })),
            )
            .child(toolbar::separator())
            .children(
                [
                    (
                        "canvas-select",
                        Tool::Select,
                        toolbar::Glyph::Select,
                        "选择 / 移动",
                        "Select / move",
                    ),
                    (
                        "canvas-pen",
                        Tool::Pen,
                        toolbar::Glyph::Pen,
                        "自由绘制",
                        "Free draw",
                    ),
                    (
                        "canvas-rectangle",
                        Tool::Rectangle,
                        toolbar::Glyph::Rectangle,
                        "矩形",
                        "Rectangle",
                    ),
                    (
                        "canvas-mosaic",
                        Tool::Mosaic,
                        toolbar::Glyph::Mosaic,
                        "马赛克",
                        "Mosaic",
                    ),
                    (
                        "canvas-redaction",
                        Tool::Redaction,
                        toolbar::Glyph::Redaction,
                        "实心遮挡",
                        "Opaque redaction",
                    ),
                    (
                        "canvas-arrow",
                        Tool::Arrow,
                        toolbar::Glyph::Arrow,
                        "箭头",
                        "Arrow",
                    ),
                    (
                        "canvas-text",
                        Tool::Text,
                        toolbar::Glyph::Text,
                        "文字",
                        "Text",
                    ),
                ]
                .into_iter()
                .map(|(id, tool, glyph, zh, en)| {
                    toolbar::button(id, glyph, cx)
                        .accessibility_label(self.t(zh, en))
                        .tooltip(self.t(zh, en))
                        .selected(selected == Some(tool))
                        .toggled(selected == Some(tool))
                        .disabled(disabled)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.set_tool(tool, window, cx)),
                        )
                }),
            )
            .child(toolbar::separator())
            .child(
                toolbar::button("canvas-undo", toolbar::Glyph::Undo, cx)
                    .accessibility_label(self.t("撤回", "Undo"))
                    .tooltip(self.t("撤回", "Undo"))
                    .disabled(
                        disabled
                            || !self.canvas.document.can_undo()
                            || self.mode.text_editor().is_some(),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.undo_canvas(window, cx))),
            );

        toolbar::scroll_row("canvas-main-tools", tools)
    }
    pub(in crate::pin) fn selection_tools(&self) -> Option<SelectionTools> {
        let mark = self
            .mode
            .editing()
            .and_then(|editing| editing.selected)
            .and_then(|index| self.canvas.document.scene().annotations.get(index))?;
        Some(SelectionTools {
            can_recolor: !matches!(
                mark,
                Annotation::Redaction { .. } | Annotation::Mosaic { .. }
            ),
            can_edit_text: matches!(mark, Annotation::Text { .. }),
        })
    }
    pub(in crate::pin) fn canvas_selection_tools(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let SelectionTools {
            can_recolor,
            can_edit_text,
        } = self.selection_toolbar;
        let edit_disabled =
            self.busy() || !self.can_request_export() || self.selection_tools().is_none();
        let actions = div()
            .flex()
            .flex_none()
            .min_w(relative(1.))
            .items_center()
            .justify_center()
            .gap(px(2.))
            .child(
                toolbar::button("canvas-selection-back", toolbar::Glyph::Back, cx)
                    .disabled(self.selection_tools().is_none())
                    .accessibility_label(self.t("返回标注工具", "Back to annotation tools"))
                    .tooltip(self.t("返回标注工具", "Back to annotation tools"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_tool(Tool::Select, window, cx);
                    })),
            )
            .child(toolbar::separator())
            .children(
                [
                    (
                        "canvas-smaller",
                        toolbar::Glyph::Smaller,
                        -2.,
                        "缩小选中标注",
                        "Shrink selected annotation",
                    ),
                    (
                        "canvas-larger",
                        toolbar::Glyph::Larger,
                        2.,
                        "放大选中标注",
                        "Enlarge selected annotation",
                    ),
                ]
                .into_iter()
                .map(|(id, glyph, delta, zh, en)| {
                    toolbar::button(id, glyph, cx)
                        .accessibility_label(self.t(zh, en))
                        .disabled(edit_disabled)
                        .tooltip(self.t(zh, en))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.edit_selected(|mark| mark.resized(delta), window, cx)
                        }))
                }),
            )
            .when(can_recolor, |row| {
                row.children(
                    [
                        ("mark-red", Color::RED, "红", "Red"),
                        ("mark-blue", Color([0, 128, 255, 255]), "蓝", "Blue"),
                        ("mark-green", Color([0, 180, 80, 255]), "绿", "Green"),
                        ("mark-black", Color([0, 0, 0, 255]), "黑", "Black"),
                    ]
                    .into_iter()
                    .map(|(id, color, zh, en)| {
                        toolbar::color_button(id, rgba(u32::from_be_bytes(color.0)), cx)
                            .accessibility_label(self.t(zh, en))
                            .tooltip(self.t(zh, en))
                            .disabled(edit_disabled)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_selected(|mark| mark.recolored(color), window, cx)
                            }))
                    }),
                )
            })
            .when(can_edit_text, |row| {
                row.child(
                    toolbar::button("canvas-edit-text", toolbar::Glyph::EditText, cx)
                        .accessibility_label(self.t("修改文字", "Edit text"))
                        .disabled(edit_disabled)
                        .tooltip(self.t("修改文字 (Enter)", "Edit text (Enter)"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.edit_selected_text(window, cx)),
                        ),
                )
            })
            .child(
                toolbar::button("canvas-delete", toolbar::Glyph::Delete, cx)
                    .accessibility_label(self.t("删除选中标注", "Delete selected annotation"))
                    .disabled(edit_disabled)
                    .tooltip(self.t("删除选中标注", "Delete selected annotation"))
                    .on_click(cx.listener(|this, _, window, cx| this.delete_selected(window, cx))),
            );
        toolbar::scroll_row("canvas-selection-actions", actions)
    }
}
