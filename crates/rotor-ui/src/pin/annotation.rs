use super::*;
mod controls;
mod painting;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use rotor_canvas::{
    Annotation, Color, Document, ImagePoint, ImageRect, ImageSize, Outline, StrokeStyle,
    ViewTransform,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Select,
    Pen,
    Rectangle,
    Redaction,
    Mosaic,
    Arrow,
    Text,
}
/// Retain button availability while the selection panel slides out.
#[derive(Clone, Copy, Default)]
pub(super) struct SelectionTools {
    can_recolor: bool,
    can_edit_text: bool,
}
impl SelectionTools {
    pub(super) fn width(self) -> Pixels {
        let buttons = 4 + if self.can_recolor { 4 } else { 0 } + usize::from(self.can_edit_text);
        // 27px buttons, one separator, 2px gaps and 8px panel padding.
        px((buttons * 29 + 9) as f32)
    }
}
/// Annotation editing: the selected tool and whatever is being drafted with
/// it. This is the payload of `Mode::Annotating`; when no tool is selected the
/// pin is idle and the pointer moves or crops the window instead.
pub(super) struct Editing {
    tool: Tool,
    draft: Draft,
    selected: Option<usize>,
    move_anchor: Option<ImagePoint>,
}
enum Draft {
    None,
    /// A pen, rectangle or arrow being dragged; the canvas holds the pointer.
    Stroke(Annotation),
    /// An open text input; enter commits it and escape discards it.
    Text(TextEditor),
}
pub(super) struct TextEditor {
    pub(super) input: Entity<InputState>,
    _events: Subscription,
    origin: ImagePoint,
    suppress_enter: bool,
    replace_index: Option<usize>,
}
impl Editing {
    fn new(tool: Tool) -> Self {
        Self {
            tool,
            draft: Draft::None,
            selected: None,
            move_anchor: None,
        }
    }
    pub(super) fn tool(&self) -> Tool {
        self.tool
    }
    /// A stroke or text is half-drawn; exports and undo must wait.
    pub(super) fn has_draft(&self) -> bool {
        !matches!(self.draft, Draft::None)
    }
    pub(super) fn stroke(&self) -> Option<&Annotation> {
        match &self.draft {
            Draft::Stroke(annotation) => Some(annotation),
            _ => None,
        }
    }
    fn take_stroke(&mut self) -> Option<Annotation> {
        match std::mem::replace(&mut self.draft, Draft::None) {
            Draft::Stroke(annotation) => Some(annotation),
            other => {
                self.draft = other;
                None
            }
        }
    }
    pub(super) fn text_editor(&self) -> Option<&TextEditor> {
        match &self.draft {
            Draft::Text(editor) => Some(editor),
            _ => None,
        }
    }
    pub(super) fn text_editor_mut(&mut self) -> Option<&mut TextEditor> {
        match &mut self.draft {
            Draft::Text(editor) => Some(editor),
            _ => None,
        }
    }
    fn close_text(&mut self) {
        if matches!(self.draft, Draft::Text(_)) {
            self.draft = Draft::None;
        }
    }
}
// Retain shaped text across pointer moves and unrelated window refreshes.
#[derive(Clone)]
struct DisplayMark {
    annotation: Annotation,
    lines: Vec<ShapedLine>,
    paths: Vec<(gpui::Path<Pixels>, Color)>,
}

