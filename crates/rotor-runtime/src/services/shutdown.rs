use super::*;

impl Services {
    pub fn shutdown(&self) {
        self.shutdown_with_pin_updates(Vec::new());
    }

    pub fn shutdown_with_pin_updates(&self, updates: Vec<(u32, crate::ShotterConfig)>) {
        let _tail = lock(&self.settings_tail);
        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        self.updates.shutdown();
        *lock(&self.pins.final_updates) = updates;
        self.cancel_chat(None);
        self.cancel_ai_provider_test(None);
        self.cancel_translation();
        self.slots.close();
        self.ocr_slots.close();
        self.ocr_serial.close();
        self.cancel_selection();
        self.cancel_capture();
        self.capture_worker.stop();
        if let Some(searcher) = &self.searcher {
            searcher.shutdown();
        }
        // New registrations are unnecessary once the shell has stopped.
        // Keep draining accepted, locally validated configuration writes.
        self.coordinate_shortcuts.store(false, Ordering::Release);
        self.settings.close();
        self.pins.sender.close();
        // Unblock callback publishers before waiting for accepted disk writes.
        self.events.close();
        for task in lock(&self.background).drain(..) {
            task.abort();
        }
    }

    /// Called on the desktop thread after the event loop exits. Shutdown starts
    /// on quit, so all three queues can drain concurrently before we wait.
    pub fn finish_shutdown(&self) -> ShutdownReport {
        self.shutdown();
        *self.shutdown_report.get_or_init(|| {
            let settings = lock(&self.settings_worker).take();
            let pins = lock(&self.pins.worker).take();
            let (settings_drained, pins_drained) = self
                .runtime()
                .block_on(async { tokio::join!(drain(settings), drain(pins)) });
            let index_checkpointed = self
                .searcher
                .as_ref()
                .is_none_or(|s| s.wait_for_shutdown(Duration::from_secs(3)));
            let report = ShutdownReport {
                settings_drained,
                pins_drained,
                index_checkpointed,
            };
            if !settings_drained || !pins_drained || !index_checkpointed {
                log::error!("Incomplete shutdown: {report:?}");
            }
            report
        })
    }
}

async fn drain(worker: Option<JoinHandle<()>>) -> bool {
    let Some(worker) = worker else { return true };
    matches!(
        tokio::time::timeout(Duration::from_secs(4), worker).await,
        Ok(Ok(()))
    )
}

impl Drop for Services {
    fn drop(&mut self) {
        self.finish_shutdown();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(2));
        }
    }
}
