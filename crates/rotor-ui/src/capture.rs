use gpui_kit::{component::ActiveTheme, prelude::*, *};
use image::RgbaImage;
use rotor_canvas::{ImagePoint, ImageRect, ImageSize};
use rotor_common::{
    Locale,
    recording::{AudioSource, AudioSources},
};
use rotor_runtime::{CaptureBundle, MonitorConfig};
use std::{rc::Rc, sync::Arc};

mod prepared;
pub use prepared::{PreparedImage, prepare_image, prepare_image_cancellable, prepare_preview};

pub struct PreparedCapture {
    pub monitor: MonitorConfig,
    pub image: PreparedScreenshot,
    windows: Vec<(i32, ImageRect)>,
}

pub struct PreparedScreenshot {
    pub render: Arc<RenderImage>,
    width: u32,
    height: u32,
}

impl PreparedScreenshot {
    fn new(image: rotor_runtime::BgraCapture) -> Result<Self, String> {
        let (width, height) = (image.width, image.height);
        if width == 0 || height == 0 {
            return Err("Image is empty".into());
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        if expected != Some(image.bytes.len()) {
            return Err("Invalid BGRA capture size".into());
        }
        let bgra =
            RgbaImage::from_raw(width, height, image.bytes).ok_or("Invalid BGRA capture size")?;
        Ok(Self {
            render: Arc::new(RenderImage::new(vec![image::Frame::new(bgra)])),
            width,
            height,
        })
    }

    /// Copy only selected pixels at native resolution, preserving every channel.
    pub fn crop_rgba(&self, rect: ImageRect) -> Result<Arc<RgbaImage>, String> {
        self.crop_rgba_cancellable(rect, || false)
    }

    pub fn crop_rgba_cancellable(
        &self,
        rect: ImageRect,
        cancelled: impl Fn() -> bool,
    ) -> Result<Arc<RgbaImage>, String> {
        if cancelled() {
            return Err("Capture selection cancelled".into());
        }
        let size = rotor_canvas::ImageSize {
            width: self.width,
            height: self.height,
        };
        if rect.clipped(size) != Some(rect) {
            return Err("Capture source rectangle is invalid".into());
        }
        let bytes = self.render.as_bytes(0).expect("capture has one frame");
        let mut output = RgbaImage::new(rect.width, rect.height);
        let row_bytes = rect.width as usize * 4;
        let output_bytes: &mut [u8] = output.as_mut();
        for (y, row) in output_bytes.chunks_exact_mut(row_bytes).enumerate() {
            if cancelled() {
                return Err("Capture selection cancelled".into());
            }
            let offset = ((rect.y as usize + y) * self.width as usize + rect.x as usize) * 4;
            row.copy_from_slice(&bytes[offset..offset + row_bytes]);
            for pixel in row.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
        }
        Ok(Arc::new(output))
    }

    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        let bytes = self.render.as_bytes(0).expect("capture has one frame");
        [
            bytes[offset + 2],
            bytes[offset + 1],
            bytes[offset],
            bytes[offset + 3],
        ]
    }
}

impl rotor_runtime::CapturePixels for PreparedCapture {
    fn bgra(&self) -> (&[u8], u32, u32) {
        (
            self.image
                .render
                .as_bytes(0)
                .expect("capture has one frame"),
            self.image.width,
            self.image.height,
        )
    }
}

