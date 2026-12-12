use super::*;

/// Each stream has at most one Started event, the first token, and one
/// coalesced string (bounded by the engine's response limit). A slow UI
/// cannot turn a response into millions of queued allocations.
#[derive(Default)]
struct Pending {
    started: Option<TranslateStreamEvent>,
    first: Option<String>,
    seen_delta: bool,
    text: String,
}

pub(super) struct ProgressRelay {
    wake: Sender<()>,
    pending: Arc<Mutex<Pending>>,
    forward: JoinHandle<()>,
}

impl ProgressRelay {
    pub(super) fn start(
        events: Sender<RuntimeEvent>,
        accept: impl Fn() -> bool + Send + 'static,
        publish: impl Fn(TranslateStreamEvent) -> RuntimeEvent + Send + 'static,
    ) -> Self {
        let (wake, relay) = async_channel::bounded(1);
        let pending = Arc::new(Mutex::new(Pending::default()));
        let buffer = pending.clone();
        let forward = tokio::spawn(async move {
            let mut next = tokio::time::Instant::now();
            while relay.recv().await.is_ok() {
                if !relay.is_closed() && next > tokio::time::Instant::now() {
                    tokio::time::sleep_until(next).await;
                }
                let (started, first, text) = {
                    let mut batch = lock(&buffer);
                    (
                        batch.started.take(),
                        batch.first.take(),
                        std::mem::take(&mut batch.text),
                    )
                };
                let deltas = first
                    .into_iter()
                    .chain((!text.is_empty()).then_some(text))
                    .map(|content| TranslateStreamEvent::Delta { content });
                for event in started.into_iter().chain(deltas) {
                    if !accept() {
                        return;
                    }
                    if matches!(event, TranslateStreamEvent::Delta { .. }) {
                        next = tokio::time::Instant::now() + Duration::from_millis(16);
                    }
                    if events.send(publish(event)).await.is_err() {
                        return;
                    }
                }
            }
        });
        Self {
            wake,
            pending,
            forward,
        }
    }

    pub(super) fn callback(&self) -> impl Fn(TranslateStreamEvent) + Send + Sync + 'static {
        let wake = self.wake.clone();
        let pending = self.pending.clone();
        move |event| {
            if wake.is_closed() {
                return;
            }
            let mut batch = lock(&pending);
            match event {
                TranslateStreamEvent::Started { .. } => batch.started = Some(event),
                TranslateStreamEvent::Delta { content } if !batch.seen_delta => {
                    batch.seen_delta = true;
                    batch.first = Some(content);
                }
                TranslateStreamEvent::Delta { content } => batch.text.push_str(&content),
            }
            let _ = wake.try_send(());
        }
    }

    pub(super) async fn finish(mut self) {
        self.wake.close();
        let _ = (&mut self.forward).await;
    }
}

impl Drop for ProgressRelay {
    fn drop(&mut self) {
        self.wake.close();
        self.forward.abort();
    }
}
