use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
};

fn create(config: ConfigService) -> (Services, Receiver<RuntimeEvent>) {
    Services::new(
        Arc::new(Mutex::new(config)),
        None,
        ServiceOptions { index_files: false },
    )
    .unwrap()
}

#[test]
fn ocr_queue_is_bounded_isolated_and_skips_cancelled_work() {
    let directory = tempfile::tempdir().unwrap();
    let (services, events) = create(ConfigService::load_from(directory.path()).unwrap());
    let (started, starts) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let event = |id, result| RuntimeEvent::OcrFinished {
        id,
        pin_id: 8,
        revision: 3,
        result,
    };
    let first = services
        .spawn_ocr_job(
            crate::CancellationFlag::default(),
            move || {
                started.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(Vec::new())
            },
            event,
        )
        .unwrap();
    starts.recv_timeout(Duration::from_secs(5)).unwrap();
    let executed = Arc::new(AtomicU64::new(0));
    let mut cancellations = Vec::new();
    for _ in 1..BACKGROUND_LIMIT {
        let cancellation = crate::Cancellation::default();
        let executed = executed.clone();
        services
            .spawn_ocr_job(
                cancellation.flag(),
                move || {
                    executed.fetch_add(1, Ordering::Relaxed);
                    Ok(Vec::new())
                },
                event,
            )
            .unwrap();
        cancellations.push(cancellation);
    }
    assert!(services
        .spawn_ocr_job(crate::CancellationFlag::default(), || Ok(Vec::new()), event)
        .is_err());
    assert_eq!(executed.load(Ordering::Relaxed), 0);
    let normal = services
        .slots
        .clone()
        .try_acquire_many_owned(BACKGROUND_LIMIT as u32)
        .unwrap();
    drop(normal);
    drop(cancellations);
    // Cancelled requests release images and queue capacity even while native
    // inference is still blocked; they need not wait for the running request.
    services.runtime().block_on(async {
        let _cancelled_slots = tokio::time::timeout(
            Duration::from_secs(3),
            services
                .ocr_slots
                .clone()
                .acquire_many_owned((BACKGROUND_LIMIT - 1) as u32),
        )
        .await
        .unwrap()
        .unwrap();
    });
    release.send(()).unwrap();
    services.runtime().block_on(async {
        let _all = tokio::time::timeout(Duration::from_secs(5), services.ocr_slots.clone().acquire_many_owned(BACKGROUND_LIMIT as u32)).await.unwrap().unwrap();
        assert!(matches!(tokio::time::timeout(Duration::from_secs(5), events.recv()).await.unwrap().unwrap(), RuntimeEvent::OcrFinished { id, pin_id: 8, revision: 3, result: Ok(_) } if id == first));
    });
    assert_eq!(executed.load(Ordering::Relaxed), 0);
    assert!(events.is_empty());
}

#[test]
fn minimized_pin_restore_preserves_ids_and_does_not_rewrite_records() {
    let directory = tempfile::tempdir().unwrap();
    let (services, events) = create(ConfigService::load_from(directory.path()).unwrap());
    let mut config = pin_config();
    config.minimized = true;
    let created_id = services
        .create_pin(Arc::new(RgbaImage::new(2, 3)), config)
        .unwrap();
    let receive = || {
        services.runtime().block_on(async {
            tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap()
        })
    };
    let RuntimeEvent::Pin(crate::PinEvent::Created {
        id,
        result: Ok(pin),
    }) = receive()
    else {
        panic!("expected created pin");
    };
    assert_eq!(id, created_id);
    let record_path = directory.path().join("pins/record.toml");
    let record = std::fs::read(&record_path).unwrap();
    // Minimizing a pin is a window state, so restoring serves it like any
    // other pin and leaves its record untouched.
    let request = services.restore_pins().unwrap();
    let RuntimeEvent::Pin(crate::PinEvent::Restored {
        id,
        result: Ok(restored),
    }) = receive()
    else {
        panic!("expected restored pins");
    };
    assert_eq!(id, request);
    assert_eq!(restored.pins.len(), 1);
    assert_eq!(restored.pins[0].id, pin.id);
    assert!(restored.pins[0].config.minimized);
    assert!(restored.warnings.is_empty());
    assert_eq!(std::fs::read(&record_path).unwrap(), record);
}