impl PreparedCapture {
    /// Tiny inert content while a new hidden window is being initialized.
    pub fn placeholder(monitor: MonitorConfig) -> Arc<Self> {
        Arc::new(Self {
            monitor,
            image: PreparedScreenshot::new(rotor_runtime::BgraCapture {
                width: 1,
                height: 1,
                bytes: vec![0, 0, 0, 255],
            })
            .expect("valid placeholder"),
            windows: Vec::new(),
        })
    }
}
pub fn prepare_capture(bundle: CaptureBundle) -> Result<Vec<Arc<PreparedCapture>>, String> {
    bundle
        .monitors
        .into_iter()
        .map(|capture| {
            let monitor = capture.monitor;
            if (capture.image.width, capture.image.height) != (monitor.width, monitor.height) {
                return Err("Monitor image dimensions changed".into());
            }
            let dimensions = ImageSize {
                width: monitor.width,
                height: monitor.height,
            };
            let windows = bundle
                .windows
                .iter()
                .filter_map(|&(x, y, z, width, height)| {
                    // Quartz window bounds and display origins are in points.
                    // Convert after subtracting the origin so mixed-DPI displays
                    // use the scale of the capture being prepared.
                    let scale = if cfg!(target_os = "macos") {
                        monitor.scale_factor as f64
                    } else {
                        1.
                    };
                    ImageRect::from_drag(
                        ImagePoint {
                            x: (x as f64 - monitor.x as f64) * scale,
                            y: (y as f64 - monitor.y as f64) * scale,
                        },
                        ImagePoint {
                            x: (x as f64 + width as f64 - monitor.x as f64) * scale,
                            y: (y as f64 + height as f64 - monitor.y as f64) * scale,
                        },
                        dimensions,
                    )
                    .map(|rect| (z, rect))
                })
                .collect();
            Ok(Arc::new(PreparedCapture {
                monitor,
                image: PreparedScreenshot::new(capture.image)?,
                windows,
            }))
        })
        .collect()
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptureMode {
    #[default]
    Normal,
    Long,
    Record,
}

#[derive(Clone, Copy)]
pub enum MaskAction {
    #[cfg(target_os = "windows")]
    Drag {
        session: u64,
        monitor: u32,
        active: bool,
    },
    Activate {
        session: u64,
        monitor: u32,
    },
    Cancel {
        session: u64,
    },
    Invalidated {
        session: u64,
    },
    Choose {
        session: u64,
        monitor: u32,
        rect: ImageRect,
        mode: CaptureMode,
        audio: AudioSources,
    },
}
pub type MaskCallback = Rc<dyn Fn(MaskAction, &mut Window, &mut App)>;

pub struct MaskView {
    session: u64,
    active: bool,
    capture: Arc<PreparedCapture>,
    callback: MaskCallback,
    point: ImagePoint,
    pointer_inside: bool,
    start: Option<ImagePoint>,
    click_selection: Option<ImageRect>,
    focus: FocusHandle,
    armed: bool,
    _bounds: Subscription,
    #[cfg(target_os = "windows")]
    _activation: Subscription,
    detected: Vec<ImageRect>,
    locale: Locale,
    copied: bool,
    mode: CaptureMode,
    audio: AudioSources,
    error: Option<String>,
    // reset() has no window; the next render applies the language/monitor title.
    title_stale: bool,
}
impl MaskView {
    pub fn new(
        session: u64,
        capture: Arc<PreparedCapture>,
        callback: MaskCallback,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        window.set_window_title(&mask_title(locale, capture.monitor.id));
        let focus = cx.focus_handle();
        let bounds =
            cx.observe_window_bounds(window, |this, window, cx| this.check_geometry(window, cx));
        #[cfg(target_os = "windows")]
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() && this.start.take().is_some() {
                this.click_selection = None;
                this.drag_changed(false, window, cx);
                cx.notify();
            }
        });
        Self {
            session,
            active: session != 0,
            capture,
            callback,
            point: ImagePoint { x: 0., y: 0. },
            pointer_inside: false,
            start: None,
            click_selection: None,
            focus,
            armed: false,
            _bounds: bounds,
            #[cfg(target_os = "windows")]
            _activation: activation,
            detected: Vec::new(),
            locale,
            copied: false,
            mode: CaptureMode::Normal,
            audio: AudioSources::default(),
            error: None,
            title_stale: false,
        }
    }
    pub fn monitor(&self) -> &MonitorConfig {
        &self.capture.monitor
    }
    pub fn reset(
        &mut self,
        session: u64,
        capture: Arc<PreparedCapture>,
        locale: Locale,
        audio: AudioSources,
        cx: &mut Context<Self>,
    ) {
        self.session = session;
        self.active = true;
        self.title_stale = self.locale != locale || self.capture.monitor.id != capture.monitor.id;
        self.capture = capture;
        self.locale = locale;
        self.armed = false;
        self.point = ImagePoint { x: 0., y: 0. };
        self.pointer_inside = false;
        self.start = None;
        self.click_selection = None;
        self.detected.clear();
        self.copied = false;
        self.mode = CaptureMode::Normal;
        self.audio = audio;
        self.error = None;
        cx.notify();
    }
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }
    pub fn defer_error(view: WeakEntity<Self>, session: u64, error: String, cx: &mut App) {
        // Choose can fail synchronously while finish still holds the mask's update lease.
        cx.defer(move |cx| {
            let _ = view.update(cx, |mask, cx| {
                if mask.active && mask.session == session {
                    mask.error = Some(error);
                    cx.notify();
                }
            });
        });
    }
    pub fn set_cursor(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(point) = ImagePoint::from_logical(
            point.x.as_f32() as f64,
            point.y.as_f32() as f64,
            window.scale_factor() as f64,
        ) {
            self.point = point;
            self.pointer_inside = self.contains_pointer(point);
            cx.notify();
        }
    }
    pub fn set_detected_rectangles(&mut self, rectangles: Vec<ImageRect>, cx: &mut Context<Self>) {
        let size = self.dimensions();
        self.detected = rectangles
            .into_iter()
            .filter_map(|rect| rect.clipped(size))
            .collect();
        cx.notify();
    }
    pub fn arm(&mut self, session: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.session != session || !self.active {
            return;
        }
        self.armed = true;
        self.check_geometry(window, cx);
    }
    fn check_geometry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.armed {
            return;
        }
        let scale = window.scale_factor();
        let viewport = window.viewport_size();
        let changed = (viewport.width.as_f32() * scale - self.capture.monitor.width as f32).abs()
            > 1.
            || (viewport.height.as_f32() * scale - self.capture.monitor.height as f32).abs() > 1.
            || (scale - self.capture.monitor.scale_factor).abs() > 0.01
            || window
                .display(cx)
                .is_none_or(|display| u64::from(display.id()) as u32 != self.capture.monitor.id);
        if changed {
            self.armed = false;
            let callback = self.callback.clone();
            callback(
                MaskAction::Invalidated {
                    session: self.session,
                },
                window,
                cx,
            );
        }
    }
    fn dimensions(&self) -> ImageSize {
        ImageSize {
            width: self.capture.image.width,
            height: self.capture.image.height,
        }
    }
    fn contains_pointer(&self, point: ImagePoint) -> bool {
        point.x >= 0.
            && point.y >= 0.
            && point.x < self.capture.image.width as f64
            && point.y < self.capture.image.height as f64
    }
    fn auto_selection(&self) -> Option<ImageRect> {
        choose_rectangle(
            self.point,
            self.capture
                .windows
                .iter()
                .copied()
                .chain(self.detected.iter().map(|rect| (-1, *rect))),
        )
    }
    fn selected(&self) -> Option<ImageRect> {
        if let Some(start) = self.start {
            ImageRect::from_drag(start, self.point, self.dimensions())
                .filter(|rect| u64::from(rect.width) * u64::from(rect.height) >= 16)
                .or(self.click_selection)
        } else {
            self.auto_selection()
        }
    }
    fn move_pointer(&mut self, point: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.active || !self.armed {
            return;
        }
        if let Some(point) = ImagePoint::from_logical(
            point.x.as_f32() as f64,
            point.y.as_f32() as f64,
            window.scale_factor() as f64,
        ) {
            if self.point != point {
                self.copied = false;
            }
            self.point = point;
            self.pointer_inside = self.contains_pointer(point);
        }
        if self.pointer_inside && !window.is_window_active() {
            (self.callback)(
                MaskAction::Activate {
                    session: self.session,
                    monitor: self.capture.monitor.id,
                },
                window,
                cx,
            );
            self.focus.focus(window, cx);
        }
        cx.notify();
    }
    fn finish(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // Only a started drag confined the cursor; a plain mouse-up must not
        // report a release for a drag that never began.
        #[cfg(target_os = "windows")]
        if self.start.is_some() {
            self.drag_changed(false, window, cx);
        }
        if !self.active || !self.armed || self.start.is_none() {
            return;
        }
        self.move_pointer(position, window, cx);
        let start = self.start.take().unwrap();
        let minimum = 1.;
        // Moving at least one image pixel on either axis is a drag, matching the
        // preview in selected(): a thin selection keeps its drawn rectangle,
        // and selections smaller than 16 image pixels fall back to the click target.
        let rect = if (start.x - self.point.x).abs() >= minimum
            || (start.y - self.point.y).abs() >= minimum
        {
            ImageRect::from_drag(start, self.point, self.dimensions())
                .filter(|rect| u64::from(rect.width) * u64::from(rect.height) >= 16)
                .or(self.click_selection)
        } else {
            self.click_selection
        };
        if let Some(rect) = rect {
            let callback = self.callback.clone();
            callback(
                MaskAction::Choose {
                    session: self.session,
                    monitor: self.capture.monitor.id,
                    rect,
                    mode: self.mode,
                    audio: self.audio,
                },
                window,
                cx,
            );
        }
        cx.notify();
    }
    fn pixel(&self, dx: i32, dy: i32) -> [u8; 4] {
        let image = &self.capture.image;
        let x = (self.point.x.floor() as i64 + dx as i64).clamp(0, image.width as i64 - 1) as u32;
        let y = (self.point.y.floor() as i64 + dy as i64).clamp(0, image.height as i64 - 1) as u32;
        image.pixel(x, y)
    }
    #[cfg(target_os = "windows")]
    fn drag_changed(&self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        (self.callback)(
            MaskAction::Drag {
                session: self.session,
                monitor: self.capture.monitor.id,
                active,
            },
            window,
            cx,
        );
    }
    pub(crate) fn toggle_record_audio(&mut self, source: AudioSource, cx: &mut Context<Self>) {
        if self.active && self.armed && self.start.is_none() && self.mode == CaptureMode::Record {
            self.audio[source] = !self.audio[source];
            cx.notify();
        }
    }

    fn selection_hint(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let card = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(14.))
            .py(px(10.))
            .rounded_md()
            .border_1()
            .border_color(colors.border)
            .bg(colors.background.opacity(0.96));
        if let Some(error) = &self.error {
            return card
                .text_size(px(13.))
                .text_color(colors.danger)
                .child(error.clone());
        }

        let locale = self.locale;
        let screenshot = locale.pick("截图", "Screenshot");
        let long = locale.pick("长截图", "Long capture");
        let record = locale.pick("录屏", "Record screen");
        let cancel = ("Esc", locale.pick("取消", "Cancel"));
        let (selector, shortcuts) = match self.mode {
            CaptureMode::Normal => (
                "screenshot-selection-hint",
                [("L", long), ("R", record), cancel],
            ),
            CaptureMode::Long => (
                "long-selection-hint",
                [("L", screenshot), ("R", record), cancel],
            ),
            CaptureMode::Record => (
                "record-selection-hint",
                [("R", screenshot), ("L", long), cancel],
            ),
        };
        card.debug_selector(move || selector.into())
            .when(self.mode == CaptureMode::Record, |card| {
                card.child(crate::screen_record::selection_controls(
                    locale, self.audio, cx,
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(12.))
                    .text_size(px(12.))
                    .text_color(colors.muted_foreground)
                    .children(shortcuts.map(|(key, label)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(crate::visual::key_hint(key, colors.foreground))
                            .child(label)
                    })),
            )
    }

    fn color(&self) -> String {
        let [r, g, b, _] = self.pixel(0, 0);
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

fn mask_title(locale: Locale, monitor: u32) -> String {
    format!("Rotor · {} {}", locale.pick("截图", "Capture"), monitor)
}

fn choose_rectangle(
    point: ImagePoint,
    rectangles: impl Iterator<Item = (i32, ImageRect)>,
) -> Option<ImageRect> {
    rectangles
        .filter(|(_, rect)| rect.contains(point))
        .fold(None, |best: Option<(i32, ImageRect)>, current| {
            let Some(previous) = best else {
                return Some(current);
            };
            if current.0 >= 0 && current.0 != previous.0 {
                Some(if previous.0 > current.0 {
                    previous
                } else {
                    current
                })
            } else {
                let previous_area = previous.1.width as u64 * previous.1.height as u64;
                let current_area = current.1.width as u64 * current.1.height as u64;
                Some(if previous_area < current_area {
                    previous
                } else {
                    current
                })
            }
        })
        .map(|(_, rect)| rect)
}
fn shade(x: f32, y: f32, width: f32, height: f32) -> Div {
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(width.max(0.)))
        .h(px(height.max(0.)))
        .bg(rgba(0x00000088))
}