/// The annotation document and its retained display data. Editing state
/// lives in `Mode::Annotating`, so this survives every mode change.
pub(super) struct CanvasState {
    document: Document,
    pub(super) error: Option<String>,
    display_key: Option<(u64, u64)>,
    display: Arc<Vec<Arc<DisplayMark>>>,
}
impl CanvasState {
    pub(super) fn content_revision(&self) -> u64 {
        self.document.revision()
    }
    pub(super) fn new(image: &PreparedImage, record: &ShotterConfig) -> Self {
        let (x, y, width, height) =
            rotor_runtime::pin_source_crop(record, image.width(), image.height())
                .expect("validated pin source");
        let mut document = Document::new(
            ImageSize {
                width: image.width(),
                height: image.height(),
            },
            ImageRect {
                x,
                y,
                width,
                height,
            },
        )
        .expect("validated crop");
        for annotation in &record.annotations {
            document
                .add(annotation.clone())
                .expect("validated annotation");
        }
        Self {
            document,
            error: None,
            display_key: None,
            display: Arc::new(Vec::new()),
        }
    }
    pub(super) fn export_scene(&self) -> rotor_canvas::Scene {
        self.document.scene().clone()
    }
}
impl PinView {
    /// Nothing is half-drawn, so the document may be exported or recognized.
    pub(super) fn can_request_export(&self) -> bool {
        self.mode.can_export()
    }
    /// The window lost the pointer: commit drags and discard a half-drawn stroke.
    pub(super) fn cancel_pointer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_move(window, cx);
        if self.mode.is_cropping() {
            self.finish_crop(window, cx);
        }
        if self
            .mode
            .editing_mut()
            .and_then(Editing::take_stroke)
            .is_some()
        {
            cx.notify();
        }
        window.release_pointer();
        self.release_native_pointer(window);
    }
    pub(super) fn commit_canvas_crop(
        &mut self,
        crop: ImageRect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.canvas.document.set_crop(crop) {
            Ok(_) => {
                self.ensure_canvas_after_bounds(window, cx);
            }
            Err(error) => self.canvas.error = Some(error),
        }
    }
    fn canvas_scale(&self) -> f64 {
        rotor_canvas::pin_scale(self.record.zoom_factor, self.content_scale as f64)
    }
    fn transform(&self) -> ViewTransform {
        let (x, y, width, height) = self.crop();
        // Cropping changes the clip, not the image magnification. Native bounds
        // are rounded and may lag a frame; deriving scale from them stretches
        // the entire image (and reshapes text) on every edge movement.
        let scale = self.canvas_scale();
        ViewTransform {
            crop: ImageRect {
                x,
                y,
                width,
                height,
            },
            width: width as f64 * scale,
            height: height as f64 * scale,
        }
    }
    pub(super) fn ensure_canvas(&mut self, window: &mut Window, _: &mut Context<Self>) {
        let signature = (self.canvas.document.revision(), self.transform().crop);
        if self.mode.ocr().is_some_and(|session| {
            session
                .signature
                .is_some_and(|previous| previous != signature)
        }) {
            self.clear_ocr(window);
        }
    }
    pub(super) fn ensure_canvas_after_bounds(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = view.update(cx, |this, cx| this.ensure_canvas(window, cx));
        });
    }
    pub(super) fn set_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        self.select_tool(Some(tool), window, cx);
    }
    pub(super) fn cancel_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.mode.is_annotating() {
            return false;
        }
        self.select_tool(None, window, cx);
        true
    }
    /// Enter annotation mode with `tool`, or leave it with `None`. Any drag in
    /// progress ends first; an open text input is committed unless it is
    /// still composing, in which case the current mode is kept.
    fn select_tool(&mut self, tool: Option<Tool>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = self.mode.editing()
            && let Some(editor) = editing.text_editor()
        {
            if Some(editing.tool) == tool {
                let input = editor.input.clone();
                input.update(cx, |input, cx| input.focus(window, cx));
                return;
            }
            self.finish_text(window, cx);
            if self.mode.text_editor().is_some() {
                return;
            }
        }
        self.finish_move(window, cx);
        self.cancel_crop(window, cx);
        self.crop_hover = Default::default();
        self.mode = match tool {
            Some(tool) => Mode::Annotating(Editing::new(tool)),
            None => Mode::Idle,
        };
        self.focus.focus(window, cx);
        window.release_pointer();
        self.release_native_pointer(window);
        cx.notify();
    }
    fn add_annotation(
        &mut self,
        annotation: Annotation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.canvas.document.add(annotation) {
            Ok(()) => {
                self.canvas.error = None;
                self.ensure_canvas(window, cx);
                self.persist_geometry(cx);
            }
            Err(error) => {
                self.canvas.error = Some(error);
            }
        }
        cx.notify();
    }
    fn undo_canvas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.can_request_export() || self.mode.is_cropping() {
            return;
        }
        let before_crop = self.canvas.document.scene().crop;
        let before = self.canvas.document.clone();
        let changed = self.canvas.document.undo();
        if changed {
            if let Some(editing) = self.mode.editing_mut() {
                editing.selected = None;
            }
            let next_crop = self.canvas.document.scene().crop;
            let crop_changed = next_crop != before_crop;
            if crop_changed && let Err(error) = self.apply_crop(next_crop, window, cx) {
                self.canvas.document = before;
                self.message = error;
                cx.notify();
                return;
            }
            self.canvas.error = None;
            self.ensure_canvas(window, cx);
            // apply_crop already re-sampled the position and flushed the
            // undone record; a second flush would send a duplicate update.
            if !crop_changed {
                self.persist_geometry(cx);
            }
            cx.notify();
        }
    }
    pub(super) fn begin_mark(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.mode.is_ocr() || self.busy() {
            return false;
        }
        let Some(editing) = self.mode.editing() else {
            // Idle starts a crop or move; a drag in progress keeps its anchor.
            if self.crop_edges(point, window).any() {
                return self.begin_crop(point, window, cx);
            }
            return self.begin_move(point, window, cx);
        };
        let (tool, has_editor) = (editing.tool, editing.text_editor().is_some());
        if has_editor {
            self.finish_text(window, cx);
            return false;
        }
        let transform = self.transform();
        let Some(origin) = transform.to_image(ImagePoint {
            x: point.x.as_f32() as f64,
            y: point.y.as_f32() as f64,
        }) else {
            return false;
        };
        let width = 3. * transform.crop.width as f64 / transform.width;
        let style = StrokeStyle {
            color: Color::RED,
            width,
        };
        self.canvas.error = None;
        let annotation = match tool {
            Tool::Select => {
                let selected = self
                    .canvas
                    .document
                    .scene()
                    .annotations
                    .iter()
                    .rposition(|mark| mark.hit_test(origin, 3. / self.canvas_scale()));
                if let Some(editing) = self.mode.editing_mut() {
                    editing.selected = selected;
                    editing.move_anchor = Some(origin);
                }
                let Some(index) = selected else {
                    cx.notify();
                    return false;
                };
                self.canvas.document.scene().annotations[index].clone()
            }
            Tool::Text => {
                let input = cx.new(|cx| InputState::new(window, cx));
                let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. })
                        && let Some(editor) = this.mode.text_editor()
                        && editor.input == *input
                    {
                        if !editor.suppress_enter {
                            this.finish_text(window, cx);
                        }
                        if let Some(editor) = this.mode.text_editor_mut() {
                            editor.suppress_enter = false;
                        }
                    }
                });
                input.update(cx, |input, cx| input.focus(window, cx));
                if let Some(editing) = self.mode.editing_mut() {
                    editing.draft = Draft::Text(TextEditor {
                        input,
                        _events: events,
                        origin,
                        suppress_enter: false,
                        replace_index: None,
                    });
                }
                cx.notify();
                return false;
            }
            Tool::Pen => Annotation::Pen {
                points: vec![origin],
                style,
            },
            Tool::Mosaic => Annotation::Mosaic {
                start: origin,
                end: origin,
                block_size: self
                    .image
                    .width()
                    .max(self.image.height())
                    .div_ceil(128)
                    .clamp(12, 1024),
            },
            Tool::Redaction => Annotation::Redaction {
                start: origin,
                end: origin,
            },
            Tool::Rectangle => Annotation::Rectangle {
                start: origin,
                end: origin,
                style,
            },
            Tool::Arrow => Annotation::Arrow {
                start: origin,
                end: origin,
                style,
            },
        };
        if let Some(editing) = self.mode.editing_mut() {
            editing.draft = Draft::Stroke(annotation);
        }
        if !self.capture_native_pointer(window) {
            if let Some(editing) = self.mode.editing_mut() {
                editing.draft = Draft::None;
            }
            cx.notify();
            return false;
        }
        cx.notify();
        true
    }
    fn move_mark(&mut self, point: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            Mode::MovingWindow(_) => return self.move_pin(point, window, cx),
            Mode::CroppingEdge(_) => return self.move_crop(point, window, cx),
            Mode::Idle | Mode::Ocr(_) => {
                let edges = self.crop_edges(point, window);
                if edges != self.crop_hover {
                    self.crop_hover = edges;
                    cx.notify();
                }
                return;
            }
            Mode::Annotating(_) => {}
        }
        let transform = self.transform();
        let Some(mut point) = transform.to_image(ImagePoint {
            x: point.x.as_f32() as f64,
            y: point.y.as_f32() as f64,
        }) else {
            return;
        };
        point.x = point.x.clamp(
            transform.crop.x as f64,
            (transform.crop.x + transform.crop.width) as f64,
        );
        point.y = point.y.clamp(
            transform.crop.y as f64,
            (transform.crop.y + transform.crop.height) as f64,
        );
        if let Some(editing) = self.mode.editing()
            && editing.tool == Tool::Select
        {
            if let (Some(index), Some(anchor), Some(_)) =
                (editing.selected, editing.move_anchor, editing.stroke())
                && let Some(original) = self.canvas.document.scene().annotations.get(index)
            {
                let next = original.translated(point.x - anchor.x, point.y - anchor.y);
                self.mode.editing_mut().unwrap().draft = Draft::Stroke(next);
                cx.notify();
            }
            return;
        }
        match self.mode.editing_mut().map(|editing| &mut editing.draft) {
            Some(Draft::Stroke(Annotation::Pen { points, .. })) => {
                if points.len() < 65536 && points.last() != Some(&point) {
                    points.push(point);
                }
            }
            Some(Draft::Stroke(
                Annotation::Rectangle { end, .. }
                | Annotation::Arrow { end, .. }
                | Annotation::Redaction { end, .. }
                | Annotation::Mosaic { end, .. },
            )) => *end = point,
            _ => return,
        }
        cx.notify();
    }
    fn end_mark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode.is_moving() {
            self.finish_move(window, cx);
            return;
        }
        if self.mode.is_cropping() {
            self.finish_crop(window, cx);
            return;
        }
        let Some(annotation) = self.mode.editing_mut().and_then(Editing::take_stroke) else {
            return;
        };
        window.release_pointer();
        self.release_native_pointer(window);
        if matches!(&annotation, Annotation::Rectangle { start, end, .. } | Annotation::Redaction { start, end } | Annotation::Mosaic { start, end, .. } if start.x == end.x || start.y == end.y)
            || matches!(&annotation, Annotation::Arrow { start, end, .. } if start == end)
        {
            cx.notify();
            return;
        }
        if let Some(index) = self
            .mode
            .editing()
            .filter(|editing| editing.tool == Tool::Select)
            .and_then(|editing| editing.selected)
        {
            self.replace_annotation(index, annotation, window, cx);
        } else {
            self.add_annotation(annotation, window, cx);
        }
    }
    fn replace_annotation(
        &mut self,
        index: usize,
        annotation: Annotation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.canvas.document.replace(index, annotation) {
            Ok(changed) => {
                self.canvas.error = None;
                if changed {
                    self.ensure_canvas(window, cx);
                    self.persist_geometry(cx);
                }
            }
            Err(error) => self.canvas.error = Some(error),
        }
        cx.notify();
    }
    fn edit_selected(
        &mut self,
        change: impl FnOnce(&Annotation) -> Annotation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || !self.can_request_export() {
            return;
        }
        let Some(index) = self.mode.editing().and_then(|editing| editing.selected) else {
            return;
        };
        if let Some(original) = self.canvas.document.scene().annotations.get(index) {
            let next = change(original);
            self.replace_annotation(index, next, window, cx);
        }
    }
    fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.can_request_export() {
            return;
        }
        let Some(index) = self
            .mode
            .editing_mut()
            .and_then(|editing| editing.selected.take())
        else {
            return;
        };
        match self.canvas.document.remove(index) {
            Ok(()) => {
                self.canvas.error = None;
                self.ensure_canvas(window, cx);
                self.persist_geometry(cx);
            }
            Err(error) => self.canvas.error = Some(error),
        }
        cx.notify();
    }
    fn edit_selected_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.can_request_export() {
            return;
        }
        let Some(index) = self.mode.editing().and_then(|editing| editing.selected) else {
            return;
        };
        let Some(Annotation::Text { origin, text, .. }) =
            self.canvas.document.scene().annotations.get(index)
        else {
            return;
        };
        let (origin, text) = (*origin, text.clone());
        let Some(position) = self.transform().to_view(origin) else {
            return;
        };
        self.set_tool(Tool::Text, window, cx);
        self.begin_mark(
            point(px(position.x as f32), px(position.y as f32)),
            window,
            cx,
        );
        if let Some(editor) = self.mode.text_editor_mut() {
            editor.replace_index = Some(index);
            editor
                .input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }
    fn finish_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.mode.text_editor() else {
            return;
        };
        let (input, origin, replace_index) =
            (editor.input.clone(), editor.origin, editor.replace_index);
        if input.update(cx, |input, cx| {
            input.marked_text_range(window, cx).is_some()
        }) {
            return;
        }
        let text = input.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.close_text_editor();
            self.focus.focus(window, cx);
            cx.notify();
            return;
        }
        let transform = self.transform();
        let (origin, font_size, color) = replace_index
            .and_then(|index| self.canvas.document.scene().annotations.get(index))
            .and_then(|mark| match mark {
                Annotation::Text {
                    origin,
                    font_size,
                    color,
                    ..
                } => Some((*origin, *font_size, *color)),
                _ => None,
            })
            .unwrap_or((
                origin,
                16. * transform.crop.height as f64 / transform.height,
                Color::RED,
            ));
        let annotation = Annotation::Text {
            origin,
            text,
            font_size,
            color,
        };
        if let Some(index) = replace_index {
            self.replace_annotation(index, annotation, window, cx);
        } else {
            self.add_annotation(annotation, window, cx);
        }
        if self.canvas.error.is_none() {
            self.close_text_editor();
            self.focus.focus(window, cx);
        }
    }
    fn close_text_editor(&mut self) {
        if let Some(editing) = self.mode.editing_mut() {
            editing.close_text();
        }
    }
    fn cancel_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_text_editor();
        self.canvas.error = None;
        self.focus.focus(window, cx);
        cx.notify();
    }
    pub(super) fn canvas_keys(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.mode.is_cropping() && event.keystroke.key == "escape" {
            self.cancel_crop(window, cx);
            cx.stop_propagation();
            return true;
        }
        if let Some(editor) = self.mode.text_editor() {
            let input = editor.input.clone();
            let composing = input.update(cx, |input, cx| {
                input.marked_text_range(window, cx).is_some()
            });
            if event.keystroke.key == "enter"
                && let Some(editor) = self.mode.text_editor_mut()
            {
                editor.suppress_enter = composing;
            }
            if event.keystroke.key == "escape" && !composing {
                self.cancel_text(window, cx);
                cx.stop_propagation();
            }
            return true;
        }
        if event.keystroke.key == "escape" && self.mode.is_annotating() {
            self.cancel_editing(window, cx);
            cx.stop_propagation();
            return true;
        }
        if self
            .mode
            .editing()
            .is_some_and(|editing| editing.tool == Tool::Select)
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.alt
        {
            let step = if event.keystroke.modifiers.shift {
                10.
            } else {
                1.
            };
            match event.keystroke.key.as_str() {
                "delete" | "backspace" => self.delete_selected(window, cx),
                "enter" => self.edit_selected_text(window, cx),
                "left" => self.edit_selected(|mark| mark.translated(-step, 0.), window, cx),
                "right" => self.edit_selected(|mark| mark.translated(step, 0.), window, cx),
                "up" => self.edit_selected(|mark| mark.translated(0., -step), window, cx),
                "down" => self.edit_selected(|mark| mark.translated(0., step), window, cx),
                _ => return false,
            }
            cx.stop_propagation();
            return true;
        }
        if is_canvas_undo(&event.keystroke, self.mode.is_annotating()) {
            self.undo_canvas(window, cx);
            cx.stop_propagation();
            return true;
        }
        false
    }
}

