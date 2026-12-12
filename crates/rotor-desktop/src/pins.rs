mod snap;

use crate::{ShellState, WindowRole, WindowSlot, WindowView};
use gpui_kit::{component::Root, *};
use raw_window_handle::HasWindowHandle;
use rotor_runtime::{OperationId, PinEvent, RuntimeEvent, ShotterConfig};
use rotor_ui::PreparedImage;
use std::{rc::Rc, sync::Arc};

struct DeferredPin {
    image: PreparedImage,
    config: ShotterConfig,
    id: Option<u32>,
    pending: Option<OperationId>,
    error: Option<String>,
    activate: bool,
}
impl DeferredPin {
    fn complete_creation(
        &mut self,
        request: OperationId,
        result: &Result<rotor_runtime::StoredPin, String>,
    ) {
        if self.pending != Some(request) {
            return;
        }
        self.pending = None;
        match result {
            Ok(stored) => self.id = Some(stored.id),
            Err(error) => {
                self.error = Some(format!(
                    "Pin is not persisted; Save or Copy is still available: {error}"
                ))
            }
        }
    }
}
#[derive(Default)]
pub struct PinWindows {
    next: u64,
    deferred: Vec<DeferredPin>,
    restoring: Option<Task<()>>,
}
pub fn stop(cx: &mut App) {
    let state = cx.global_mut::<ShellState>();
    state.pins.restoring = None;
    state.pins.deferred.clear();
}
pub fn restore_warning(error: String, cx: &mut App) {
    log::warn!("Pin restore: {error}");
    crate::publish_warning(error, cx);
}
fn activate_pin(window: &mut Window) -> Result<(), String> {
    // Hidden GPUI windows retain an initial placement. Applying it on first
    // activation would overwrite the calibrated client bounds (or later moves).
    #[cfg(target_os = "windows")]
    rotor_platform::overlay::activate_window_in_place(
        HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?,
    )?;
    #[cfg(not(target_os = "windows"))]
    window.activate_window();
    Ok(())
}
fn views(cx: &App) -> Vec<(AnyWindowHandle, WeakEntity<rotor_ui::PinView>)> {
    cx.global::<ShellState>()
        .windows
        .values()
        .filter_map(|entry| match &entry.view {
            WindowView::Pin(view) => Some((entry.window, view.clone())),
            _ => None,
        })
        .collect()
}
pub fn final_records(cx: &App) -> Vec<(u32, ShotterConfig)> {
    views(cx)
        .into_iter()
        .filter_map(|(_, view)| {
            view.upgrade()
                .and_then(|view| view.read(cx).shutdown_record())
        })
        .collect()
}
pub fn from_capture(
    image: Arc<image::RgbaImage>,
    prepared: PreparedImage,
    config: ShotterConfig,
    cx: &mut App,
) {
    let (pending, error) = match cx
        .global::<ShellState>()
        .services
        .create_pin(image, config.clone())
    {
        Ok(id) => (Some(id), None),
        Err(error) => (None, Some(error)),
    };
    // Display preparation is complete before submitting persistence. The shell
    // receives completion only after this pending identity has been registered.
    cx.global_mut::<ShellState>()
        .pins
        .deferred
        .push(DeferredPin {
            image: prepared,
            config,
            id: None,
            pending,
            error,
            activate: true,
        });
}
pub fn handle_event(event: &RuntimeEvent, cx: &mut App) {
    // A new capture can delay opening a prepared pin. Resolve its identity here
    // too so a completion arriving before window creation cannot be lost.
    if let RuntimeEvent::Pin(PinEvent::Created { id, result }) = event {
        for pin in &mut cx.global_mut::<ShellState>().pins.deferred {
            pin.complete_creation(*id, result);
        }
    }
    if let RuntimeEvent::Pin(PinEvent::Restored { result, .. }) = event {
        match result {
            Ok(restored) => {
                log::info!(
                    "Restoring {} pins; {} metadata warnings",
                    restored.pins.len(),
                    restored.warnings.len()
                );
                if !restored.warnings.is_empty() {
                    restore_warning(restored.warnings.join("\n"), cx);
                }
                let pins = restored.pins.clone();
                let task = cx.spawn(async move |cx| {
                    if pins.is_empty() {
                        return;
                    }
                    let monitors = cx
                        .background_executor()
                        .spawn(async {
                            rotor_runtime::current_monitor_configs().map_err(|e| e.to_string())
                        })
                        .await;
                    cx.update(|cx| match monitors {
                        Ok(monitors)
                            if cx
                                .global::<ShellState>()
                                .capture
                                .session
                                .generation()
                                .is_none() =>
                        {
                            cx.global_mut::<ShellState>().monitors = monitors
                        }
                        Err(error) => restore_warning(error, cx),
                        _ => {}
                    });
                    for source in pins {
                        let id = source.id;
                        let prepared = cx
                            .background_executor()
                            .spawn(async move {
                                let pin = source.decode()?;
                                Ok::<_, String>(DeferredPin {
                                    image: rotor_ui::prepare_image(pin.image)?,
                                    config: pin.config,
                                    id: Some(id),
                                    pending: None,
                                    error: None,
                                    activate: false,
                                })
                            })
                            .await;
                        cx.update(|cx| match prepared {
                            Ok(pin) => {
                                cx.global_mut::<ShellState>().pins.deferred.push(pin);
                                drain_deferred(cx);
                            }
                            Err(error) => restore_warning(format!("Pin {id}: {error}"), cx),
                        });
                    }
                });
                cx.global_mut::<ShellState>().pins.restoring = Some(task);
            }
            Err(error) => restore_warning(error.clone(), cx),
        }
    }
    for (handle, view) in views(cx) {
        if !view
            .upgrade()
            .is_some_and(|pin| pin.read(cx).accepts_event(event))
        {
            continue;
        }
        let _ = handle.update(cx, |_, window, cx| {
            let _ = view.update(cx, |view, cx| view.handle_event(event, window, cx));
        });
    }
}
pub fn drain_deferred(cx: &mut App) {
    if cx
        .global::<ShellState>()
        .capture
        .session
        .generation()
        .is_some()
    {
        return;
    }
    let deferred = std::mem::take(&mut cx.global_mut::<ShellState>().pins.deferred);
    if deferred.is_empty() {
        return;
    }
    let mut opened: std::collections::HashSet<_> = views(cx)
        .into_iter()
        .filter_map(|(_, v)| v.upgrade()?.read(cx).persisted_id())
        .collect();
    for pin in deferred {
        if pin.id.is_some_and(|id| !opened.insert(id)) {
            continue;
        }
        let visible = !pin.config.minimized;
        let activate = pin.activate;
        match open(pin, cx) {
            Ok(handle) if visible => {
                let _ = handle.update(cx, |_, window, _| {
                    if let Err(error) = crate::capture::show(window) {
                        log::warn!("Could not show restored pin: {error}");
                    }
                    if activate && let Err(error) = activate_pin(window) {
                        log::warn!("Could not activate pin: {error}");
                    }
                });
            }
            Ok(handle) => {
                // enable_pin_taskbar/enable_pin_minimization already gave the
                // window a taskbar or Dock entry to be restored from.
                let _ = handle.update(cx, |_, window, _| window.minimize_window());
            }
            Err(error) if activate => crate::capture::report(error, cx),
            Err(error) => restore_warning(error, cx),
        }
    }
}
fn open(pin: DeferredPin, cx: &mut App) -> Result<AnyWindowHandle, String> {
    let DeferredPin {
        image,
        mut config,
        id,
        pending,
        error,
        ..
    } = pin;
    let preferred = config
        .mask_label
        .strip_prefix("ssmask-")
        .and_then(|id| id.parse::<u32>().ok());
    let saved_x = config.monitor_pos.0 as i64 + config.rect.0 as i64 + config.offset.0 as i64;
    let saved_y = config.monitor_pos.1 as i64 + config.rect.1 as i64 + config.offset.1 as i64;
    let displays = cx.displays();
    let state = cx.global::<ShellState>();
    let contains = |monitor: &&rotor_runtime::MonitorConfig| {
        displays
            .iter()
            .find(|display| u64::from(display.id()) as u32 == monitor.id)
            .is_some_and(|display| {
                let point = point(
                    px(saved_x as f32 / monitor.scale_factor),
                    px(saved_y as f32 / monitor.scale_factor),
                );
                display.bounds().contains(&point)
            })
    };
    let primary = cx
        .primary_display()
        .map(|display| u64::from(display.id()) as u32);
    let monitor = state
        .monitors
        .iter()
        .filter(contains)
        .find(|monitor| Some(monitor.id) == preferred)
        .or_else(|| state.monitors.iter().find(contains))
        .or_else(|| {
            state
                .monitors
                .iter()
                .find(|monitor| Some(monitor.id) == preferred)
        })
        .or_else(|| {
            state
                .monitors
                .iter()
                .find(|monitor| Some(monitor.id) == primary)
        })
        .or_else(|| state.monitors.first())
        .cloned()
        .ok_or("No display is available for this pin")?;
    let display = displays
        .iter()
        .find(|display| u64::from(display.id()) as u32 == monitor.id)
        .ok_or("Pin display is no longer available")?;
    let scale = monitor.scale_factor;
    if !scale.is_finite() || scale <= 0. {
        return Err("Invalid pin display scale".into());
    }
    let content_scale = state
        .monitors
        .iter()
        .find(|source| {
            (source.x, source.y) == config.monitor_pos
                && (source.width, source.height) == config.monitor_size
        })
        .map(|source| source.scale_factor)
        .filter(|scale| scale.is_finite() && *scale > 0.)
        .unwrap_or(scale);
    let (_, _, width, height) =
        rotor_runtime::pin_source_crop(&config, image.width(), image.height())?;
    let maximum_zoom = (8192. / width.max(height) as f32 * content_scale / scale * 100.)
        .floor()
        .clamp(1., 500.) as u32;
    config.zoom_factor = config.zoom_factor.clamp(5.min(maximum_zoom), maximum_zoom);
    config.mask_label = format!("ssmask-{}", monitor.id);
    let dimensions = size(
        px(
            (width as f32 * config.zoom_factor as f32 / 100. / content_scale)
                .round()
                .max(1.),
        ),
        px(
            (height as f32 * config.zoom_factor as f32 / 100. / content_scale)
                .round()
                .max(1.),
        ),
    );
    let position = point(px(saved_x as f32 / scale), px(saved_y as f32 / scale));
    let work = display.visible_bounds();
    let position = point(
        position
            .x
            .max(work.left())
            .min((work.right() - dimensions.width).max(work.left())),
        position
            .y
            .max(work.top())
            .min((work.bottom() - dimensions.height).max(work.top())),
    );
    config.offset = (
        i32::try_from(
            (position.x.as_f32() as f64 * scale as f64).round() as i64
                - config.monitor_pos.0 as i64
                - config.rect.0 as i64,
        )
        .map_err(|_| "Pin X position overflows its record")?,
        i32::try_from(
            (position.y.as_f32() as f64 * scale as f64).round() as i64
                - config.monitor_pos.1 as i64
                - config.rect.1 as i64,
        )
        .map_err(|_| "Pin Y position overflows its record")?,
    );
    let token = cx
        .global::<ShellState>()
        .pins
        .next
        .checked_add(1)
        .ok_or("Pin window ID space exhausted")?;
    cx.global_mut::<ShellState>().pins.next = token;
    let services = cx.global::<ShellState>().services.clone();
    let reader: rotor_ui::PinPositionReader = Rc::new(|window| {
        #[cfg(target_os = "windows")]
        {
            rotor_platform::overlay::client_origin(HasWindowHandle::window_handle(window).ok()?)
                .ok()
        }
        #[cfg(not(target_os = "windows"))]
        {
            let point = window.inner_window_bounds().get_bounds().origin;
            let scale = window.scale_factor();
            Some((
                (point.x.as_f32() * scale).round() as i32,
                (point.y.as_f32() * scale).round() as i32,
            ))
        }
    });
    let bounds_setter: rotor_ui::PinBoundsSetter = Rc::new(|window, bounds| {
        rotor_platform::overlay::set_client_bounds(
            HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?,
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            window.scale_factor(),
        )
    });
    let pointer: rotor_ui::PinPointerCapture = Rc::new(|window, capture| {
        rotor_platform::overlay::pointer_capture(
            HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?,
            capture,
        )
    });
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(position, dimensions))),
                display_id: Some(display.id()),
                titlebar: None,
                // macOS keeps a native titlebar hit region even when hidden.
                // The pin owns edge cropping and movement; AppKit must not
                // consume the same top-edge gesture as a native window drag.
                app_owns_titlebar_drag: true,
                kind: WindowKind::PopUp,
                is_resizable: false,
                show: false,
                focus: false,
                window_background: WindowBackgroundAppearance::Transparent,
                window_min_size: Some(size(px(1.), px(1.))),
                app_id: Some(rotor_common::native_app::IDENTIFIER.into()),
                ..Default::default()
            },
            |window, cx| {
                if let Err(error) = HasWindowHandle::window_handle(window)
                    .map_err(|error| error.to_string())
                    .and_then(|handle| {
                        rotor_platform::overlay::enable_pin_minimization(handle)?;
                        rotor_platform::overlay::disable_window_rounding(handle)
                    })
                {
                    log::warn!("Could not configure native pin window: {error}");
                }
                let view = cx.new(|cx| {
                    rotor_ui::PinView::new(
                        services,
                        rotor_ui::PinInit {
                            image,
                            config,
                            id,
                            pending,
                            error,
                            position: reader,
                            activate: Rc::new(activate_pin),
                            minimized: Rc::new(|window| {
                                rotor_platform::overlay::window_minimized(
                                    HasWindowHandle::window_handle(window).ok()?,
                                )
                            }),
                            content_scale,
                            bounds: bounds_setter,
                            snap_move: Rc::new(move |window, bounds, cx| {
                                snap_move(token, window, bounds, cx)
                            }),
                            pointer,
                            cursor: Rc::new(|window| {
                                rotor_platform::overlay::screen_cursor_position(
                                    window.scale_factor(),
                                )
                            }),
                        },
                        window,
                        cx,
                    )
                });
                let closing = view.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    let _ = closing.update(cx, |view, cx| view.close(window, cx));
                    false
                });
                cx.global_mut::<ShellState>().windows.insert(
                    WindowRole::Pin(token),
                    WindowSlot {
                        window: Window::window_handle(window),
                        view: WindowView::Pin(view.downgrade()),
                        _appearance: None,
                    },
                );
                cx.new(|cx| Root::new(view, window, cx))
            },
        )
        .map_err(|error| error.to_string())?;
    #[cfg(target_os = "windows")]
    let fitted = handle
        .update(cx, |_, window, _| {
            rotor_platform::overlay::disable_window_animation(
                HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?,
            )?;
            rotor_platform::overlay::enable_pin_taskbar(
                HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?,
            )?;
            rotor_platform::overlay::fit_client_bounds(
                HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?,
                (position.x.as_f32() * scale).round() as i32,
                (position.y.as_f32() * scale).round() as i32,
                (dimensions.width.as_f32() * scale).round().max(1.) as u32,
                (dimensions.height.as_f32() * scale).round().max(1.) as u32,
            )
        })
        .map_err(|error| error.to_string())
        .and_then(|result| result);
    #[cfg(target_os = "windows")]
    if let Err(error) = fitted {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        return Err(error);
    }
    if id.is_some()
        && let Some(view) = cx
            .global::<ShellState>()
            .windows
            .get(&WindowRole::Pin(token))
            .and_then(|entry| match &entry.view {
                WindowView::Pin(view) => Some(view.clone()),
                _ => None,
            })
    {
        let _ = view.update(cx, |view, cx| view.persist_geometry(cx));
    }
    Ok(*handle)
}

