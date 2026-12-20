use super::{choose_rectangle, prepare_capture, prepare_image};
use image::RgbaImage;
use rotor_canvas::ImageRect;
use rotor_runtime::{CaptureBundle, MonitorConfig};
use std::{cell::RefCell, rc::Rc, sync::Arc};

fn mask_fixture(
    windows: Vec<(i32, ImageRect)>,
    recorded: Rc<RefCell<Vec<super::MaskAction>>>,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<super::MaskView>,
) -> super::MaskView {
    use super::*;
    let capture = Arc::new(PreparedCapture {
        monitor: MonitorConfig {
            id: 1,
            x: 0,
            y: 0,
            width: 400,
            height: 400,
            scale_factor: 1.,
        },
        image: PreparedScreenshot::new(rotor_runtime::BgraCapture {
            width: 400,
            height: 400,
            bytes: vec![0; 400 * 400 * 4],
        })
        .unwrap(),
        windows,
    });
    MaskView::new(
        7,
        capture,
        Rc::new(move |action, _, _| recorded.borrow_mut().push(action)),
        Locale::English,
        window,
        cx,
    )
}

#[gpui::test]
fn selection_errors_wait_for_mouse_up_and_stay_in_their_session(cx: &mut gpui::TestAppContext) {
    use super::*;
    cx.update(gpui_kit::component::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut mask = mask_fixture(vec![], Default::default(), window, cx);
        let weak = cx.entity().downgrade();
        mask.callback = Rc::new(move |action, _, cx| {
            if let MaskAction::Choose { session, .. } = action {
                MaskView::defer_error(weak.clone(), session, "too small".into(), cx);
            }
        });
        mask
    });
    cx.simulate_resize(size(px(400.), px(400.)));
    view.update(cx, |mask, cx| {
        mask.armed = true;
        mask.mode = CaptureMode::Record;
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_mouse_down(
        point(px(80.), px(80.)),
        MouseButton::Left,
        Default::default(),
    );
    cx.simulate_mouse_up(
        point(px(88.), px(88.)),
        MouseButton::Left,
        Default::default(),
    );
    view.update(cx, |mask, cx| {
        assert_eq!(mask.error.as_deref(), Some("too small"));
        assert!(mask.start.is_none());
        MaskView::defer_error(cx.entity().downgrade(), mask.session, "stale".into(), cx);
        mask.reset(8, mask.capture.clone(), mask.locale, mask.audio, cx);
    });
    view.read_with(cx, |mask, _| assert!(mask.error.is_none()));
}

#[gpui::test]
fn mode_shortcuts_keep_stationary_pointer_and_selection(cx: &mut gpui::TestAppContext) {
    use super::*;
    cx.update(gpui_kit::component::init);
    let rect = ImageRect {
        x: 40,
        y: 50,
        width: 200,
        height: 150,
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        let view = mask_fixture(vec![(0, rect)], Default::default(), window, cx);
        view.focus(window, cx);
        view
    });
    cx.simulate_resize(size(px(400.), px(400.)));
    view.update(cx, |view, _| view.armed = true);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_mouse_move(point(px(80.), px(80.)), None, Default::default());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let pointer = view.read_with(cx, |view, _| {
        assert!(view.pointer_inside);
        assert_eq!(view.selected(), Some(rect));
        view.point
    });
    for (key, mode) in [
        ("l", CaptureMode::Long),
        ("r", CaptureMode::Record),
        ("r", CaptureMode::Normal),
    ] {
        cx.simulate_keystrokes(key);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.read_with(cx, |view, _| {
            assert_eq!(view.mode, mode);
            assert!(view.pointer_inside);
            assert_eq!(view.point, pointer);
            assert_eq!(view.selected(), Some(rect));
        });
    }
    cx.simulate_mouse_move(point(px(-1.), px(80.)), None, Default::default());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    view.read_with(cx, |view, _| assert!(!view.pointer_inside));
}

