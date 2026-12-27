use super::*;
use std::sync::Condvar;
use std::time::Instant;

#[derive(Clone, Copy)]
pub(super) struct CaptureRequest {
    pub id: OperationId,
    pub settle: bool,
    pub submitted: Instant,
}

impl CaptureRequest {
    fn mark(self, stage: &str) {
        log::debug!(target: "rotor_capture_latency", "capture_latency id={} stage={} elapsed_us={}",
            self.id.0, stage, self.submitted.elapsed().as_micros());
    }
}

#[derive(Default)]
struct Pending {
    request: Option<CaptureRequest>,
    stopped: bool,
}

pub(super) struct CaptureWorker {
    pending: Arc<(Mutex<Pending>, Condvar)>,
    /// The generation the worker thread also reads, so a submitted request and
    /// the acceptance check can never disagree about which identity is current.
    current: Latest,
}

impl CaptureWorker {
    pub fn new(events: Sender<RuntimeEvent>, current: Latest) -> Result<Self, String> {
        let preparation_events = events.clone();
        let capture_current = current.clone();
        Self::start_initialized(events, current, move || {
            let mut pool = monitor::CapturePool::default();
            // Prestart output workers without reading any desktop pixels.
            #[cfg(not(test))]
            if let Ok(monitors) = monitor::current_configs() {
                if let Err(error) = pool.prepare(&monitors) {
                    log::warn!("Capture worker warmup: {error}");
                }
            }
            move |request| {
                capture_monitors(&mut pool, request, &preparation_events, &capture_current)
            }
        })
    }

    #[cfg(test)]
    pub(super) fn start(
        events: Sender<RuntimeEvent>,
        current: Latest,
        capture: impl FnMut(CaptureRequest) -> Result<CaptureBundle, String> + Send + 'static,
    ) -> Result<Self, String> {
        Self::start_initialized(events, current, || capture)
    }

    fn start_initialized<F>(
        events: Sender<RuntimeEvent>,
        current: Latest,
        initialize: impl FnOnce() -> F + Send + 'static,
    ) -> Result<Self, String>
    where
        F: FnMut(CaptureRequest) -> Result<CaptureBundle, String> + Send + 'static,
    {
        let pending = Arc::new((Mutex::new(Pending::default()), Condvar::new()));
        let queue = pending.clone();
        let submitted = current.clone();
        std::thread::Builder::new()
            .name("rotor-capture".into())
            .spawn(move || {
                let mut capture = initialize();
                loop {
                    let request = {
                        let (mutex, wake) = &*queue;
                        let mut pending = lock(mutex);
                        while pending.request.is_none() && !pending.stopped {
                            pending = wake
                                .wait(pending)
                                .unwrap_or_else(|error| error.into_inner());
                        }
                        if pending.stopped {
                            break;
                        }
                        pending.request.take().unwrap()
                    };
                    if !current.is_current(request.id) {
                        continue;
                    }
                    request.mark("worker_start");
                    let result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| capture(request)))
                            .unwrap_or_else(|_| Err("Screenshot coordinator panicked".into()));
                    if current.is_current(request.id) && !lock(&queue.0).stopped {
                        let _ = events.send_blocking(RuntimeEvent::CaptureFinished {
                            id: request.id,
                            result,
                        });
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            pending,
            current: submitted,
        })
    }

    pub fn submit(&self, request: CaptureRequest) -> Result<(), String> {
        let mut pending = lock(&self.pending.0);
        if pending.stopped {
            return Err("Screenshot worker is stopped".into());
        }
        self.current.claim(request.id);
        // Only the newest request waits behind an in-flight OS capture.
        pending.request = Some(request);
        self.pending.1.notify_one();
        Ok(())
    }

    pub fn stop(&self) {
        let mut pending = lock(&self.pending.0);
        pending.stopped = true;
        pending.request = None;
        self.pending.1.notify_one();
    }
}

impl Drop for CaptureWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn capture_monitors(
    pool: &mut monitor::CapturePool,
    request: CaptureRequest,
    events: &Sender<RuntimeEvent>,
    current: &Latest,
) -> Result<CaptureBundle, String> {
    if request.settle {
        rotor_platform::overlay::settle_desktop()?;
    }
    request.mark("desktop_settled");
    capture_with_preparation(request, events, monitor::current_configs, |before| {
        let (images, windows) = pool.capture_with(
            &before,
            || !current.is_current(request.id),
            || {
                let windows =
                    rotor_platform::sys_util::get_all_window_rect().unwrap_or_else(|error| {
                        log::warn!("Capture window rectangles: {error}");
                        Vec::new()
                    });
                request.mark("window_rectangles");
                windows
            },
        )?;
        let monitors = before
            .into_iter()
            .zip(images)
            .map(|(monitor, image)| CapturedMonitor { monitor, image })
            .collect();
        Ok(CaptureBundle { monitors, windows })
    })
}