fn snap_move(
    token: u64,
    window: &Window,
    bounds: rotor_ui::PinBounds,
    cx: &mut App,
) -> rotor_ui::PinBounds {
    let handles: Vec<_> = cx
        .global::<ShellState>()
        .windows
        .iter()
        .filter_map(|(role, slot)| match role {
            WindowRole::Pin(other) if *other != token => Some(slot.window),
            _ => None,
        })
        .collect();
    let scale = window.scale_factor();
    let targets: Vec<_> = handles
        .into_iter()
        .filter_map(|handle| {
            handle
                .update(cx, |_, window, _| {
                    let handle = HasWindowHandle::window_handle(window).ok()?;
                    if rotor_platform::overlay::window_minimized(handle) != Some(false) {
                        return None;
                    }
                    let (x, y, width, height) =
                        rotor_platform::overlay::client_bounds(handle, scale).ok()?;
                    Some(rotor_ui::PinBounds {
                        x,
                        y,
                        width,
                        height,
                    })
                })
                .ok()
                .flatten()
        })
        .collect();
    snap::snap(bounds, &targets, (6. * scale).round().max(1.) as i64)
}

#[cfg(test)]
mod tests {
    use super::DeferredPin;
    use rotor_runtime::{OperationId, ShotterConfig};
    use std::sync::Arc;