#[test]
fn shutdown_drains_accepted_configuration_writes_in_order() {
    let directory = tempfile::tempdir().unwrap();
    let (services, _events) = create(ConfigService::load_from(directory.path()).unwrap());
    services
        .save_settings(vec![("theme".into(), "1".into())])
        .unwrap();
    services
        .save_settings(vec![
            ("theme".into(), "2".into()),
            ("unknown".into(), "kept".into()),
        ])
        .unwrap();
    services.shutdown();
    assert!(services.save_settings(vec![]).is_err());
    drop(services);
    let config = ConfigService::load_from(directory.path()).unwrap();
    assert_eq!(config.get_user("theme").map(String::as_str), Some("2"));
    assert_eq!(config.get_user("unknown").map(String::as_str), Some("kept"));
}

fn pin_config() -> crate::ShotterConfig {
    crate::ShotterConfig {
        annotations: Vec::new(),
        monitor_pos: (0, 0),
        monitor_size: (1920, 1080),
        rect: (0, 0, 2, 3),
        image_rect: (0, 0, 2, 3),
        offset: (0, 0),
        zoom_factor: 100,
        mask_label: "ssmask-1".into(),
        minimized: false,
    }
}

#[test]
fn shutdown_drains_accepted_pin_creation_without_an_event_consumer() {
    let directory = tempfile::tempdir().unwrap();
    let (services, _events) = create(ConfigService::load_from(directory.path()).unwrap());
    services
        .create_pin(Arc::new(RgbaImage::new(2, 3)), pin_config())
        .unwrap();
    services.shutdown();
    assert!(services.restore_pins().is_err());
    drop(services);
    let store = rotor_screenshot::pin_store::PinStore::load_from(directory.path()).unwrap();
    let (pins, warnings) = store.load_pins();
    assert!(warnings.is_empty());
    assert_eq!(pins.len(), 1);
}

#[test]
fn pin_update_and_delete_follow_submission_order() {
    let directory = tempfile::tempdir().unwrap();
    let (services, events) = create(ConfigService::load_from(directory.path()).unwrap());
    let request = services
        .create_pin(Arc::new(RgbaImage::new(2, 3)), pin_config())
        .unwrap();
    let created = services.runtime().block_on(async {
        tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .unwrap()
            .unwrap()
    });
    let RuntimeEvent::Pin(crate::PinEvent::Created { id, result }) = created else {
        panic!("expected created pin");
    };
    assert_eq!(id, request);
    let pin = result.unwrap();
    let mut config = pin.config;
    config.offset = (5, -8);
    let updated = services.update_pin(pin.id, config).unwrap();
    let deleted = services.delete_pin(pin.id).unwrap();
    services.runtime().block_on(services.flush_pins()).unwrap();
    assert!(
        matches!(events.try_recv().unwrap(), RuntimeEvent::Pin(crate::PinEvent::Updated { id, result: Ok(_), .. }) if id == updated)
    );
    assert!(
        matches!(events.try_recv().unwrap(), RuntimeEvent::Pin(crate::PinEvent::Deleted { id, result: Ok(()), .. }) if id == deleted)
    );
    assert!(
        rotor_screenshot::pin_store::PinStore::load_from(directory.path())
            .unwrap()
            .load_pins()
            .0
            .is_empty()
    );
}