/// Publish preparation before starting the pixel read, without waiting for the
/// shell. The same topology is passed to capture and checked again afterwards.
fn capture_with_preparation(
    request: CaptureRequest,
    events: &Sender<RuntimeEvent>,
    mut current_configs: impl FnMut() -> Result<Vec<MonitorConfig>, String>,
    capture: impl FnOnce(Vec<MonitorConfig>) -> Result<CaptureBundle, String>,
) -> Result<CaptureBundle, String> {
    let before = monitor::sorted_configs(current_configs()?);
    request.mark("topology_before");
    events
        .send_blocking(RuntimeEvent::CapturePreparing {
            id: request.id,
            monitors: before.clone(),
        })
        .map_err(|_| "Screenshot event receiver is closed")?;
    request.mark("capture_preparation_sent");
    let bundle = capture(before)?;
    request.mark("pixels_captured");
    let after = monitor::sorted_configs(current_configs()?);
    if bundle
        .monitors
        .iter()
        .map(|capture| &capture.monitor)
        .ne(&after)
    {
        return Err("display topology changed during capture; retry screenshot".into());
    }
    request.mark("capture_complete");
    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor() -> MonitorConfig {
        MonitorConfig {
            id: 9,
            x: -2,
            y: 0,
            width: 2,
            height: 3,
            scale_factor: 1.,
        }
    }

    fn synthetic_bundle(monitors: Vec<MonitorConfig>) -> CaptureBundle {
        CaptureBundle {
            monitors: monitors
                .into_iter()
                .map(|monitor| CapturedMonitor {
                    image: monitor::BgraCapture {
                        width: monitor.width,
                        height: monitor.height,
                        bytes: vec![255; (monitor.width * monitor.height * 4) as usize],
                    },
                    monitor,
                })
                .collect(),
            windows: Vec::new(),
        }
    }

    #[test]
    fn preparation_overlaps_capture_and_superseded_results_are_not_published() {
        let (events, received) = async_channel::bounded(4);
        let preparation_events = events.clone();
        let (started, starts) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let worker = CaptureWorker::start(events, Latest::default(), move |request| {
            capture_with_preparation(
                request,
                &preparation_events,
                || Ok(vec![monitor()]),
                |monitors| {
                    started.send(request.id).unwrap();
                    wait.recv_timeout(Duration::from_secs(5)).unwrap();
                    Ok(synthetic_bundle(monitors))
                },
            )
        })
        .unwrap();
        let request = |id| CaptureRequest {
            id: OperationId(id),
            settle: false,
            submitted: Instant::now(),
        };
        worker.submit(request(1)).unwrap();
        assert_eq!(
            starts.recv_timeout(Duration::from_secs(5)).unwrap(),
            OperationId(1)
        );
        // The shell receives the exact topology while the pixel read is still
        // blocked, without acknowledging window preparation to the worker.
        assert!(matches!(
            received.try_recv().unwrap(),
            RuntimeEvent::CapturePreparing { id: OperationId(1), monitors }
                if monitors == vec![monitor()]
        ));
        assert!(received.is_empty());
        worker.submit(request(2)).unwrap();
        worker.submit(request(3)).unwrap();
        release.send(()).unwrap();
        assert_eq!(
            starts.recv_timeout(Duration::from_secs(5)).unwrap(),
            OperationId(3)
        );
        assert!(matches!(
            received.try_recv().unwrap(),
            RuntimeEvent::CapturePreparing { id: OperationId(3), monitors }
                if monitors == vec![monitor()]
        ));
        assert!(received.is_empty());
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let event = loop {
            if let Ok(event) = received.try_recv() {
                break event;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(matches!(
            event,
            RuntimeEvent::CaptureFinished {
                id: OperationId(3),
                result: Ok(_)
            }
        ));
        worker.stop();
        assert!(worker.submit(request(4)).is_err());
    }

    #[test]
    fn enumeration_order_can_change_between_capture_and_validation() {
        let (events, received) = async_channel::bounded(1);
        let first = MonitorConfig {
            id: 1,
            x: 0,
            ..monitor()
        };
        let second = monitor();
        let mut snapshots = [vec![second, first], vec![first, second]].into_iter();
        let bundle = capture_with_preparation(
            CaptureRequest {
                id: OperationId(8),
                settle: false,
                submitted: Instant::now(),
            },
            &events,
            || Ok(snapshots.next().unwrap()),
            |monitors| Ok(synthetic_bundle(monitors)),
        )
        .unwrap();
        assert!(matches!(
            received.try_recv().unwrap(),
            RuntimeEvent::CapturePreparing { monitors, .. } if monitors == [first, second]
        ));
        assert!(bundle
            .monitors
            .iter()
            .map(|capture| capture.monitor)
            .eq([first, second]));
    }

    #[test]
    fn prepared_windows_do_not_make_failed_or_changed_captures_ready() {
        for fail_pixels in [false, true] {
            let (events, received) = async_channel::bounded(4);
            let mut topology_reads = 0;
            let result = capture_with_preparation(
                CaptureRequest {
                    id: OperationId(7),
                    settle: false,
                    submitted: Instant::now(),
                },
                &events,
                || {
                    let mut monitor = monitor();
                    topology_reads += 1;
                    if topology_reads > 1 {
                        monitor.scale_factor = 2.;
                    }
                    Ok(vec![monitor])
                },
                |monitors| {
                    assert!(matches!(
                        received.try_recv().unwrap(),
                        RuntimeEvent::CapturePreparing { id: OperationId(7), monitors }
                            if monitors == vec![monitor()]
                    ));
                    if fail_pixels {
                        Err("synthetic pixel failure".into())
                    } else {
                        Ok(synthetic_bundle(monitors))
                    }
                },
            );
            let error = result.err().expect("capture must fail after preparation");
            if fail_pixels {
                assert_eq!(error, "synthetic pixel failure");
                assert_eq!(topology_reads, 1);
            } else {
                assert!(error.contains("display topology changed"));
                assert_eq!(topology_reads, 2);
            }
            assert!(received.is_empty());
        }
    }
}