fn is_canvas_undo(key: &Keystroke, editing: bool) -> bool {
    editing
        && key.key.eq_ignore_ascii_case("z")
        && (key.modifiers.control || key.modifiers.platform)
        && !key.modifiers.shift
        && !key.modifiers.alt
}

#[cfg(test)]
mod tests {
    use super::CanvasState;

    #[test]
    fn arrow_overlay_is_one_filled_shape_without_a_tip_cap() {
        let paths = super::painting::annotation_paths(&rotor_canvas::Annotation::Arrow {
            start: rotor_canvas::ImagePoint { x: 10., y: 20. },
            end: rotor_canvas::ImagePoint { x: 65., y: 20. },
            style: rotor_canvas::StrokeStyle {
                color: rotor_canvas::Color::RED,
                width: 6.,
            },
        });
        assert_eq!(paths.len(), 1);
        assert!(
            paths[0]
                .0
                .vertices
                .iter()
                .all(|vertex| vertex.xy_position.x.as_f32() <= 65.)
        );
    }

    #[test]
    fn undo_only_claims_the_plain_editing_chord() {
        let undo = gpui_kit::Keystroke::parse("ctrl-z").unwrap();
        assert!(super::is_canvas_undo(&undo, true));
        assert!(!super::is_canvas_undo(&undo, false));
        assert!(super::super::shortcut_matches(
            &undo,
            Some(&"Ctrl+KeyZ".into())
        ));
        for chord in ["ctrl-shift-z", "ctrl-alt-z", "z"] {
            assert!(!super::is_canvas_undo(
                &gpui_kit::Keystroke::parse(chord).unwrap(),
                true
            ));
        }
    }
    use rotor_canvas::{Annotation, Color, ImagePoint, StrokeStyle};
    use rotor_runtime::ShotterConfig;
    use std::sync::Arc;

