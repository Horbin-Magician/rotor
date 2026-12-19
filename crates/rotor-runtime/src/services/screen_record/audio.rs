use super::{
    Arc, AudioPair, AudioSource, AudioSources, Duration, Instant, Mutex, RecordingSpool,
    RecordingTimeline, ScreenRecordEvent, ScreenRecordLimit,
};
use rotor_platform::audio::{AudioBatch, AudioCapture};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Request {
    pub enabled: bool,
    pub revision: u64,
}

pub(super) type Requests = Arc<Mutex<AudioPair<Request>>>;

pub(super) fn requests(enabled: AudioSources) -> Requests {
    let mut pair = AudioPair::default();
    for source in AudioSource::ALL {
        pair[source] = Request {
            enabled: enabled[source],
            revision: 0,
        };
    }
    Arc::new(Mutex::new(pair))
}

// Dropping the drain closure releases the native stream, including when the
// session is superseded while a system permission dialog is still open.
type Drain = Box<dyn FnMut() -> AudioBatch>;
type Open = fn(AudioSource, u32) -> Result<Drain, String>;

#[derive(Default)]
struct Input {
    request: Request,
    drain: Option<Drain>,
    starting: Option<Instant>,
    notification: Option<Result<(), String>>,
}

impl Input {
    fn fail(&mut self, error: String) {
        self.drain = None;
        self.starting = None;
        self.notification = Some(Err(error));
    }
}

pub(super) struct AudioSession {
    display: u32,
    requests: Requests,
    inputs: AudioPair<Input>,
    levels: AudioPair<u8>,
    open: Open,
}

impl AudioSession {
    pub fn new(display: u32, requests: Requests) -> Self {
        Self {
            display,
            requests,
            inputs: AudioPair::default(),
            levels: AudioPair::default(),
            open: |source, display| {
                let stream = AudioCapture::start(source, display)?;
                Ok(Box::new(move || stream.drain()))
            },
        }
    }

    pub fn take_levels(&mut self) -> AudioPair<u8> {
        std::mem::take(&mut self.levels)
    }

    pub fn starting(&self) -> bool {
        AudioSource::ALL
            .into_iter()
            .any(|s| self.inputs[s].starting.is_some())
    }

    pub fn active(&self) -> bool {
        AudioSource::ALL
            .into_iter()
            .any(|s| self.inputs[s].drain.is_some())
    }