const INSPECTOR_WIDTH: f32 = 145. * 0.7;
const INSPECTOR_HEIGHT: f32 = 217. * 0.7;
const INSPECTOR_PREVIEW_SIZE: f32 = INSPECTOR_WIDTH - 2.;
const INSPECTOR_PIXEL_SIZE: f32 = INSPECTOR_PREVIEW_SIZE / 11.;
const INSPECTOR_INFO_HEIGHT: f32 = INSPECTOR_HEIGHT - INSPECTOR_PREVIEW_SIZE - 2.;

impl Render for MaskView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.title_stale) {
            window.set_window_title(&mask_title(self.locale, self.capture.monitor.id));
        }
        if !self.active {
            return div().size_full().bg(rgb(0x000000)).into_any_element();
        }
        let scale = window.scale_factor();
        let width = self.capture.image.width as f32 / scale;
        let height = self.capture.image.height as f32 / scale;
        let selected = self.pointer_inside.then(|| self.selected()).flatten();
        let mut root = div()
            .id("capture-mask")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .cursor(CursorStyle::Crosshair)
            .child(
                img(self.capture.image.render.clone())
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(px(width))
                    .h(px(height)),
            );
        if let Some(rect) = selected {
            let (x, y, w, h) = (
                rect.x as f32 / scale,
                rect.y as f32 / scale,
                rect.width as f32 / scale,
                rect.height as f32 / scale,
            );
            root = root
                .child(shade(0., 0., width, y))
                .child(shade(0., y + h, width, height - y - h))
                .child(shade(0., y, x, h))
                .child(shade(x + w, y, width - x - w, h))
                .child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .border_1()
                        .border_color(if self.mode == CaptureMode::Record {
                            Hsla::from(rgb(0xe85d5d))
                        } else {
                            cx.theme().primary
                        }),
                );
        } else {
            root = root.child(shade(0., 0., width, height));
        }
        let magnifier_x = inspector_axis(self.point.x as f32 / scale, INSPECTOR_WIDTH, width, 20.);
        let magnifier_y =
            inspector_axis(self.point.y as f32 / scale, INSPECTOR_HEIGHT, height, 24.);
        let [r, g, b, _] = self.pixel(0, 0);
        let sampled_color = rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32);
        let dimensions = selected
            .map(|rect| (rect.width, rect.height))
            .unwrap_or((self.capture.image.width, self.capture.image.height));
        let preview = div()
            .relative()
            .flex_none()
            .size(px(INSPECTOR_PREVIEW_SIZE))
            .overflow_hidden()
            .children(
                (-5..=5)
                    .flat_map(|dy| (-5..=5).map(move |dx| (dx, dy)))
                    .map(|(dx, dy)| {
                        let [r, g, b, _] = self.pixel(dx, dy);
                        div()
                            .absolute()
                            .left(px((dx + 5) as f32 * INSPECTOR_PIXEL_SIZE))
                            .top(px((dy + 5) as f32 * INSPECTOR_PIXEL_SIZE))
                            .size(px(INSPECTOR_PIXEL_SIZE))
                            .bg(rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32))
                    }),
            )
            // Both guides intersect at the center of the sampled source pixel.
            .child(
                div()
                    .absolute()
                    .left(px(INSPECTOR_PREVIEW_SIZE / 2.))
                    .top_0()
                    .w(px(1.))
                    .h_full()
                    .bg(rgb(0x50b7e8)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(INSPECTOR_PREVIEW_SIZE / 2.))
                    .left_0()
                    .h(px(1.))
                    .w_full()
                    .bg(rgb(0x50b7e8)),
            );
        let magnifier = div()
            .absolute()
            .left(px(magnifier_x))
            .top(px(magnifier_y))
            .w(px(INSPECTOR_WIDTH))
            .h(px(INSPECTOR_HEIGHT))
            .flex()
            .flex_col()
            .items_center()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(0x454849))
            .bg(rgb(0x080a0b))
            .text_color(rgb(0xeeeeee))
            .text_size(px(10.5))
            .line_height(px(14.))
            .child(preview)
            .child(
                div()
                    .w_full()
                    .h(px(INSPECTOR_INFO_HEIGHT))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .border_t_1()
                    .border_color(rgb(0x454849))
                    .child(format!("{} × {}", dimensions.0, dimensions.1))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.2))
                            .child(div().flex_none().size(px(9.1)).bg(sampled_color))
                            .child(self.color()),
                    )
                    .child(if self.copied {
                        if self.locale.is_chinese() {
                            "颜色已复制"
                        } else {
                            "Color copied"
                        }
                    } else if self.locale.is_chinese() {
                        "复制颜色(C)"
                    } else {
                        "Copy color (C)"
                    }),
            );
        let root = root.when(self.start.is_none(), |root| {
            root.child(
                div()
                    .absolute()
                    .bottom(px(16.))
                    .left(px(16.))
                    .max_w(px((width - 32.).max(0.)))
                    .child(self.selection_hint(cx)),
            )
        });
        root.when(self.pointer_inside, |root| root.child(magnifier))
            // Keyboard shortcuts don't move the pointer off the capture surface.
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            // Native window hover changes also cover leaving without a final
            // mouse move (Windows reports this separately from MouseExitEvent).
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                // Hidden prepainting must preserve the primed cursor/selection;
                // it has no meaningful native hover state until shown and armed.
                if !this.active || !this.armed {
                    return;
                }
                if *hovered {
                    this.move_pointer(window.mouse_position(), window, cx);
                } else if this.pointer_inside {
                    this.pointer_inside = false;
                    this.copied = false;
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.move_pointer(event.position, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if !this.active || !this.armed {
                        return;
                    }
                    this.move_pointer(event.position, window, cx);
                    this.click_selection = this.auto_selection();
                    this.start = Some(this.point);
                    #[cfg(target_os = "windows")]
                    this.drag_changed(true, window, cx);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.finish(event.position, window, cx)
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.finish(event.position, window, cx)
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !this.active || !this.armed {
                    return;
                }
                if event.keystroke.key == "escape" {
                    let callback = this.callback.clone();
                    callback(
                        MaskAction::Cancel {
                            session: this.session,
                        },
                        window,
                        cx,
                    );
                    cx.stop_propagation();
                } else if event.keystroke.key.eq_ignore_ascii_case("l")
                    && this.start.is_none()
                    && !event.is_held
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                {
                    this.mode = if this.mode == CaptureMode::Long {
                        CaptureMode::Normal
                    } else {
                        CaptureMode::Long
                    };
                    this.error = None;
                    cx.notify();
                    cx.stop_propagation();
                } else if event.keystroke.key.eq_ignore_ascii_case("r")
                    && this.start.is_none()
                    && !event.is_held
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                {
                    this.mode = if this.mode == CaptureMode::Record {
                        CaptureMode::Normal
                    } else {
                        CaptureMode::Record
                    };
                    this.error = None;
                    cx.notify();
                    cx.stop_propagation();
                } else if this.mode == CaptureMode::Record
                    && this.start.is_none()
                    && !event.is_held
                    && event.keystroke.modifiers == Default::default()
                    && let Some(source) = crate::screen_record::audio_shortcut(&event.keystroke.key)
                {
                    this.toggle_record_audio(source, cx);
                    cx.stop_propagation();
                } else if this.pointer_inside && event.keystroke.key.eq_ignore_ascii_case("c") {
                    cx.write_to_clipboard(ClipboardItem::new_string(this.color()));
                    this.copied = true;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .into_any_element()
    }
}

// Prefer the opposite side at a display edge instead of covering the sampled pixel.
fn inspector_axis(pointer: f32, length: f32, viewport: f32, gap: f32) -> f32 {
    let position = if pointer + gap + length <= viewport {
        pointer + gap
    } else {
        pointer - gap - length
    };
    position.clamp(0., (viewport - length).max(0.))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod image_tile_tests {
    use super::{Arc, RgbaImage, prepare_image};

    #[test]
    fn prepared_canvas_matches_rgba_for_crop_scale_alpha_and_annotations() {
        use rotor_canvas::{
            Annotation, Color, Document, ImagePoint, ImageRect, ImageSize, Renderer, StrokeStyle,
        };
        let rgba = RgbaImage::from_fn(32, 24, |x, y| {
            image::Rgba([x as u8 * 7, y as u8 * 9, 51, (x * y) as u8])
        });
        let view = prepare_image(Arc::new(rgba.clone())).unwrap();
        let mut document = Document::new(
            ImageSize {
                width: 32,
                height: 24,
            },
            ImageRect {
                x: 3,
                y: 4,
                width: 22,
                height: 17,
            },
        )
        .unwrap();
        let renderer = Renderer::without_fonts();
        for annotated in [false, true] {
            if annotated {
                document
                    .add(Annotation::Arrow {
                        start: ImagePoint { x: 5., y: 5. },
                        end: ImagePoint { x: 21., y: 19. },
                        style: StrokeStyle {
                            width: 2.,
                            color: Color([200, 30, 40, 128]),
                        },
                    })
                    .unwrap();
            }
            for output in [
                ImageSize {
                    width: 22,
                    height: 17,
                },
                ImageSize {
                    width: 11,
                    height: 8,
                },
            ] {
                assert_eq!(
                    renderer.render(&view, document.scene(), output).unwrap(),
                    renderer.render(&rgba, document.scene(), output).unwrap()
                );
            }
        }
    }

    #[test]
    fn tall_image_tiles_preserve_every_source_pixel() {
        let source = Arc::new(RgbaImage::from_fn(8, 20_001, |x, y| {
            image::Rgba([x as u8, y as u8, 71, 255])
        }));
        let prepared = prepare_image(source.clone()).unwrap();
        assert_eq!(prepared.tiles.len(), 5);
        let mut rows = 0;
        for tile in prepared.tiles.iter() {
            assert_eq!(tile.y, rows);
            assert!(tile.width <= 4096 && tile.height <= 4096);
            let bytes = tile.render.as_bytes(0).unwrap();
            for y in 0..tile.height {
                for x in 0..tile.width {
                    let [r, g, b, a] = source.get_pixel(tile.x + x, tile.y + y).0;
                    let offset = ((y * tile.width + x) * 4) as usize;
                    assert_eq!(&bytes[offset..offset + 4], &[b, g, r, a]);
                }
            }
            rows += tile.height;
        }
        assert_eq!(rows, source.height());
        assert!(prepared.single_frame().is_none());
        assert_eq!(prepared.retained_pixel_bytes(), source.as_raw().len());
        for y in 0..source.height() {
            assert_eq!(
                image::GenericImageView::get_pixel(&prepared, 3, y),
                *source.get_pixel(3, y)
            );
        }
    }

    #[test]
    fn canvas_reads_across_horizontal_tile_boundary() {
        let source = Arc::new(RgbaImage::from_fn(4101, 3, |x, y| {
            image::Rgba([x as u8, y as u8, 71, 128])
        }));
        let image = prepare_image(source.clone()).unwrap();
        let size = rotor_canvas::ImageSize {
            width: 4101,
            height: 3,
        };
        let scene = rotor_canvas::Scene {
            size,
            crop: rotor_canvas::ImageRect {
                x: 4094,
                y: 1,
                width: 6,
                height: 2,
            },
            annotations: vec![],
        };
        let result = rotor_canvas::Renderer::without_fonts()
            .render(
                &image,
                &scene,
                rotor_canvas::ImageSize {
                    width: 6,
                    height: 2,
                },
            )
            .unwrap();
        assert_eq!(
            result,
            image::imageops::crop_imm(source.as_ref(), 4094, 1, 6, 2).to_image()
        );
    }
}