    fn state() -> CanvasState {
        let image = crate::prepare_image(Arc::new(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([10, 20, 30, 128]),
        )))
        .unwrap();
        let record = ShotterConfig {
            annotations: Vec::new(),
            monitor_pos: (0, 0),
            monitor_size: (4, 4),
            rect: (0, 0, 4, 4),
            image_rect: (0, 0, 4, 4),
            offset: (0, 0),
            zoom_factor: 100,
            mask_label: "ssmask-1".into(),
            minimized: false,
        };
        CanvasState::new(&image, &record)
    }
    #[test]
    fn text_editor_stays_inside_small_and_edge_viewports() {
        for (width, height) in [(640., 480.), (120., 70.), (0., 0.)] {
            for origin in [
                ImagePoint { x: 0., y: 0. },
                ImagePoint {
                    x: width,
                    y: height,
                },
            ] {
                let (left, top, w, h) = super::painting::text_editor_bounds(origin, width, height);
                assert!(left >= 0. && top >= 0.);
                assert!(left + w <= width && top + h <= height);
            }
        }
    }

    #[test]
    fn committed_marks_are_ready_and_export_snapshots_survive_undo() {
        let mut state = state();
        state
            .document
            .add(Annotation::Text {
                origin: ImagePoint { x: 1., y: 1. },
                text: "中文 text".into(),
                font_size: 16.,
                color: Color::RED,
            })
            .unwrap();
        let snapshot = state.export_scene();
        assert_eq!(snapshot.annotations.len(), 1);
        assert!(state.document.undo());
        assert!(state.export_scene().annotations.is_empty());
        assert_eq!(snapshot.annotations.len(), 1);
    }

    #[test]
    fn export_composes_marks_at_crop_resolution_without_a_display_frame() {
        let mut state = state();
        state
            .document
            .add(Annotation::Pen {
                points: vec![ImagePoint { x: 2., y: 2. }],
                style: StrokeStyle {
                    color: Color::RED,
                    width: 2.,
                },
            })
            .unwrap();
        state
            .document
            .set_crop(rotor_canvas::ImageRect {
                x: 1,
                y: 1,
                width: 2,
                height: 3,
            })
            .unwrap();
        let scene = state.export_scene();
        let source = image::RgbaImage::new(4, 4);
        let rendered = rotor_canvas::Renderer::without_fonts()
            .render(
                &source,
                &scene,
                rotor_canvas::ImageSize {
                    width: scene.crop.width,
                    height: scene.crop.height,
                },
            )
            .unwrap();
        assert_eq!(rendered.dimensions(), (2, 3));
        assert!(rendered.pixels().any(|pixel| pixel[0] > 0));
        assert!(state.document.undo());
        assert_eq!(state.export_scene().crop.width, 4);
        assert_eq!(state.export_scene().annotations.len(), 1);
    }
    // Mock GPUI exercises input/focus and retained display data, not native visual fidelity.
    #[gpui::test]
    fn text_confirmation_and_tool_switch_do_not_wait_for_rendering(cx: &mut gpui::TestAppContext) {
        use super::*;
        use gpui_kit::component::Root;
        use std::sync::Mutex;
        let profile = tempfile::tempdir().unwrap();
        let (services, _events) = Services::new(
            Arc::new(Mutex::new(
                rotor_common::ConfigService::load_from(profile.path()).unwrap(),
            )),
            None,
            rotor_runtime::ServiceOptions { index_files: false },
        )
        .unwrap();
        let services = Arc::new(services);
        // Any accidental offscreen render would fail: editing must be independent.
        services.shutdown();
        cx.update(gpui_kit::component::init);
        let mut pin = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let entity = cx.new(|cx| {
                PinView::new(
                    services,
                    super::super::PinInit {
                        image: crate::prepare_image(Arc::new(image::RgbaImage::new(400, 400)))
                            .unwrap(),
                        config: ShotterConfig {
                            annotations: Vec::new(),
                            monitor_pos: (0, 0),
                            monitor_size: (400, 400),
                            rect: (0, 0, 400, 400),
                            image_rect: (0, 0, 400, 400),
                            offset: (0, 0),
                            zoom_factor: 100,
                            mask_label: "ssmask-test".into(),
                            minimized: false,
                        },
                        id: None,
                        pending: None,
                        error: None,
                        content_scale: 1.,
                        position: Rc::new(|_| None),
                        minimized: Rc::new(|_| None),
                        activate: Rc::new(|_| Ok(())),
                        snap_move: Rc::new(|_, bounds, _| bounds),
                        bounds: Rc::new(|_, _| Ok(())),
                        pointer: Rc::new(|_, _| Ok(())),
                        cursor: Rc::new(|_| Some((0., 0.))),
                    },
                    window,
                    cx,
                )
            });
            pin = Some(entity.clone());
            Root::new(entity, window, cx)
        });
        let pin = pin.unwrap();
        cx.update(|window, cx| {
            pin.update(cx, |pin, cx| {
                pin.set_tool(Tool::Text, window, cx);
                for text in ["中文 first", "second line"] {
                    pin.begin_mark(point(px(20.), px(20.)), window, cx);
                    let editor = pin.mode.text_editor().unwrap().input.clone();
                    editor.update(cx, |input, cx| input.set_value(text, window, cx));
                    pin.finish_text(window, cx);
                    assert!(pin.mode.text_editor().is_none());
                    assert!(pin.can_request_export());
                    assert!(pin.canvas.error.is_none());
                    let previous = pin.canvas.display.first().cloned();
                    pin.canvas_element(window, cx);
                    if let Some(previous) = previous {
                        assert!(Arc::ptr_eq(&previous, &pin.canvas.display[0]));
                    }
                }
                let display = pin.canvas.display.clone();
                pin.canvas_element(window, cx);
                assert!(Arc::ptr_eq(&display, &pin.canvas.display));
                // A native viewport can still have the old size while the crop
                // has advanced. Fractional zoom must not stretch the content or
                // invalidate retained text shaping as crop dimensions change.
                let record = pin.record.clone();
                pin.record.zoom_factor = 67;
                pin.content_scale = 2.;
                pin.canvas_element(window, cx);
                let fractional_display = pin.canvas.display.clone();
                for inset in [1, 2, 3, 17, 99] {
                    pin.record.rect = (inset, inset, 400 - inset, 400 - inset);
                    let transform = pin.transform();
                    let a = transform.to_view(ImagePoint { x: 150., y: 150. }).unwrap();
                    let b = transform.to_view(ImagePoint { x: 250., y: 250. }).unwrap();
                    assert!((b.x - a.x - 33.5).abs() < 1e-9);
                    assert!((b.y - a.y - 33.5).abs() < 1e-9);
                    pin.canvas_element(window, cx);
                    assert!(Arc::ptr_eq(&fractional_display, &pin.canvas.display));
                }
                pin.record = record;
                pin.content_scale = 1.;
                assert_eq!(display.len(), 2);
                assert_eq!(display[1].lines.len(), 1);
                pin.undo_canvas(window, cx);
                assert_eq!(pin.canvas.export_scene().annotations.len(), 1);
                pin.begin_mark(point(px(30.), px(30.)), window, cx);
                pin.mode
                    .text_editor()
                    .unwrap()
                    .input
                    .clone()
                    .update(cx, |input, cx| input.set_value("switch", window, cx));
                pin.set_tool(Tool::Pen, window, cx);
                assert_eq!(pin.mode.editing().map(Editing::tool), Some(Tool::Pen));
                assert!(pin.mode.text_editor().is_none());
                assert_eq!(pin.canvas.export_scene().annotations.len(), 2);
                pin.set_tool(Tool::Mosaic, window, cx);
                assert!(pin.begin_mark(point(px(60.), px(60.)), window, cx));
                pin.move_mark(point(px(100.), px(100.)), window, cx);
                pin.end_mark(window, cx);
                pin.canvas_element(window, cx);
                assert!(matches!(
                    pin.canvas.document.scene().annotations.last(),
                    Some(Annotation::Mosaic { .. })
                ));
                assert_eq!(pin.canvas.display.last().unwrap().paths.len(), 16);
                pin.undo_canvas(window, cx);
                let original=pin.canvas.export_scene().annotations;
                pin.set_tool(Tool::Select,window,cx);
                assert!(pin.begin_mark(point(px(35.),px(35.)),window,cx));
                pin.move_mark(point(px(55.),px(45.)),window,cx);
                assert!(!pin.can_request_export());
                assert_eq!(pin.canvas.export_scene().annotations,original);
                pin.end_mark(window,cx);
                assert!(pin.can_request_export());
                assert_ne!(pin.canvas.export_scene().annotations,original);
                pin.edit_selected(|mark|mark.resized(2.),window,cx);
                pin.edit_selected(|mark|mark.recolored(Color([0,128,255,255])),window,cx);
                pin.edit_selected_text(window,cx);
                let input=pin.mode.text_editor().unwrap().input.clone();
                input.update(cx,|input,cx| input.set_value("edited",window,cx));
                pin.finish_text(window,cx);
                assert!(matches!(&pin.canvas.document.scene().annotations[1], Annotation::Text {text,font_size,color,..}
                    if text=="edited" && *font_size==18. && *color==Color([0,128,255,255])));
                pin.set_tool(Tool::Select,window,cx);
                assert!(pin.begin_mark(point(px(55.),px(45.)),window,cx));
                pin.end_mark(window,cx);
                pin.delete_selected(window,cx);
                assert_eq!(pin.canvas.document.scene().annotations.len(),1);
                for _ in 0..5 {pin.undo_canvas(window,cx);}
                assert_eq!(pin.canvas.export_scene().annotations,original);
                pin.id = Some(42);
                let (id, record) = pin.shutdown_record().unwrap();
                assert_eq!(id, 42);
                let restored = CanvasState::new(&pin.image, &record);
                assert_eq!(
                    restored.export_scene().annotations,
                    pin.canvas.export_scene().annotations
                );
                assert_eq!(restored.export_scene().crop, pin.canvas.export_scene().crop);
                pin.undo_canvas(window, cx);
                let (_, record) = pin.shutdown_record().unwrap();
                assert_eq!(record.annotations.len(), 1);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        pin.read_with(cx, |pin, _| {
            assert!(pin.canvas.error.is_none());
            assert!(pin.can_request_export());
        });
    }
}
