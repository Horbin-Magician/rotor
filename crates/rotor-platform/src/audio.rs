//! Native inputs timestamped in the same monotonic host clock as screen frames.
//! Callbacks never wait for file I/O. If a stalled consumer falls behind the
//! bounded queue, the next packet's timestamp preserves the gap.
use rotor_common::recording::AudioSource;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[cfg(target_os = "macos")]
#[path = "audio/macos.rs"]
mod native;
#[cfg(target_os = "windows")]
#[path = "audio/windows.rs"]
mod native;

pub use native::host_time_ns;

pub const SAMPLE_RATE: u32 = 48_000;
pub const AAC_BITRATE: u32 = 192_000;

#[derive(Debug)]
pub struct AudioPacket {
    /// Time of the first sample, independent of callback scheduling latency.
    pub host_ns: u64,
    pub rate: u32,
    pub samples: Vec<[f32; 2]>,
}

#[derive(Default)]
pub struct AudioBatch {
    pub ready: bool,
    pub packets: VecDeque<AudioPacket>,
    pub error: Option<String>,
}

#[derive(Clone, Default)]
struct Feed(Arc<Mutex<AudioBatch>>);

impl Feed {
    fn ready(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).ready = true;
    }

    fn fail(&self, error: String) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).error = Some(error);
    }

    fn push(&self, packet: AudioPacket) {
        let mut batch = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if batch.packets.len() >= 128 {
            batch.packets.pop_front();
        }
        batch.packets.push_back(packet);
    }

    fn drain(&self) -> AudioBatch {
        let mut batch = self.0.lock().unwrap_or_else(|e| e.into_inner());
        AudioBatch {
            ready: batch.ready,
            packets: std::mem::take(&mut batch.packets),
            error: batch.error.take(),
        }
    }
}

pub struct AudioCapture {
    _stream: native::Stream,
    feed: Feed,
}

impl AudioCapture {
    pub fn start(source: AudioSource, display: u32) -> Result<Self, String> {
        let feed = Feed::default();
        let stream = native::Stream::start(source, display, feed.clone())?;
        Ok(Self {
            _stream: stream,
            feed,
        })
    }

    pub fn drain(&self) -> AudioBatch {
        self.feed.drain()
    }
}