#[gpui::test]
fn long_capture_key_routes_selection_and_reset_restores_normal_mode(cx: &mut gpui::TestAppContext) {
    use super::*;
    cx.update(gpui_kit::component::init);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let recorded = actions.clone();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let view = mask_fixture(vec![], recorded, window, cx);
        view.focus(window, cx);
        view
    });
    cx.simulate_resize(size(px(400.), px(400.)));
    view.update(cx, |view, cx| {
        view.armed = true;
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_keystrokes("ctrl-l");
    view.read_with(cx, |view, _| assert_eq!(view.mode, CaptureMode::Normal));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let hint = cx.debug_bounds("screenshot-selection-hint").unwrap();
    assert_eq!(hint.left(), px(16.));
    assert_eq!(hint.bottom(), px(384.));
    assert!(hint.right() <= px(384.));
    // The former mode-button area now lets selection gestures through.
    cx.simulate_mouse_down(
        point(px(60.), px(365.)),
        MouseButton::Left,
        Default::default(),
    );
    view.read_with(cx, |view, _| {
        assert!(view.start.is_some());
        assert_eq!(view.mode, CaptureMode::Normal);
    });
    cx.simulate_mouse_up(
        point(px(60.), px(365.)),
        MouseButton::Left,
        Default::default(),
    );
    cx.simulate_keystrokes("l");
    view.read_with(cx, |view, _| assert_eq!(view.mode, CaptureMode::Long));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let hint = cx.debug_bounds("long-selection-hint").unwrap();
    assert_eq!(hint.left(), px(16.));
    assert_eq!(hint.bottom(), px(384.));
    assert!(hint.right() <= px(384.));
    cx.simulate_keystrokes("r");
    view.read_with(cx, |view, _| assert_eq!(view.mode, CaptureMode::Record));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("record-selection-hint").is_some());
    cx.simulate_keystrokes("r");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("record-selection-hint").is_none());
    view.read_with(cx, |view, _| assert_eq!(view.mode, CaptureMode::Normal));
    cx.simulate_keystrokes("l");
    view.read_with(cx, |view, _| assert_eq!(view.mode, CaptureMode::Long));
    cx.simulate_mouse_down(
        point(px(80.), px(100.)),
        MouseButton::Left,
        Default::default(),
    );
    cx.simulate_mouse_up(
        point(px(280.), px(300.)),
        MouseButton::Left,
        Default::default(),
    );
    assert!(actions.borrow().iter().any(|action| matches!(
        action,
        MaskAction::Choose {
            session: 7,
            mode: CaptureMode::Long,
            ..
        }
    )));
    cx.simulate_keystrokes("r");
    view.read_with(cx, |view, _| assert_eq!(view.mode, CaptureMode::Record));
    cx.simulate_mouse_down(
        point(px(80.), px(100.)),
        MouseButton::Left,
        Default::default(),
    );
    cx.simulate_mouse_up(
        point(px(280.), px(300.)),
        MouseButton::Left,
        Default::default(),
    );
    assert!(actions.borrow().iter().any(|action| matches!(
        action,
        MaskAction::Choose {
            session: 7,
            mode: CaptureMode::Record,
            ..
        }
    )));
    view.update(cx, |view, cx| {
        view.reset(
            8,
            view.capture.clone(),
            Locale::English,
            AudioSources::default(),
            cx,
        )
    });
    view.read_with(cx, |view, _| {
        assert_eq!(view.mode, CaptureMode::Normal);
        assert!(!view.armed);
    });
}
#[cfg(target_os = "windows")]
#[gpui::test]
fn drag_releases_cursor_even_when_no_selection_is_created(cx: &mut gpui::TestAppContext) {
    use super::*;

    cx.update(gpui_kit::component::init);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let recorded = actions.clone();
    let (view, cx) =
        cx.add_window_view(|window, cx| mask_fixture(Vec::new(), recorded, window, cx));
    cx.simulate_resize(size(px(400.), px(400.)));
    view.update(cx, |view, cx| {
        view.armed = true;
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let position = point(px(40.), px(40.));
    cx.simulate_mouse_down(position, MouseButton::Left, Default::default());
    view.read_with(cx, |view, _| assert!(view.start.is_some()));
    cx.simulate_mouse_up(position, MouseButton::Left, Default::default());
    view.read_with(cx, |view, _| assert!(view.start.is_none()));
    // A mouse-up without a started drag must not report a stale release.
    cx.simulate_mouse_up(position, MouseButton::Left, Default::default());
    let actions = actions.borrow();
    let drags: Vec<_> = actions
        .iter()
        .filter_map(|action| match action {
            MaskAction::Drag {
                session,
                monitor,
                active,
            } => Some((*session, *monitor, *active)),
            _ => None,
        })
        .collect();
    assert_eq!(drags, [(7, 1, true), (7, 1, false)]);
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, MaskAction::Choose { .. }))
    );
}