#[test]
fn pin_export_failure_keeps_record_and_success_removes_it() {
    let directory = tempfile::tempdir().unwrap();
    let (services, events) = create(ConfigService::load_from(directory.path()).unwrap());
    let image = Arc::new(RgbaImage::from_pixel(2, 3, image::Rgba([7, 8, 9, 128])));
    services.create_pin(image.clone(), pin_config()).unwrap();
    let receive = || {
        services.runtime().block_on(async {
            tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap()
        })
    };
    let RuntimeEvent::Pin(crate::PinEvent::Created {
        result: Ok(pin), ..
    }) = receive()
    else {
        panic!("expected created pin");
    };
    let invalid = directory.path().join("directory.png");
    std::fs::create_dir(&invalid).unwrap();
    let failed = services
        .export_pin(
            Some(pin.id),
            image.clone(),
            pin_config(),
            crate::PinExportTarget::File(invalid),
        )
        .unwrap();
    assert!(
        matches!(receive(), RuntimeEvent::Pin(crate::PinEvent::Exported { id, result: Err(_) }) if id == failed)
    );
    assert_eq!(
        rotor_screenshot::pin_store::PinStore::load_from(directory.path())
            .unwrap()
            .load_pins()
            .0
            .len(),
        1
    );
    let output = directory.path().join("export.png");
    let saved = services
        .export_pin(
            Some(pin.id),
            image.clone(),
            pin_config(),
            crate::PinExportTarget::File(output.clone()),
        )
        .unwrap();
    assert!(
        matches!(receive(), RuntimeEvent::Pin(crate::PinEvent::Exported { id, result: Ok(()) }) if id == saved)
    );
    assert_eq!(image::open(output).unwrap().into_rgba8(), *image);
    assert!(
        rotor_screenshot::pin_store::PinStore::load_from(directory.path())
            .unwrap()
            .load_pins()
            .0
            .is_empty()
    );
}

#[test]
fn confirmed_capture_is_cropped_and_persisted_before_shutdown() {
    let directory = tempfile::tempdir().unwrap();
    let (services, _events) = create(ConfigService::load_from(directory.path()).unwrap());
    let image = Arc::new(RgbaImage::from_fn(4, 4, |x, y| {
        image::Rgba([x as u8, y as u8, 42, 255])
    }));
    let mut config = pin_config();
    config.monitor_size = (4, 4);
    config.rect = (1, 1, 2, 2);
    config.image_rect = (1, 1, 2, 2);
    services
        .create_pin_from_capture(image.clone(), config)
        .unwrap();
    services.shutdown();
    drop(services);
    let (pins, warnings) = rotor_screenshot::pin_store::PinStore::load_from(directory.path())
        .unwrap()
        .load_pins();
    assert!(warnings.is_empty());
    assert_eq!(pins.len(), 1);
    assert_eq!(
        *pins[0].image,
        image::imageops::crop_imm(image.as_ref(), 1, 1, 2, 2).to_image()
    );
    assert_eq!(pins[0].config.image_rect, (1, 1, 2, 2));
}

#[test]
fn pre_cropped_capture_keeps_monitor_origin_and_request_identity() {
    let directory = tempfile::tempdir().unwrap();
    let (services, events) = create(ConfigService::load_from(directory.path()).unwrap());
    let image = Arc::new(RgbaImage::from_pixel(2, 2, image::Rgba([12, 34, 56, 78])));
    let mut config = pin_config();
    config.monitor_size = (3840, 2160);
    config.rect = (1200, 900, 2, 2);
    config.image_rect = config.rect;
    let request = services.create_pin(image.clone(), config.clone()).unwrap();
    let event = services.runtime().block_on(async {
        tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .unwrap()
            .unwrap()
    });
    let RuntimeEvent::Pin(crate::PinEvent::Created {
        id,
        result: Ok(pin),
    }) = event
    else {
        panic!("expected created pin");
    };
    assert_eq!(id, request);
    assert!(Arc::ptr_eq(&pin.image, &image));
    assert_eq!(pin.config.image_rect, config.image_rect);
    services.shutdown();
    let (pins, warnings) = rotor_screenshot::pin_store::PinStore::load_from(directory.path())
        .unwrap()
        .load_pins();
    assert!(warnings.is_empty());
    assert_eq!(pins.len(), 1);
    assert_eq!(*pins[0].image, *image);
    assert_eq!(pins[0].config.image_rect, config.image_rect);
}

