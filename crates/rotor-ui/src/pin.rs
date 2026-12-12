use super::PreparedImage;
mod annotation;
mod crop;
mod menu;
mod ocr;
mod toolbar;
use gpui_kit::{
    component::{ActiveTheme, Disableable, Selectable},
    prelude::*,
    *,
};
use rotor_common::{Config, Settings};
use rotor_runtime::{
    OperationId, PinEvent, PinExportTarget, RuntimeEvent, Services, ShotterConfig,
};
use std::{
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Reads the live cursor in physical screen coordinates, independent of window position.
pub type PinCursorReader = Rc<dyn Fn(&Window) -> Option<(f64, f64)>>;
pub type PinPositionReader = Rc<dyn Fn(&Window) -> Option<(i32, i32)>>;
pub type PinMinimizedReader = Rc<dyn Fn(&Window) -> Option<bool>>;
#[derive(Clone, Copy, Debug)]
pub struct PinBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
/// Resolves a move against other live pins in the desktop shell.
pub type PinMoveSnap = Rc<dyn Fn(&Window, PinBounds, &mut App) -> PinBounds>;
pub type PinBoundsSetter = Rc<dyn Fn(&Window, PinBounds) -> Result<(), String>>;
pub type PinPointerCapture = Rc<dyn Fn(&Window, bool) -> Result<(), String>>;
/// Activate through the shell without replacing the pin's current geometry.
pub type PinActivation = Rc<dyn Fn(&mut Window) -> Result<(), String>>;
pub struct PinInit {
    pub image: PreparedImage,
    pub config: ShotterConfig,
    pub id: Option<u32>,
    pub pending: Option<OperationId>,
    pub error: Option<String>,
    pub position: PinPositionReader,
    pub activate: PinActivation,
    pub minimized: PinMinimizedReader,
    pub content_scale: f32,
    pub bounds: PinBoundsSetter,
    pub snap_move: PinMoveSnap,
    pub pointer: PinPointerCapture,
    pub cursor: PinCursorReader,
}
enum ExportIntent {
    Save,
    Target(PinExportTarget),
}
struct PendingFinish {
    id: OperationId,
    // Only an accepted file export may update the remembered directory.
    // Keeping it with the request prevents a later Delete from reusing a
    // failed export's path.
    remember_directory: Option<String>,
}
/// The pin's exclusive interaction mode. A pin is in exactly one of these at
/// a time; entering one always leaves the previous one, so a window drag, an
/// edge crop, OCR text selection and annotation editing can never coexist.
///
/// Pending persistence/export work (`busy`) is deliberately not part of this
/// enum: creation, deletion and exports run concurrently with every mode.
#[derive(Default)]
enum Mode {
    #[default]
    Idle,
    /// The pointer drags the whole window.
    MovingWindow(crop::MoveDrag),
    /// The pointer drags a crop edge; the window follows the crop.
    CroppingEdge(crop::CropDrag),
    /// Recognized text covers the image; the overlay owns the pointer and keys.
    Ocr(ocr::OcrSession),
    /// An annotation tool is selected; strokes and text are drafted here.
    Annotating(annotation::Editing),
}
impl Mode {
    fn is_idle(&self) -> bool {
        matches!(self, Mode::Idle)
    }
    fn is_moving(&self) -> bool {
        matches!(self, Mode::MovingWindow(_))
    }
    fn is_cropping(&self) -> bool {
        matches!(self, Mode::CroppingEdge(_))
    }
    fn is_ocr(&self) -> bool {
        matches!(self, Mode::Ocr(_))
    }
    fn is_annotating(&self) -> bool {
        matches!(self, Mode::Annotating(_))
    }
    fn ocr(&self) -> Option<&ocr::OcrSession> {
        match self {
            Mode::Ocr(session) => Some(session),
            _ => None,
        }
    }
    fn ocr_mut(&mut self) -> Option<&mut ocr::OcrSession> {
        match self {
            Mode::Ocr(session) => Some(session),
            _ => None,
        }
    }
    fn editing(&self) -> Option<&annotation::Editing> {
        match self {
            Mode::Annotating(editing) => Some(editing),
            _ => None,
        }
    }
    fn editing_mut(&mut self) -> Option<&mut annotation::Editing> {
        match self {
            Mode::Annotating(editing) => Some(editing),
            _ => None,
        }
    }
    fn text_editor(&self) -> Option<&annotation::TextEditor> {
        self.editing().and_then(annotation::Editing::text_editor)
    }
    fn text_editor_mut(&mut self) -> Option<&mut annotation::TextEditor> {
        self.editing_mut()
            .and_then(annotation::Editing::text_editor_mut)
    }
    fn take_move(&mut self) -> Option<crop::MoveDrag> {
        match std::mem::take(self) {
            Mode::MovingWindow(drag) => Some(drag),
            other => {
                *self = other;
                None
            }
        }
    }
    fn take_crop(&mut self) -> Option<crop::CropDrag> {
        match std::mem::take(self) {
            Mode::CroppingEdge(drag) => Some(drag),
            other => {
                *self = other;
                None
            }
        }
    }
    fn take_ocr(&mut self) -> Option<ocr::OcrSession> {
        match std::mem::take(self) {
            Mode::Ocr(session) => Some(session),
            other => {
                *self = other;
                None
            }
        }
    }
    /// The canvas hitbox holds the pointer: a window move, an edge crop or a
    /// stroke being drawn. OCR selection drags belong to the OCR overlay.
    fn canvas_drag(&self) -> bool {
        match self {
            Mode::MovingWindow(_) | Mode::CroppingEdge(_) => true,
            Mode::Annotating(editing) => editing.stroke().is_some(),
            Mode::Idle | Mode::Ocr(_) => false,
        }
    }
    /// The window geometry follows the pointer, so zooming must wait.
    fn drags_window(&self) -> bool {
        matches!(self, Mode::MovingWindow(_) | Mode::CroppingEdge(_))
    }
    /// The mode owns keyboard and wheel input: pin shortcuts and zoom are
    /// suppressed while OCR text or the annotation text editor is focused.
    fn captures_input(&self) -> bool {
        self.is_ocr() || self.text_editor().is_some()
    }
    /// Nothing is half-drawn, so the document may be exported or recognized.
    fn can_export(&self) -> bool {
        self.editing().is_none_or(|editing| !editing.has_draft())
    }
    fn ocr_loading(&self) -> bool {
        self.ocr().is_some_and(ocr::OcrSession::loading)
    }
}
pub struct PinView {
    services: Arc<Services>,
    settings: Arc<Config>,
    image: PreparedImage,
    record: ShotterConfig,
    id: Option<u32>,
    pending_create: Option<OperationId>,
    pending_update: Option<OperationId>,
    pending_finish: Option<PendingFinish>,
    queued_export: Option<ExportIntent>,
    dialog: bool,
    preparing_export: bool,
    dirty: bool,
    message: String,
    focus: FocusHandle,
    position: PinPositionReader,
    activate: PinActivation,
    minimized: PinMinimizedReader,
    save_task: Option<Task<()>>,
    zoom_hint_task: Option<Task<()>>,
    _bounds: Subscription,
    _activation: Subscription,
    canvas: annotation::CanvasState,
    selection_toolbar: annotation::SelectionTools,
    content_scale: f32,
    bounds: PinBoundsSetter,
    snap_move: PinMoveSnap,
    pointer: PinPointerCapture,
    cursor: PinCursorReader,
    pointer_owned: bool,
    mode: Mode,
    /// Hovered crop edges while idle; retained across drags for the cursor.
    crop_hover: rotor_canvas::CropEdges,
    /// Bumped whenever OCR is cleared so results from an earlier session are
    /// rejected even if a new session is started with the same signature.
    ocr_revision: u64,
}
impl PinView {
    pub fn new(
        services: Arc<Services>,
        init: PinInit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = services.settings_snapshot();
        window.set_window_title(&pin_title(&settings, init.id));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let bounds =
            cx.observe_window_bounds(window, |this, window, cx| this.record_position(window, cx));
        let canvas = annotation::CanvasState::new(&init.image, &init.config);
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            this.sync_minimized(window, cx);
            if !window.is_window_active() {
                this.cancel_pointer(window, cx);
            }
            cx.notify();
        });
        Self {
            settings,
            services,
            image: init.image,
            record: init.config,
            id: init.id,
            pending_create: init.pending,
            pending_update: None,
            pending_finish: None,
            queued_export: None,
            dialog: false,
            preparing_export: false,
            dirty: false,
            message: init.error.unwrap_or_default(),
            focus,
            position: init.position,
            activate: init.activate,
            minimized: init.minimized,
            save_task: None,
            zoom_hint_task: None,
            _bounds: bounds,
            _activation: activation,
            canvas,
            selection_toolbar: Default::default(),
            content_scale: init.content_scale,
            bounds: init.bounds,
            snap_move: init.snap_move,
            pointer: init.pointer,
            cursor: init.cursor,
            pointer_owned: false,
            mode: Mode::Idle,
            crop_hover: Default::default(),
            ocr_revision: 0,
        }
    }
    fn t(&self, zh: &'static str, en: &'static str) -> &'static str {
        self.settings.locale().pick(zh, en)
    }
    fn shortcut_hint(&self, label: &'static str, key: &str) -> String {
        match self.settings.get(key).filter(|key| !key.is_empty()) {
            Some(shortcut) => format!("{label} · {}", crate::shortcut::display_label(shortcut)),
            None => label.into(),
        }
    }
    /// The status or error text shown in the toolbar panel, if any.
    fn status_message(&self) -> Option<String> {
        if !self.message.is_empty() {
            Some(self.message.clone())
        } else {
            self.mode.ocr().and_then(|session| session.error.clone())
        }
    }
    /// Status line appended to the sliding toolbar panels. The panel is an
    /// absolute overlay, so the message never resizes the pinned content.
    fn status_element(&self) -> Option<Div> {
        self.status_message().map(|message| {
            div()
                .w_full()
                .px(px(4.))
                .pb(px(2.))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_center()
                .text_color(rgb(0xf3b8b8))
                .child(message)
        })
    }
    fn busy(&self) -> bool {
        self.pending_create.is_some()
            || self.pending_finish.is_some()
            || self.dialog
            || self.preparing_export
            || self.queued_export.is_some()
            || self.mode.ocr_loading()
    }
    pub fn config(&self) -> &ShotterConfig {
        &self.record
    }
    pub fn persisted_id(&self) -> Option<u32> {
        self.id
    }
    pub fn shutdown_record(&self) -> Option<(u32, ShotterConfig)> {
        self.id.map(|id| (id, self.committed_crop_record()))
    }
    pub fn source(&self) -> &PreparedImage {
        &self.image
    }
    fn crop(&self) -> (u32, u32, u32, u32) {
        rotor_runtime::pin_source_crop(&self.record, self.image.width(), self.image.height())
            .unwrap_or((0, 0, 0, 0))
    }
    fn activate(&self, window: &mut Window) {
        if let Err(error) = (self.activate)(window) {
            log::warn!("Could not activate pin: {error}");
        }
    }
    fn sync_minimized(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(minimized) = (self.minimized)(window)
            && self.record.minimized != minimized
        {
            self.record.minimized = minimized;
            self.dirty = true;
            self.flush(cx);
        }
    }
    fn record_position(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_minimized(window, cx);
        if self.busy() || self.record.minimized || self.mode.is_cropping() {
            return;
        }
        self.sample_position(window, cx);
        if self.dirty {
            self.save_task = Some(cx.spawn_in(window, async move |view, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let _ = view.update(cx, |view, cx| view.flush(cx));
            }));
        }
    }
    /// Copies the live window placement into the record without scheduling a flush.
    fn sample_position(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some((x, y)) = (self.position)(window) {
            let offset_x = x as i64 - self.record.monitor_pos.0 as i64 - self.record.rect.0 as i64;
            let offset_y = y as i64 - self.record.monitor_pos.1 as i64 - self.record.rect.1 as i64;
            if let Some(display) = window.display(cx) {
                let label = format!("ssmask-{}", u64::from(display.id()) as u32);
                if self.record.mask_label != label {
                    self.record.mask_label = label;
                    self.dirty = true;
                }
            }
            if let (Ok(x), Ok(y)) = (i32::try_from(offset_x), i32::try_from(offset_y))
                && self.record.offset != (x, y)
            {
                self.record.offset = (x, y);
                self.dirty = true;
            }
        }
    }
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        if !self.dirty || self.mode.is_cropping() {
            return;
        }
        if let Some(id) = self.id {
            match self.services.update_pin(id, self.committed_crop_record()) {
                Ok(request) => {
                    self.pending_update = Some(request);
                    self.dirty = false;
                }
                Err(error) => self.message = error,
            }
        }
        cx.notify();
    }
    pub fn persist_geometry(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.flush(cx);
    }
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.queued_export = None;
        if self.busy() {
            return;
        }
        if let Some(id) = self.id {
            match self.services.delete_pin(id) {
                Ok(request) => {
                    self.pending_finish = Some(PendingFinish {
                        id: request,
                        remember_directory: None,
                    });
                }
                Err(error) => self.message = error,
            }
        } else {
            window.remove_window();
        }
        cx.notify();
    }
    fn export(&mut self, target: PinExportTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.request_export(ExportIntent::Target(target), window, cx);
    }
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_export(ExportIntent::Save, window, cx);
    }
    fn request_export(
        &mut self,
        intent: ExportIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_finish.is_some()
            || self.dialog
            || self.preparing_export
            || self.queued_export.is_some()
            || self.mode.is_cropping()
            || !self.can_request_export()
        {
            return;
        }
        self.ensure_canvas(window, cx);
        if self.pending_create.is_some() {
            self.message = if matches!(&intent, ExportIntent::Target(PinExportTarget::Clipboard)) {
                String::new()
            } else {
                self.t("正在准备导出…", "Preparing export…").into()
            };
            self.queued_export = Some(intent);
            cx.notify();
            return;
        }
        self.finish_export_request(intent, window, cx);
    }
    fn resume_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.queued_export.is_none() || self.pending_create.is_some() {
            return;
        }
        if self.can_request_export() {
            let intent = self.queued_export.take().unwrap();
            self.finish_export_request(intent, window, cx);
        } else {
            self.queued_export = None;
            self.message = self
                .canvas
                .error
                .clone()
                .unwrap_or_else(|| self.t("图像尚未就绪", "Image is not ready").into());
        }
    }
    fn finish_export_request(
        &mut self,
        intent: ExportIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scene = self.canvas.export_scene();
        let output = rotor_canvas::ImageSize {
            width: scene.crop.width,
            height: scene.crop.height,
        };
        let source = Arc::new(self.image.clone());
        let services = self.services.clone();
        self.preparing_export = true;
        self.message = if matches!(&intent, ExportIntent::Target(PinExportTarget::Clipboard)) {
            String::new()
        } else {
            self.t("正在准备导出…", "Preparing export…").into()
        };
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            // Render the document at source resolution, independent of display zoom.
            let result = services.render_canvas(source, scene, output).await;
            let _ = cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.preparing_export = false;
                    match result {
                        Ok(image) => {
                            this.message.clear();
                            match intent {
                                ExportIntent::Save => this.save_ready(image, window, cx),
                                ExportIntent::Target(target) => {
                                    this.export_frame(target, image, cx)
                                }
                            }
                        }
                        Err(error) => this.message = error,
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
    fn export_frame(
        &mut self,
        target: PinExportTarget,
        image: Arc<image::RgbaImage>,
        cx: &mut Context<Self>,
    ) {
        if self.pending_create.is_some() || self.pending_finish.is_some() || self.dialog {
            return;
        }
        self.flush(cx);
        let remember_directory = match &target {
            PinExportTarget::File(path)
                if self
                    .settings
                    .get("if_auto_change_save_path")
                    .is_none_or(|value| value != "false") =>
            {
                path.parent()
                    .and_then(|path| path.to_str())
                    .map(str::to_owned)
            }
            _ => None,
        };
        let copying = matches!(&target, PinExportTarget::Clipboard);
        match self.services.export_pin_frame(self.id, image, target) {
            Ok(request) => {
                self.pending_finish = Some(PendingFinish {
                    id: request,
                    remember_directory,
                });
                self.message = if copying {
                    String::new()
                } else {
                    self.t("正在导出…", "Exporting…").into()
                };
            }
            Err(error) => self.message = error,
        }
        cx.notify();
    }
    fn save_ready(
        &mut self,
        frame: Arc<image::RgbaImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The accepted document snapshot is already rendered; display resizes
        // during that work must not discard the requested export.
        if self.busy() {
            return;
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let name = format!("Rotor_{stamp}.png");
        let configured = self
            .settings
            .get("save_path")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        if self
            .settings
            .get("if_ask_save_path")
            .is_some_and(|value| value == "false")
            && let Some(directory) = configured.as_ref()
        {
            self.export_frame(PinExportTarget::File(directory.join(name)), frame, cx);
            return;
        }
        let directory = configured.or_else(std::env::home_dir).unwrap_or_default();
        let receiver = cx.prompt_for_new_path(&directory, Some(&name));
        self.dialog = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = receiver.await;
            let _ = view.update(cx, |this, cx| {
                this.dialog = false;
                match result {
                    Ok(Ok(Some(path))) => {
                        if path
                            .extension()
                            .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
                        {
                            this.export_frame(PinExportTarget::File(path), frame, cx);
                        } else {
                            this.message =
                                this.t("请使用 .png 文件名", "Use a .png filename").into();
                        }
                    }
                    Ok(Ok(None)) => this.message.clear(),
                    Ok(Err(error)) => this.message = error.to_string(),
                    Err(error) => this.message = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// Minimize the pin the way the desktop minimizes a window: it leaves a
    /// restorable entry behind and comes back in that state on the next start.
    fn minimize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.record.minimized = true;
        self.dirty = true;
        self.flush(cx);
        window.minimize_window();
    }
    fn zoom(&mut self, delta: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || delta == 0. || self.mode.drags_window() {
            return;
        }
        let step = self
            .settings
            .get("zoom_delta")
            .and_then(|value| value.parse::<i32>().ok())
            .unwrap_or(2)
            .clamp(1, 25);
        let (_, _, width, height) = self.crop();
        let maximum = (8192. / width.max(height).max(1) as f32 * self.content_scale
            / window.scale_factor()
            * 100.)
            .floor()
            .clamp(1., 500.) as i64;
        let factor = (self.record.zoom_factor as i64
            + step as i64 * if delta > 0. { 1 } else { -1 })
        .clamp(5.min(maximum), maximum) as u32;
        self.record.zoom_factor = factor;
        self.dirty = true;
        let scale = rotor_canvas::pin_scale(factor, self.content_scale as f64) as f32;
        window.resize(size(
            px((width as f32 * scale).round().max(1.)),
            px((height as f32 * scale).round().max(1.)),
        ));
        self.record_position(window, cx);
        // Replacing the task restarts the timeout for each scroll event.
        self.zoom_hint_task = Some(cx.spawn_in(window, async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(800))
                .await;
            let _ = view.update(cx, |this, cx| {
                this.zoom_hint_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
    /// Resolve request ownership without entering unrelated GPUI windows.
    pub fn accepts_event(&self, event: &RuntimeEvent) -> bool {
        match event {
            RuntimeEvent::Pin(PinEvent::Created { id, .. }) => self.pending_create == Some(*id),
            RuntimeEvent::Pin(PinEvent::Updated { id, .. }) => self.pending_update == Some(*id),
            RuntimeEvent::Pin(PinEvent::Deleted { id, .. } | PinEvent::Exported { id, .. }) => self
                .pending_finish
                .as_ref()
                .is_some_and(|finish| finish.id == *id),
            RuntimeEvent::OcrFinished { id, .. } => self
                .mode
                .ocr()
                .is_some_and(|session| session.pending == Some(*id)),
            RuntimeEvent::SettingsSaved { result: Ok(_), .. } => true,
            _ => false,
        }
    }
    pub fn handle_event(
        &mut self,
        event: &RuntimeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ocr_event(event, window, cx);
        match event {
            RuntimeEvent::Pin(PinEvent::Created { id, result })
                if self.pending_create == Some(*id) =>
            {
                self.pending_create = None;
                match result {
                    Ok(pin) => {
                        self.id = Some(pin.id);
                        window.set_window_title(&pin_title(&self.settings, self.id));
                        self.message.clear();
                        // The window may have clamped its placement/zoom while
                        // creation was pending, and record_position skipped
                        // those moves while busy. Re-sample the accepted
                        // geometry before persisting it after creation,
                        // preserving the persistence queue order.
                        if !self.record.minimized && !self.mode.is_cropping() {
                            self.sample_position(window, cx);
                        }
                        self.persist_geometry(cx);
                    }
                    Err(error) => {
                        self.message = format!(
                            "{}: {error}",
                            self.t(
                                "贴图未持久化，仍可保存或复制",
                                "Pin is not persisted; Save or Copy is still available"
                            )
                        )
                    }
                }
            }
            RuntimeEvent::Pin(PinEvent::Updated { id, result, .. })
                if self.pending_update == Some(*id) =>
            {
                self.pending_update = None;
                if let Err(error) = result {
                    self.dirty = true;
                    self.message = error.clone();
                }
            }
            RuntimeEvent::Pin(
                PinEvent::Deleted { id, result, .. } | PinEvent::Exported { id, result },
            ) if self.pending_finish.as_ref().map(|pending| pending.id) == Some(*id) => {
                let pending = self.pending_finish.take().unwrap();
                match result {
                    Ok(()) => {
                        if let Some(directory) = pending.remember_directory
                            && let Err(error) = self
                                .services
                                .save_settings(vec![("save_path".into(), directory)])
                        {
                            eprintln!("Save directory: {error}");
                        }
                        window.remove_window();
                    }
                    Err(error) => self.message = error.clone(),
                }
            }
            RuntimeEvent::SettingsSaved {
                result: Ok(config), ..
            } => {
                self.settings = config.clone();
                window.set_window_title(&pin_title(&self.settings, self.id));
            }
            _ => return,
        }
        self.resume_export(window, cx);
        cx.notify();
    }
}
fn pin_title(config: &Config, id: Option<u32>) -> String {
    let label = config.locale().pick("贴图", "Pinned image");
    match id {
        Some(id) => format!("Rotor · {label} {id}"),
        None => format!("Rotor · {label}"),
    }
}

fn shortcut_matches(event: &Keystroke, configured: Option<&String>) -> bool {
    let Some(configured) = configured else {
        return false;
    };
    use std::str::FromStr;
    let expected = global_hotkey::hotkey::HotKey::from_str(configured).ok();
    let actual = crate::shortcut::recorded_key(event, true)
        .ok()
        .flatten()
        .and_then(|value| global_hotkey::hotkey::HotKey::from_str(&value).ok());
    expected.is_some() && expected == actual
}

impl Render for PinView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_canvas(window, cx);
        let toolbar_active = window.is_window_active();
        // A single 27 x 25 button, 4 px panel padding and 16 px viewport margin.
        // Omit the panels immediately when even the overflow button cannot fit.
        let toolbar_fits =
            window.viewport_size().width >= px(51.) && window.viewport_size().height >= px(49.);
        let editing = self.mode.is_annotating();
        let selection = self.selection_tools();
        if let Some(selection) = selection {
            self.selection_toolbar = selection;
        }
        let selection_width = self
            .selection_toolbar
            .width()
            .min((window.viewport_size().width - px(16.)).max(px(0.)));
        // Nine 27px buttons, two separators, ten 2px gaps and 8px panel padding.
        let annotation_width = px(273.).min((window.viewport_size().width - px(16.)).max(px(0.)));
        div()
            .id("pin")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .child(self.canvas_element(window, cx))
            .children(
                self.mode
                    .ocr()
                    .map(|session| self.ocr_layer(session, window, cx)),
            )
            .when(toolbar_fits, |root| {
                root.child(
                    toolbar::Slide::new(self.pin_toolbar(window, cx)).with_spring(
                        "pin-toolbar-slide",
                        SpringAnimation::new(SpringConfig::new(625., 50., 1.))
                            .to(if toolbar_active && !editing { 1.0 } else { 0.0 })
                            .from(0.0),
                        |mut toolbar, progress| {
                            toolbar.progress = progress.clamp(0., 1.);
                            toolbar
                        },
                    ),
                )
            })
            .when(toolbar_fits, |root| {
                root.child(
                    toolbar::Slide::new(
                        toolbar::panel("pin-annotation-toolbar", annotation_width, window)
                            .child(self.canvas_tools(cx))
                            .children(self.status_element()),
                    )
                    .with_spring(
                        "pin-annotation-toolbar-slide",
                        SpringAnimation::new(SpringConfig::new(625., 50., 1.))
                            .to(if toolbar_active && editing && selection.is_none() {
                                1.0
                            } else {
                                0.0
                            })
                            .from(0.0),
                        |mut toolbar, progress| {
                            toolbar.progress = progress.clamp(0., 1.);
                            toolbar
                        },
                    ),
                )
            })
            .when(toolbar_fits, |root| {
                root.child(
                    toolbar::Slide::new(
                        toolbar::panel("pin-selection-toolbar", selection_width, window)
                            .child(self.canvas_selection_tools(cx))
                            .children(self.status_element()),
                    )
                    .with_spring(
                        "pin-selection-toolbar-slide",
                        SpringAnimation::new(SpringConfig::new(625., 50., 1.))
                            .to(if toolbar_active && selection.is_some() {
                                1.0
                            } else {
                                0.0
                            })
                            .from(0.0),
                        |mut toolbar, progress| {
                            toolbar.progress = progress.clamp(0., 1.);
                            toolbar
                        },
                    ),
                )
            })
            .when(self.zoom_hint_task.is_some(), |root| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .flex_none()
                                .px(px(8.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .bg(rgba(0x101923cc))
                                .text_color(rgb(0xffffff))
                                .text_size(px(14.))
                                .child(format!("{}%", self.record.zoom_factor)),
                        ),
                )
            })
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                if !this.mode.captures_input() {
                    this.zoom(event.delta.pixel_delta(px(16.)).y.as_f32(), window, cx);
                }
                cx.stop_propagation();
            }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !this.ocr_keys(event, window, cx) {
                    this.canvas_keys(event, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.mode.captures_input() {
                    return;
                }
                if shortcut_matches(&event.keystroke, this.settings.get("shortcut_pinwin_save")) {
                    this.save(window, cx);
                } else if shortcut_matches(
                    &event.keystroke,
                    this.settings.get("shortcut_pinwin_copy"),
                ) {
                    this.export(PinExportTarget::Clipboard, window, cx);
                } else if shortcut_matches(
                    &event.keystroke,
                    this.settings.get("shortcut_pinwin_close"),
                ) {
                    this.close(window, cx);
                } else if shortcut_matches(
                    &event.keystroke,
                    this.settings.get("shortcut_pinwin_hide"),
                ) {
                    this.minimize(window, cx);
                } else {
                    return;
                }
                cx.stop_propagation();
            }))
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                if event.button == MouseButton::Right {
                    this.show_pin_menu(menu::CONTEXT_COMMANDS, event.position, window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &menu::Annotate, window, cx| {
                this.run_command(menu::Command::Annotate, window, cx)
            }))
            .on_action(cx.listener(|this, _: &menu::Ocr, window, cx| {
                this.run_command(menu::Command::Ocr, window, cx)
            }))
            .on_action(cx.listener(|this, _: &menu::Minimize, window, cx| {
                this.run_command(menu::Command::Minimize, window, cx)
            }))
            .on_action(cx.listener(|this, _: &menu::Save, window, cx| {
                this.run_command(menu::Command::Save, window, cx)
            }))
            .on_action(cx.listener(|this, _: &menu::Close, window, cx| {
                this.run_command(menu::Command::Close, window, cx)
            }))
            .on_action(cx.listener(|this, _: &menu::Copy, window, cx| {
                this.run_command(menu::Command::Copy, window, cx)
            }))
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::shortcut_matches;
    use gpui_kit::Keystroke;
    #[test]
    fn canonical_recorded_key_names_work_for_local_shortcuts() {
        assert!(shortcut_matches(
            &Keystroke::parse("s").unwrap(),
            Some(&"KeyS".into())
        ));
        assert!(shortcut_matches(
            &Keystroke::parse("ctrl-s").unwrap(),
            Some(&"Ctrl+KeyS".into())
        ));
        assert!(!shortcut_matches(
            &Keystroke::parse("s").unwrap(),
            Some(&"Ctrl+KeyS".into())
        ));
    }
}

#[cfg(test)]
mod mode_tests {
    use super::{Mode, PinInit, PinView, annotation::Tool};
    use gpui_kit::{TestAppContext, point, px, size};
    use rotor_runtime::{Services, ShotterConfig};
    use std::{rc::Rc, sync::Arc};

    #[gpui::test]
    fn interaction_modes_are_exclusive_and_transitions_end_the_previous_one(
        cx: &mut TestAppContext,
    ) {
        let profile = tempfile::tempdir().unwrap();
        let (services, _events) = Services::new(
            Arc::new(std::sync::Mutex::new(
                rotor_common::ConfigService::load_from(profile.path()).unwrap(),
            )),
            None,
            rotor_runtime::ServiceOptions { index_files: false },
        )
        .unwrap();
        cx.update(gpui_kit::component::init);
        let (pin, cx) = cx.add_window_view(|window, cx| {
            window.resize(size(px(400.), px(400.)));
            PinView::new(
                Arc::new(services),
                PinInit {
                    image: crate::prepare_image(Arc::new(image::RgbaImage::new(400, 400))).unwrap(),
                    config: ShotterConfig {
                        annotations: Vec::new(),
                        monitor_pos: (0, 0),
                        monitor_size: (400, 400),
                        rect: (0, 0, 400, 400),
                        image_rect: (0, 0, 400, 400),
                        offset: (0, 0),
                        zoom_factor: 100,
                        mask_label: "synthetic".into(),
                        minimized: false,
                    },
                    id: None,
                    pending: None,
                    error: None,
                    position: Rc::new(|_| Some((0, 0))),
                    minimized: Rc::new(|_| None),
                    activate: Rc::new(|_| Ok(())),
                    content_scale: 1.,
                    snap_move: Rc::new(|_, bounds, _| bounds),
                    bounds: Rc::new(|_, _| Ok(())),
                    pointer: Rc::new(|_, _| Ok(())),
                    cursor: Rc::new(|_| Some((0., 0.))),
                },
                window,
                cx,
            )
        });
        cx.update(|window, cx| {
            pin.update(cx, |pin, cx| {
                assert!(pin.mode.is_idle());
                // Annotating -> OCR: starting OCR leaves the tool first.
                pin.set_tool(Tool::Pen, window, cx);
                assert!(pin.mode.is_annotating());
                assert!(!pin.begin_move(point(px(100.), px(100.)), window, cx));
                pin.start_ocr(window, cx);
                assert!(pin.mode.is_ocr());
                assert!(pin.mode.editing().is_none());
                // OCR owns the pointer and keys: no drag, no tool, no zoom.
                assert!(!pin.begin_move(point(px(100.), px(100.)), window, cx));
                assert!(!pin.begin_crop(point(px(0.), px(100.)), window, cx));
                assert!(!pin.begin_mark(point(px(100.), px(100.)), window, cx));
                assert!(pin.mode.captures_input());
                assert!(pin.mode.is_ocr());
                // A loading session ignores the toggle; clearing leaves it.
                pin.toggle_ocr(window, cx);
                assert!(pin.mode.is_ocr());
                let revision = pin.ocr_revision;
                pin.clear_ocr(window);
                assert!(pin.mode.is_idle());
                assert_eq!(pin.ocr_revision, revision + 1);
                // Moving -> OCR finishes the move; cropping refuses OCR.
                assert!(pin.begin_move(point(px(100.), px(100.)), window, cx));
                assert!(pin.mode.is_moving());
                assert!(!pin.begin_crop(point(px(0.), px(100.)), window, cx));
                pin.start_ocr(window, cx);
                assert!(pin.mode.is_ocr());
                pin.clear_ocr(window);
                assert!(pin.begin_crop(point(px(0.), px(100.)), window, cx));
                assert!(pin.mode.is_cropping());
                pin.start_ocr(window, cx);
                assert!(pin.mode.is_cropping());
                assert!(!pin.begin_move(point(px(100.), px(100.)), window, cx));
                // Selecting a tool cancels the crop; deactivation clears a drag.
                pin.set_tool(Tool::Rectangle, window, cx);
                assert!(pin.mode.is_annotating());
                assert!(pin.begin_mark(point(px(100.), px(100.)), window, cx));
                assert!(pin.mode.canvas_drag());
                assert!(!pin.can_request_export());
                pin.cancel_pointer(window, cx);
                assert!(pin.mode.is_annotating());
                assert!(!pin.mode.canvas_drag());
                assert!(pin.can_request_export());
                assert!(pin.cancel_editing(window, cx));
                assert!(pin.mode.is_idle());
                assert!(!pin.cancel_editing(window, cx));
                assert!(matches!(std::mem::take(&mut pin.mode), Mode::Idle));
            })
        });
    }
}

#[cfg(test)]
mod creation_tests {
    use super::{Mode, PinInit, PinView, ocr::OcrSession};
    use gpui_kit::{TestAppContext, px, size};
    use rotor_runtime::{OperationId, PinEvent, RuntimeEvent, Services, ShotterConfig};
    use std::{rc::Rc, sync::Arc};

    #[gpui::test]
    fn pending_pin_renders_and_failed_creation_keeps_exportable_pixels(cx: &mut TestAppContext) {
        let profile = tempfile::tempdir().unwrap();
        let (services, _events) = Services::new(
            Arc::new(std::sync::Mutex::new(
                rotor_common::ConfigService::load_from(profile.path()).unwrap(),
            )),
            None,
            rotor_runtime::ServiceOptions { index_files: false },
        )
        .unwrap();
        cx.update(gpui_kit::component::init);
        let (pin, cx) = cx.add_window_view(|window, cx| {
            window.resize(size(px(100.), px(80.)));
            PinView::new(
                Arc::new(services),
                PinInit {
                    image: crate::prepare_image(Arc::new(image::RgbaImage::from_pixel(
                        100,
                        80,
                        image::Rgba([20, 40, 60, 128]),
                    )))
                    .unwrap(),
                    config: ShotterConfig {
                        annotations: Vec::new(),
                        monitor_pos: (0, 0),
                        monitor_size: (100, 80),
                        rect: (0, 0, 100, 80),
                        image_rect: (0, 0, 100, 80),
                        offset: (0, 0),
                        zoom_factor: 100,
                        mask_label: "synthetic".into(),
                        minimized: false,
                    },
                    id: None,
                    pending: Some(OperationId(9)),
                    error: None,
                    position: Rc::new(|_| Some((0, 0))),
                    minimized: Rc::new(|_| None),
                    activate: Rc::new(|_| Ok(())),
                    content_scale: 1.,
                    snap_move: Rc::new(|_, bounds, _| bounds),
                    bounds: Rc::new(|_, _| Ok(())),
                    pointer: Rc::new(|_, _| Ok(())),
                    cursor: Rc::new(|_| Some((0., 0.))),
                },
                window,
                cx,
            )
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        pin.read_with(cx, |pin, _| {
            assert!(pin.can_request_export());
            assert_eq!(pin.pending_create, Some(OperationId(9)));
            assert!(pin.persisted_id().is_none());
        });
        cx.update(|window, cx| {
            pin.update(cx, |pin, cx| {
                pin.handle_event(
                    &RuntimeEvent::Pin(PinEvent::Created {
                        id: OperationId(8),
                        result: Err("stale".into()),
                    }),
                    window,
                    cx,
                );
                assert_eq!(pin.pending_create, Some(OperationId(9)));
                pin.handle_event(
                    &RuntimeEvent::Pin(PinEvent::Created {
                        id: OperationId(9),
                        result: Err("synthetic disk failure".into()),
                    }),
                    window,
                    cx,
                );
                assert!(pin.pending_create.is_none());
                assert!(!pin.busy());
                assert!(pin.message.contains("synthetic disk failure"));
                assert!(
                    pin.status_message()
                        .is_some_and(|message| message.contains("synthetic disk failure"))
                );
                let mut session = OcrSession::default();
                session.error = Some("recognition failed".into());
                pin.mode = Mode::Ocr(session);
                assert!(
                    pin.status_message()
                        .is_some_and(|message| message.contains("synthetic disk failure"))
                );
                let message = std::mem::take(&mut pin.message);
                assert_eq!(pin.status_message().as_deref(), Some("recognition failed"));
                pin.mode = Mode::Idle;
                assert!(pin.status_message().is_none());
                pin.message = message;
                assert_eq!(
                    &pin.image.render.as_bytes(0).unwrap()[..4],
                    &[60, 40, 20, 128]
                );
                assert!(pin.can_request_export());
            })
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    #[gpui::test]
    fn created_pin_persists_the_placement_accepted_while_pending(cx: &mut TestAppContext) {
        use rotor_runtime::StoredPin;
        use std::cell::Cell;
        let profile = tempfile::tempdir().unwrap();
        let (services, _events) = Services::new(
            Arc::new(std::sync::Mutex::new(
                rotor_common::ConfigService::load_from(profile.path()).unwrap(),
            )),
            None,
            rotor_runtime::ServiceOptions { index_files: false },
        )
        .unwrap();
        cx.update(gpui_kit::component::init);
        let placement = Rc::new(Cell::new((0, 0)));
        let position = placement.clone();
        let image = Arc::new(image::RgbaImage::new(100, 80));
        let config = ShotterConfig {
            annotations: Vec::new(),
            monitor_pos: (0, 0),
            monitor_size: (100, 80),
            rect: (0, 0, 100, 80),
            image_rect: (0, 0, 100, 80),
            offset: (0, 0),
            zoom_factor: 100,
            mask_label: "synthetic".into(),
            minimized: false,
        };
        let stored = config.clone();
        let (pin, cx) = cx.add_window_view(|window, cx| {
            window.resize(size(px(100.), px(80.)));
            PinView::new(
                Arc::new(services),
                PinInit {
                    image: crate::prepare_image(image.clone()).unwrap(),
                    config,
                    id: None,
                    pending: Some(OperationId(9)),
                    error: None,
                    position: Rc::new(move |_| Some(position.get())),
                    minimized: Rc::new(|_| None),
                    activate: Rc::new(|_| Ok(())),
                    content_scale: 1.,
                    snap_move: Rc::new(|_, bounds, _| bounds),
                    bounds: Rc::new(|_, _| Ok(())),
                    pointer: Rc::new(|_, _| Ok(())),
                    cursor: Rc::new(|_| Some((0., 0.))),
                },
                window,
                cx,
            )
        });
        // The shell clamps the window while creation is still pending; the
        // busy guard skips that move, so creation must re-sample it.
        placement.set((30, 40));
        cx.update(|window, cx| {
            pin.update(cx, |pin, cx| {
                pin.record_position(window, cx);
                assert_eq!(pin.record.offset, (0, 0));
                pin.handle_event(
                    &RuntimeEvent::Pin(PinEvent::Created {
                        id: OperationId(9),
                        result: Ok(StoredPin {
                            id: 3,
                            config: stored,
                            image,
                        }),
                    }),
                    window,
                    cx,
                );
                assert_eq!(pin.persisted_id(), Some(3));
                assert_eq!(pin.record.offset, (30, 40));
                assert!(pin.pending_update.is_some());
                assert!(!pin.dirty);
            })
        });
    }
}