    #[test]
    fn deferred_pin_handles_early_creation_and_preserves_pixels_on_failure() {
        let image = Arc::new(image::RgbaImage::from_pixel(
            2,
            3,
            image::Rgba([20, 40, 60, 128]),
        ));
        let config = ShotterConfig {
            annotations: Vec::new(),
            monitor_pos: (0, 0),
            monitor_size: (2, 3),
            rect: (0, 0, 2, 3),
            image_rect: (0, 0, 2, 3),
            offset: (0, 0),
            zoom_factor: 100,
            mask_label: "synthetic".into(),
            minimized: false,
        };
        let stored = rotor_runtime::StoredPin {
            id: 7,
            image: image.clone(),
            config: config.clone(),
        };
        for result in [Ok(stored), Err("synthetic disk failure".into())] {
            let mut pin = DeferredPin {
                image: rotor_ui::prepare_image(image.clone()).unwrap(),
                config: config.clone(),
                id: None,
                pending: Some(OperationId(9)),
                error: None,
                activate: true,
            };
            let allocation = pin
                .image
                .single_frame()
                .unwrap()
                .as_bytes(0)
                .unwrap()
                .as_ptr();
            pin.complete_creation(OperationId(8), &result);
            assert_eq!(pin.pending, Some(OperationId(9)));
            pin.complete_creation(OperationId(9), &result);
            assert!(pin.pending.is_none());
            assert_eq!(pin.id, result.as_ref().ok().map(|pin| pin.id));
            assert_eq!(pin.error.is_some(), result.is_err());
            assert_eq!(
                pin.image
                    .single_frame()
                    .unwrap()
                    .as_bytes(0)
                    .unwrap()
                    .as_ptr(),
                allocation
            );
            pin.complete_creation(OperationId(9), &Err("late duplicate".into()));
            assert!(
                !pin.error
                    .as_ref()
                    .is_some_and(|error| error.contains("late duplicate"))
            );
        }
    }
}