#[test]
fn exported_canvas_frame_keeps_its_viewport_size_and_pixels() {
    let directory = tempfile::tempdir().unwrap();
    let (services, events) = create(ConfigService::load_from(directory.path()).unwrap());
    let source = Arc::new(RgbaImage::from_pixel(2, 3, image::Rgba([20, 40, 80, 128])));
    services.create_pin(source.clone(), pin_config()).unwrap();
    let receive = || {
        services.runtime().block_on(async {
            tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap()
        })
    };
    let RuntimeEvent::Pin(crate::PinEvent::Created {
        result: Ok(pin), ..
    }) = receive()
    else {
        panic!("expected created pin");
    };
    let scene = rotor_canvas::Document::new(
        rotor_canvas::ImageSize {
            width: 2,
            height: 3,
        },
        rotor_canvas::ImageRect {
            x: 0,
            y: 0,
            width: 2,
            height: 3,
        },
    )
    .unwrap();
    let frame = services
        .runtime()
        .block_on(services.render_canvas(
            source,
            scene.scene().clone(),
            rotor_canvas::ImageSize {
                width: 4,
                height: 6,
            },
        ))
        .unwrap();
    let path = directory.path().join("scaled.png");
    let id = services
        .export_pin_frame(
            Some(pin.id),
            frame.clone(),
            crate::PinExportTarget::File(path.clone()),
        )
        .unwrap();
    assert!(
        matches!(receive(), RuntimeEvent::Pin(crate::PinEvent::Exported { id: returned, result: Ok(()) }) if returned == id)
    );
    let image = image::open(path).unwrap().into_rgba8();
    assert_eq!(image.dimensions(), (4, 6));
    assert_eq!(image, *frame);
}

#[test]
fn shutdown_wakes_canvas_requests_waiting_for_capacity() {
    use std::{
        future::Future,
        task::{Context, Waker},
    };
    let directory = tempfile::tempdir().unwrap();
    let (services, _events) = create(ConfigService::load_from(directory.path()).unwrap());
    let _permits: Vec<_> = (0..BACKGROUND_LIMIT)
        .map(|_| services.slots.clone().try_acquire_owned().unwrap())
        .collect();
    let scene = rotor_canvas::Document::new(
        rotor_canvas::ImageSize {
            width: 2,
            height: 3,
        },
        rotor_canvas::ImageRect {
            x: 0,
            y: 0,
            width: 2,
            height: 3,
        },
    )
    .unwrap();
    let mut request = Box::pin(services.render_canvas(
        Arc::new(RgbaImage::new(2, 3)),
        scene.scene().clone(),
        scene.scene().size,
    ));
    assert!(request
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    services.shutdown();
    assert!(services.runtime().block_on(request).is_err());
}

#[test]
fn pin_store_recovers_after_a_persistence_panic() {
    let directory = tempfile::tempdir().unwrap();
    let (services, events) = create(ConfigService::load_from(directory.path()).unwrap());
    services
        .create_pin(Arc::new(RgbaImage::new(2, 3)), pin_config())
        .unwrap();
    let receive = || {
        services.runtime().block_on(async {
            tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap()
        })
    };
    assert!(matches!(
        receive(),
        RuntimeEvent::Pin(crate::PinEvent::Created { result: Ok(_), .. })
    ));
    let failed = next_operation();
    services
        .pins
        .submit(PinCommand::Panic { id: failed })
        .unwrap();
    assert!(
        matches!(receive(), RuntimeEvent::Pin(crate::PinEvent::Restored { id, result: Err(_), .. }) if id == failed)
    );
    let restored = services.restore_pins().unwrap();
    let RuntimeEvent::Pin(crate::PinEvent::Restored {
        id,
        result: Ok(pins),
        ..
    }) = receive()
    else {
        panic!("expected the reloaded store to serve later commands");
    };
    assert_eq!(id, restored);
    assert_eq!(pins.pins.len(), 1);
    assert!(pins.warnings.is_empty());
}

#[test]
fn progress_relay_never_blocks_callbacks_and_stops_with_its_request() {
    let runtime = Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (events, receiver) = async_channel::bounded(1);
    let accepted = Arc::new(AtomicBool::new(true));
    let gate = accepted.clone();
    let publish = |event| RuntimeEvent::Chat {
        id: OperationId(1),
        event,
    };
    let relay = runtime.block_on(async {
        ProgressRelay::start(
            events.clone(),
            move || gate.load(Ordering::Acquire),
            publish,
        )
    });
    let callback = relay.callback();
    // Far more events than the bounded queue holds return immediately.
    for index in 0..EVENT_CAPACITY * 4 {
        callback(TranslateStreamEvent::Delta {
            content: index.to_string(),
        });
    }
    runtime.block_on(async {
        let expected: String = (0..EVENT_CAPACITY * 4).map(|i| i.to_string()).collect();
        let mut received = String::new();
        let mut batches = 0;
        while received.len() < expected.len() {
            let event = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
                .await
                .unwrap()
                .unwrap();
            let RuntimeEvent::Chat {
                id: OperationId(1),
                event: TranslateStreamEvent::Delta { content },
            } = event
            else {
                panic!("unexpected stream event")
            };
            received.push_str(&content);
            batches += 1;
        }
        assert_eq!(received, expected);
        assert!(batches < EVENT_CAPACITY * 4);
    });
    // Stale events are rejected before they reach the queue.
    accepted.store(false, Ordering::Release);
    callback(TranslateStreamEvent::Delta {
        content: "stale".into(),
    });
    runtime.block_on(relay.finish());
    assert!(receiver.try_recv().is_err());
    // Dropping the relay stops delivery of events still waiting for capacity.
    let relay = runtime.block_on(async { ProgressRelay::start(events, || true, publish) });
    let callback = relay.callback();
    for content in ["queued", "blocked"] {
        callback(TranslateStreamEvent::Delta {
            content: content.into(),
        });
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !receiver.is_full() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    drop(relay);
    // The relay owns the only remaining event sender, so a closed receiver
    // marks the point where the aborted forwarder has actually stopped.
    while !receiver.is_closed() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(
        matches!(receiver.try_recv().unwrap(), RuntimeEvent::Chat { event: TranslateStreamEvent::Delta { content }, .. } if content == "queued")
    );
    assert!(receiver.try_recv().is_err());
}

#[test]
fn final_pin_snapshot_bypasses_full_command_and_event_queues() {
    let directory = tempfile::tempdir().unwrap();
    let (services, events) = create(ConfigService::load_from(directory.path()).unwrap());
    services
        .create_pin(Arc::new(RgbaImage::new(2, 3)), pin_config())
        .unwrap();
    let created = services.runtime().block_on(async {
        tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .unwrap()
            .unwrap()
    });
    let RuntimeEvent::Pin(crate::PinEvent::Created {
        result: Ok(pin), ..
    }) = created
    else {
        panic!("expected created pin");
    };
    let queued = EVENT_CAPACITY + services.pins.sender.capacity().unwrap() + 1;
    services.runtime().block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..queued {
                services
                    .pins
                    .sender
                    .send(PinCommand::Restore {
                        id: next_operation(),
                    })
                    .await
                    .unwrap();
            }
        })
        .await
        .unwrap();
    });
    assert!(services.pins.sender.is_full());
    assert!(events.is_full());
    let mut latest = pin.config;
    latest.offset = (123, -321);
    services.shutdown_with_pin_updates(vec![(pin.id, latest)]);
    drop(services);
    let (pins, warnings) = rotor_screenshot::pin_store::PinStore::load_from(directory.path())
        .unwrap()
        .load_pins();
    assert!(warnings.is_empty());
    assert_eq!(pins[0].config.offset, (123, -321));
}