    pub fn poll(
        &mut self,
        spool: &mut RecordingSpool,
        timeline: &RecordingTimeline,
        finishing: bool,
        publish: &mut impl FnMut(ScreenRecordEvent) -> bool,
    ) -> Result<(), ScreenRecordLimit> {
        let requests = *self.requests.lock().unwrap_or_else(|e| e.into_inner());
        for source in AudioSource::ALL {
            let input = &mut self.inputs[source];
            if input.request != requests[source] {
                *input = Input {
                    request: requests[source],
                    ..Default::default()
                };
                self.levels[source] = 0;
                if input.request.enabled && !finishing {
                    match (self.open)(source, self.display) {
                        Ok(drain) => {
                            input.drain = Some(drain);
                            input.starting = Some(Instant::now());
                        }
                        Err(error) => input.fail(error),
                    }
                }
            }

            if let Some(drain) = &mut input.drain {
                let mut batch = drain();
                if batch.ready && input.starting.take().is_some() {
                    input.notification = Some(Ok(()));
                }
                if input
                    .starting
                    .is_some_and(|t| t.elapsed() > Duration::from_secs(30))
                {
                    batch.error = Some("Timed out starting audio capture".into());
                }
                if spool.captured_frames() != 0 {
                    if batch.ready && batch.error.is_none() {
                        spool.mark_audio(source);
                    }
                    for packet in batch.packets {
                        match spool.push_audio(source, timeline, packet) {
                            Ok(peak) => self.levels[source] = self.levels[source].max(peak),
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    std::io::ErrorKind::StorageFull
                                        | std::io::ErrorKind::QuotaExceeded
                                ) =>
                            {
                                return Err(ScreenRecordLimit::LowDiskSpace);
                            }
                            Err(e) => {
                                batch.error = Some(format!("Cannot store recorded audio: {e}"));
                                break;
                            }
                        }
                    }
                }
                if let Some(error) = batch.error {
                    input.fail(error);
                }
            }
            if let Some(result) = &input.notification {
                // Retain acknowledgements when the bounded event channel is full.
                if publish(ScreenRecordEvent::Audio {
                    source,
                    revision: input.request.revision,
                    result: result.clone(),
                }) {
                    input.notification = None;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::screen_record::{
        record_loop, ScreenRecordStatus, CMD_NONE, CMD_PAUSE, CMD_RESUME, CMD_STOP,
    };
    use rotor_platform::audio::AudioPacket;
    use std::{
        cell::Cell,
        sync::atomic::{AtomicU8, Ordering},
    };

    fn both() -> AudioSources {
        AudioSources {
            system: true,
            microphone: true,
        }
    }

    #[test]
    fn stop_during_permission_prompt_does_not_capture_a_frame_or_open_an_export() {
        let mut audio = AudioSession::new(0, requests(both()));
        audio.open = |_, _| Ok(Box::new(AudioBatch::default));
        let command = AtomicU8::new(CMD_NONE);
        let clip = record_loop(
            RecordingSpool::new(32, 24, 20, 1.).unwrap(),
            32,
            24,
            20,
            &command,
            &|| false,
            || panic!("pending permission must not record the screen"),
            || panic!("recording clock must not start"),
            audio,
            |_| command.store(CMD_STOP, Ordering::Release),
            |_| true,
        )
        .unwrap();
        assert!(clip.is_none());
    }

    #[test]
    fn delayed_audio_is_trimmed_to_the_same_pause_and_stop_as_video() {
        let mut audio = AudioSession::new(0, requests(both()));
        audio.open = |source, _| {
            let rate = if source == AudioSource::System {
                48_000
            } else {
                44_100
            };
            let mut intervals = [(0, 0), (0, 100), (100, 380), (480, 160)].into_iter();
            Ok(Box::new(move || {
                let (ms, length) = intervals.next().unwrap();
                let mut batch = AudioBatch {
                    ready: true,
                    ..Default::default()
                };
                batch.packets.push_back(AudioPacket {
                    host_ns: ms * 1_000_000,
                    rate,
                    samples: vec![[0.4; 2]; (rate * length / 1000) as usize],
                });
                batch
            }))
        };
        let mut times = [0, 50, 500, 550, 600].into_iter();
        let command = AtomicU8::new(CMD_NONE);
        let frames = Cell::new(0);
        let (clip, limit) = record_loop(
            RecordingSpool::new(32, 24, 20, 1.).unwrap(),
            32,
            24,
            20,
            &command,
            &|| false,
            || {
                frames.set(frames.get() + 1);
                Ok(vec![0; 32 * 24 * 4])
            },
            || times.next().unwrap() * 1_000_000,
            audio,
            |_| {
                if frames.get() == 1 && command.load(Ordering::Acquire) == CMD_NONE {
                    command.store(CMD_PAUSE, Ordering::Release);
                } else if frames.get() == 2 {
                    command.store(CMD_STOP, Ordering::Release);
                }
            },
            |event| {
                if let ScreenRecordEvent::Progress {
                    status: ScreenRecordStatus::Paused,
                    elapsed_ms,
                    ..
                } = event
                {
                    assert_eq!(elapsed_ms, 50);
                    command.store(CMD_RESUME, Ordering::Release);
                }
                true
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(limit, None);
        assert_eq!(clip.audio_sources(), both());
        assert_eq!(clip.duration_ms(), 150);
        assert_eq!(clip.unique_frames(), 1);
        // Exactly 150 ms per source, despite callbacks covering 640 ms.
        assert_eq!(clip.spool_bytes(), 32 * 24 * 4 + 2 * 150 * 48 * 4);
    }

    #[test]
    fn failed_mic_does_not_interrupt_system_and_retries_are_revision_scoped() {
        let requests = requests(both());
        let mut audio = AudioSession::new(0, requests.clone());
        audio.open = |source, _| {
            if source == AudioSource::Microphone {
                return Err("denied".into());
            }
            Ok(Box::new(|| AudioBatch {
                ready: true,
                ..Default::default()
            }))
        };
        let mut spool = RecordingSpool::new(32, 24, 20, 1.).unwrap();
        spool.push_bgra(0, vec![0; 32 * 24 * 4]).unwrap().unwrap();
        let mut clock = RecordingTimeline::default();
        clock.resume(0);
        audio
            .poll(&mut spool, &clock, false, &mut |_| false)
            .unwrap();
        assert!(audio.active() && !audio.starting());
        let mut results = Vec::new();
        let mut notify = |event| {
            if let ScreenRecordEvent::Audio {
                source,
                revision,
                result,
            } = event
            {
                results.push((source, revision, result));
            }
            true
        };
        audio.poll(&mut spool, &clock, false, &mut notify).unwrap();
        requests.lock().unwrap().microphone.revision = 2;
        requests.lock().unwrap().system.enabled = false;
        audio.poll(&mut spool, &clock, false, &mut notify).unwrap();
        assert!(!audio.active());
        assert_eq!(
            results,
            vec![
                (AudioSource::System, 0, Ok(())),
                (AudioSource::Microphone, 0, Err("denied".into())),
                (AudioSource::Microphone, 2, Err("denied".into())),
            ]
        );
        let clip = spool.finish(100).unwrap();
        assert!(clip.audio_sources().system);
        assert!(!clip.audio_sources().microphone);
    }
}