#[gpui::test]
fn thin_drags_keep_their_rectangle_and_degenerate_ones_fall_back(cx: &mut gpui::TestAppContext) {
    use super::*;

    cx.update(gpui_kit::component::init);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let recorded = actions.clone();
    let full = ImageRect {
        x: 0,
        y: 0,
        width: 400,
        height: 400,
    };
    let (view, cx) =
        cx.add_window_view(|window, cx| mask_fixture(vec![(0, full)], recorded, window, cx));
    cx.simulate_resize(size(px(400.), px(400.)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let chosen = |actions: &RefCell<Vec<MaskAction>>| {
        actions
            .borrow()
            .iter()
            .filter_map(|action| match action {
                MaskAction::Choose { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // The capture is sized in physical pixels, so drive the pointer with
    // logical positions that land on the intended image coordinates.
    let scale = cx.update(|window, _| window.scale_factor());
    let at = |x: f32, y: f32| point(px(x / scale), px(y / scale));
    // Wide but only two pixels tall: still a drag, not a click.
    view.update(cx, |view, cx| {
        view.armed = true;
        cx.notify();
    });
    let start = at(40., 40.);
    cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
    cx.simulate_mouse_up(at(340., 42.), MouseButton::Left, Default::default());
    assert_eq!(
        chosen(&actions),
        [ImageRect {
            x: 40,
            y: 40,
            width: 300,
            height: 2,
        }]
    );
    // Zero height cannot form a rectangle; use the click target instead.
    view.update(cx, |view, cx| {
        view.armed = true;
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
    cx.simulate_mouse_up(at(340., 40.), MouseButton::Left, Default::default());
    assert_eq!(chosen(&actions).last(), Some(&full));
    // A one-pixel-wide selection with area 16 must remain selectable.
    view.update(cx, |view, cx| {
        view.armed = true;
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
    cx.simulate_mouse_up(at(41., 56.), MouseButton::Left, Default::default());
    assert_eq!(chosen(&actions).len(), 3);
    assert_eq!(
        chosen(&actions).last(),
        Some(&ImageRect {
            x: 40,
            y: 40,
            width: 1,
            height: 16,
        })
    );
    // A stationary click still selects the detected window.
    view.update(cx, |view, cx| {
        view.armed = true;
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
    cx.simulate_mouse_up(start, MouseButton::Left, Default::default());
    assert_eq!(chosen(&actions).len(), 4);
    assert_eq!(chosen(&actions).last(), Some(&full));
    for (width, height, accepted) in [(4., 4., true), (2., 8., true), (3., 5., false)] {
        view.update(cx, |view, cx| {
            view.armed = true;
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(
            at(40. + width, 40. + height),
            MouseButton::Left,
            Default::default(),
        );
        let expected = if accepted {
            ImageRect {
                x: 40,
                y: 40,
                width: width as u32,
                height: height as u32,
            }
        } else {
            full
        };
        assert_eq!(chosen(&actions).last(), Some(&expected));
    }
}

#[test]
fn bgra_capture_moves_into_render_storage_and_converts_only_on_demand() {
    let bytes = vec![50, 100, 200, 255, 3, 2, 1, 128];
    let allocation = bytes.as_ptr();
    let prepared = super::PreparedScreenshot::new(rotor_runtime::BgraCapture {
        width: 2,
        height: 1,
        bytes,
    })
    .unwrap();
    assert_eq!(prepared.render.as_bytes(0).unwrap().as_ptr(), allocation);
    assert_eq!(prepared.pixel(0, 0), [200, 100, 50, 255]);
    assert_eq!(prepared.pixel(1, 0), [1, 2, 3, 128]);
    let rgba = prepared
        .crop_rgba(ImageRect {
            x: 1,
            y: 0,
            width: 1,
            height: 1,
        })
        .unwrap();
    assert_eq!(rgba.as_raw(), &[1, 2, 3, 128]);
    assert_eq!(
        prepared.render.as_bytes(0).unwrap(),
        &[50, 100, 200, 255, 3, 2, 1, 128]
    );
}

#[test]
fn malformed_capture_buffers_are_rejected() {
    for (width, height, bytes) in [(0, 1, vec![]), (2, 1, vec![0; 4]), (1, 1, vec![0; 8])] {
        assert!(
            super::PreparedScreenshot::new(rotor_runtime::BgraCapture {
                width,
                height,
                bytes,
            })
            .is_err()
        );
    }
}

#[test]
fn capture_crop_preserves_rows_and_rejects_invalid_bounds() {
    let prepared = super::PreparedScreenshot::new(rotor_runtime::BgraCapture {
        width: 2,
        height: 2,
        bytes: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
    })
    .unwrap();
    let rect = ImageRect {
        x: 1,
        y: 0,
        width: 1,
        height: 2,
    };
    assert_eq!(
        prepared.crop_rgba(rect).unwrap().as_raw(),
        &[7, 6, 5, 8, 15, 14, 13, 16]
    );
    for invalid in [
        ImageRect { width: 0, ..rect },
        ImageRect { x: 2, ..rect },
        ImageRect { y: 1, ..rect },
        ImageRect {
            x: u32::MAX,
            ..rect
        },
    ] {
        assert!(prepared.crop_rgba(invalid).is_err());
    }
}

#[test]
fn inspector_stays_on_screen_and_away_from_edge_pixels() {
    for (length, gap) in [
        (super::INSPECTOR_WIDTH, 20.),
        (super::INSPECTOR_HEIGHT, 24.),
    ] {
        for viewport in [600., 1080., 1440.] {
            for pointer in [0., 1., viewport / 2., viewport - 1., viewport] {
                let start = super::inspector_axis(pointer, length, viewport, gap);
                assert!(start >= 0. && start + length <= viewport);
                assert!(pointer < start || pointer > start + length);
            }
        }
        assert_eq!(super::inspector_axis(40., length, 80., gap), 0.);
    }
}
#[test]
fn selection_and_preparation_cancel_without_changing_shared_pixels() {
    let prepared = super::PreparedScreenshot::new(rotor_runtime::BgraCapture {
        width: 16,
        height: 8,
        bytes: vec![128; 16 * 8 * 4],
    })
    .unwrap();
    let checks = std::cell::Cell::new(0);
    let cancelled = || {
        checks.set(checks.get() + 1);
        checks.get() >= 3
    };
    assert!(
        prepared
            .crop_rgba_cancellable(
                ImageRect {
                    x: 0,
                    y: 0,
                    width: 16,
                    height: 8
                },
                cancelled
            )
            .is_err()
    );
    assert_eq!(checks.get(), 3);
    let source = Arc::new(RgbaImage::from_pixel(16, 8, image::Rgba([20, 40, 60, 128])));
    checks.set(0);
    assert!(super::prepare_image_cancellable(source.clone(), cancelled).is_err());
    assert_eq!(checks.get(), 3);
    assert!(source.pixels().all(|pixel| pixel.0 == [20, 40, 60, 128]));
    assert_eq!(Arc::strong_count(&source), 1);
}

#[test]
fn owned_pin_reuses_pixels_and_shared_pin_does_not_retain_rgba() {
    let original = RgbaImage::from_pixel(4, 3, image::Rgba([19, 37, 71, 128]));
    let pointer = original.as_raw().as_ptr();
    let prepared = prepare_image(Arc::new(original)).unwrap();
    assert_eq!(
        prepared
            .single_frame()
            .unwrap()
            .as_bytes(0)
            .unwrap()
            .as_ptr(),
        pointer
    );
    assert_eq!((prepared.width(), prepared.height()), (4, 3));
    assert_eq!(
        &prepared.single_frame().unwrap().as_bytes(0).unwrap()[..4],
        &[71, 37, 19, 128]
    );

    let shared = Arc::new(RgbaImage::new(4, 3));
    let prepared = prepare_image(shared.clone()).unwrap();
    assert_eq!(Arc::strong_count(&shared), 1);
    assert_ne!(
        prepared
            .single_frame()
            .unwrap()
            .as_bytes(0)
            .unwrap()
            .as_ptr(),
        shared.as_raw().as_ptr()
    );
}

#[test]
fn native_upload_is_straight_bgra_without_mutating_export_pixels() {
    let source = Arc::new(RgbaImage::from_pixel(
        2,
        1,
        image::Rgba([200, 100, 50, 128]),
    ));
    let prepared = prepare_image(source.clone()).unwrap();
    assert_eq!(
        prepared.single_frame().unwrap().as_bytes(0).unwrap(),
        &[50, 100, 200, 128, 50, 100, 200, 128]
    );
    assert_eq!(source.get_pixel(0, 0).0, [200, 100, 50, 128]);
}
#[test]
fn auto_window_bounds_are_clipped_in_negative_desktop_coordinates() {
    let prepared = prepare_capture(CaptureBundle {
        monitors: vec![rotor_runtime::CapturedMonitor {
            monitor: MonitorConfig {
                id: 1,
                x: -100,
                y: 0,
                width: 4,
                height: 4,
                scale_factor: 2.,
            },
            image: rotor_runtime::BgraCapture {
                width: 4,
                height: 4,
                bytes: vec![0; 4 * 4 * 4],
            },
        }],
        windows: vec![(-99, 1, 2, 4, 4)],
    })
    .unwrap();
    assert_eq!(
        prepared[0].windows,
        vec![(
            2,
            ImageRect {
                x: if cfg!(target_os = "macos") { 2 } else { 1 },
                y: if cfg!(target_os = "macos") { 2 } else { 1 },
                width: if cfg!(target_os = "macos") { 2 } else { 3 },
                height: if cfg!(target_os = "macos") { 2 } else { 3 }
            }
        )]
    );
}

#[cfg(target_os = "macos")]
#[test]
fn window_crossing_mixed_scale_displays_uses_each_capture_scale() {
    let prepared = prepare_capture(CaptureBundle {
        monitors: [(-4, 1., 4), (0, 2., 8)]
            .into_iter()
            .enumerate()
            .map(
                |(id, (x, scale_factor, width))| rotor_runtime::CapturedMonitor {
                    monitor: MonitorConfig {
                        id: id as u32,
                        x,
                        y: -2,
                        width,
                        height: width,
                        scale_factor,
                    },
                    image: rotor_runtime::BgraCapture {
                        width,
                        height: width,
                        bytes: vec![0; (width * width * 4) as usize],
                    },
                },
            )
            .collect(),
        windows: vec![(-2, -1, 7, 4, 2)],
    })
    .unwrap();
    assert_eq!(
        prepared[0].windows,
        vec![(
            7,
            ImageRect {
                x: 2,
                y: 1,
                width: 2,
                height: 2
            }
        )]
    );
    assert_eq!(
        prepared[1].windows,
        vec![(
            7,
            ImageRect {
                x: 0,
                y: 2,
                width: 4,
                height: 4
            }
        )]
    );
}

#[test]
fn image_contours_can_refine_the_frontmost_window() {
    let background = ImageRect {
        x: 0,
        y: 0,
        width: 100,
        height: 100,
    };
    let foreground = ImageRect {
        x: 10,
        y: 10,
        width: 80,
        height: 80,
    };
    let contour = ImageRect {
        x: 20,
        y: 20,
        width: 20,
        height: 20,
    };
    let point = rotor_canvas::ImagePoint { x: 25., y: 25. };
    assert_eq!(
        choose_rectangle(point, [(1, background), (2, foreground)].into_iter()),
        Some(foreground)
    );
    assert_eq!(
        choose_rectangle(
            point,
            [(1, background), (2, foreground), (-1, contour)].into_iter()
        ),
        Some(contour)
    );
}

#[gpui::test]
fn audio_controls_do_not_start_a_drag_and_follow_the_record_selection(
    cx: &mut gpui::TestAppContext,
) {
    use super::*;
    cx.update(gpui_kit::component::init);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let recorded = actions.clone();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let view = mask_fixture(vec![], recorded, window, cx);
        view.focus(window, cx);
        view
    });
    cx.simulate_resize(size(px(400.), px(400.)));
    view.update(cx, |view, cx| {
        view.armed = true;
        cx.notify();
    });
    cx.simulate_keystrokes("r s");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let mic = cx.debug_bounds("select-record-mic").unwrap().center();
    cx.simulate_mouse_down(mic, MouseButton::Left, Default::default());
    cx.simulate_mouse_up(mic, MouseButton::Left, Default::default());
    view.read_with(cx, |view, _| {
        assert!(view.start.is_none());
        assert!(view.audio.system && view.audio.microphone);
    });
    cx.simulate_mouse_down(
        point(px(40.), px(40.)),
        MouseButton::Left,
        Default::default(),
    );
    cx.simulate_mouse_up(
        point(px(140.), px(140.)),
        MouseButton::Left,
        Default::default(),
    );
    assert!(actions.borrow().iter().any(|a| matches!(
        a,
        MaskAction::Choose {
            mode: CaptureMode::Record,
            audio: AudioSources {
                system: true,
                microphone: true
            },
            ..
        }
    )));
}