#[test]
fn failed_settings_write_requests_shortcut_rollback() {
    let directory = tempfile::tempdir().unwrap();
    let (services, events) = create(ConfigService::load_from(directory.path()).unwrap());
    let before = services.settings();
    services.coordinate_shortcuts();
    std::fs::create_dir(directory.path().join("config.toml")).unwrap();
    let id = services
        .save_settings(vec![("shortcut_search".into(), "Ctrl+Shift+X".into())])
        .unwrap();
    let receive = || {
        services.runtime().block_on(async {
            tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap()
        })
    };
    let RuntimeEvent::SettingsCoordination(SettingsCoordination::Prepare {
        id: staged,
        candidate,
        reply,
    }) = receive()
    else {
        panic!("expected shortcut preparation");
    };
    assert_eq!(id, staged);
    assert_eq!(candidate["shortcut_search"], "Ctrl+Shift+X");
    reply.send(Ok(())).unwrap();
    let RuntimeEvent::SettingsCoordination(SettingsCoordination::Finish {
        id: finished,
        committed,
        reply,
    }) = receive()
    else {
        panic!("expected rollback");
    };
    assert_eq!(id, finished);
    assert!(!committed);
    reply.send(Ok(())).unwrap();
    assert!(
        matches!(receive(), RuntimeEvent::SettingsSaved { id: result, result: Err(_) } if result == id)
    );
    assert_eq!(services.settings(), before);
}

#[test]
fn shortcut_prepare_rejection_does_not_touch_disk() {
    let directory = tempfile::tempdir().unwrap();
    let (services, events) = create(ConfigService::load_from(directory.path()).unwrap());
    services.coordinate_shortcuts();
    services
        .save_settings(vec![("shortcut_search".into(), "Ctrl+Shift+X".into())])
        .unwrap();
    let receive = || {
        services.runtime().block_on(async {
            tokio::time::timeout(Duration::from_secs(3), events.recv())
                .await
                .unwrap()
                .unwrap()
        })
    };
    let RuntimeEvent::SettingsCoordination(SettingsCoordination::Prepare { reply, .. }) = receive()
    else {
        panic!("expected shortcut preparation");
    };
    reply.send(Err("already occupied".into())).unwrap();
    assert!(
        matches!(receive(), RuntimeEvent::SettingsSaved { result: Err(error), .. } if error == "already occupied")
    );
    assert!(!directory.path().join("config.toml").exists());
}

#[test]
fn capture_uses_its_own_worker_when_background_capacity_is_saturated() {
    let directory = tempfile::tempdir().unwrap();
    let (mut services, _events) = create(ConfigService::load_from(directory.path()).unwrap());
    // Exercise the real Services submission route using synthetic pixels.
    services.capture_worker.stop();
    services.capture_worker =
        CaptureWorker::start(services.events.clone(), services.capture_id.clone(), |_| {
            Ok(CaptureBundle {
                monitors: Vec::new(),
                windows: Vec::new(),
            })
        })
        .unwrap();
    let _permit = services
        .slots
        .clone()
        .try_acquire_many_owned(BACKGROUND_LIMIT as u32)
        .unwrap();
    let id = services.capture().unwrap();
    assert!(services.capture_id.is_current(id));
    services.shutdown();
    let cancelled = services.capture_id.current();
    assert!(services.capture().is_err());
    assert_eq!(services.capture_id.current(), cancelled);
}

#[test]
fn translation_uses_isolated_configuration_and_keeps_request_identity() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("test HTTP server: {error}"),
            }
        };
        // Windows accepted sockets can inherit the listener's nonblocking
        // mode. Use bounded blocking I/O for the HTTP fixture itself.
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let count = stream.read(&mut buffer).unwrap();
            assert!(count > 0);
            request.extend_from_slice(&buffer[..count]);
        }
        assert!(String::from_utf8_lossy(&request).contains("text=hello%20world"));
        let body = "{\"translated\":\"你好\"}";
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let directory = tempfile::tempdir().unwrap();
    let mut config = ConfigService::load_from(directory.path()).unwrap();
    config
        .set_many([
            ("translator_engine".into(), "custom".into()),
            (
                "translator_custom_url".into(),
                format!("http://{address}/?text={{text}}"),
            ),
        ])
        .unwrap();
    let (services, events) = create(config);
    let id = services.translate("hello world".into()).unwrap();
    let event = services.runtime().block_on(async {
        tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .unwrap()
            .unwrap()
    });
    match event {
        RuntimeEvent::TranslationFinished {
            id: returned,
            result,
        } => {
            assert_eq!(returned, id);
            assert_eq!(result.unwrap().translated, "你好");
        }
        _ => panic!("expected completed custom translation"),
    }
    server.join().unwrap();
}

#[test]
fn clear_search_usage_reports_its_identity_and_preserves_other_profile_files() {
    let directory = tempfile::tempdir().unwrap();
    let (services, events) = create(ConfigService::load_from(directory.path()).unwrap());
    services
        .search_usage
        .record_open("synthetic.txt", services.search_usage.epoch())
        .unwrap();
    let unrelated = directory.path().join("synthetic-user-file");
    std::fs::write(&unrelated, b"preserve").unwrap();
    let request = services.clear_search_usage().unwrap();
    services.runtime().block_on(async {
        let event = tokio::time::timeout(Duration::from_secs(5), events.recv()).await.unwrap().unwrap();
        assert!(matches!(event, RuntimeEvent::SearchUsageCleared { id, result: Ok(()) } if id == request));
    });
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.path().join("search-usage.json")).unwrap())
            .unwrap();
    assert_eq!(saved["records"], serde_json::json!({}));
    assert_eq!(std::fs::read(unrelated).unwrap(), b"preserve");
}
