//! Map host timestamps onto the recording timeline before writing either
//! input. Empty intervals (muted sources, silent endpoints, packet loss) cost
//! no disk space and become silence only when replayed.
use super::{Mp4Writer, RecordedClip, RecordingSpool};
use rotor_common::recording::{AudioPair, AudioSource, AudioSources};
use rotor_platform::audio::{AudioPacket, SAMPLE_RATE};
use std::{
    fs::File,
    io::{self, BufReader, Read, Write},
    ops::Range,
};
use tempfile::NamedTempFile;

pub type AudioMix = AudioPair<u8>;
pub const FULL_VOLUME: AudioMix = AudioPair {
    system: 100,
    microphone: 100,
};
const NS: u64 = 1_000_000_000;

struct Segment {
    host: Range<u64>,
    clip_ns: u64,
}

/// Both video and device timestamps use this clock. Retain the exact active
/// intervals so a late packet straddling a pause is split, never shifted into
/// the resumed recording. Round only when producing a frame/sample index.
#[derive(Default)]
pub struct RecordingTimeline {
    segments: Vec<Segment>,
}

impl RecordingTimeline {
    pub fn resume(&mut self, now_ns: u64) {
        let clip_ns = self.elapsed_ns(now_ns);
        self.segments.push(Segment {
            host: now_ns..u64::MAX,
            clip_ns,
        });
    }

    pub fn pause(&mut self, now_ns: u64) {
        if let Some(segment) = self.segments.last_mut() {
            segment.host.end = segment.host.end.min(now_ns);
        }
    }

    fn elapsed_ns(&self, now_ns: u64) -> u64 {
        let count = self.segments.partition_point(|s| s.host.start <= now_ns);
        self.segments[..count].last().map_or(0, |s| {
            s.clip_ns + now_ns.min(s.host.end).saturating_sub(s.host.start)
        })
    }

    pub fn elapsed_ms(&self, now_ns: u64) -> u64 {
        self.elapsed_ns(now_ns) / 1_000_000
    }
}

fn frames(ns: u64, rate: u32) -> u64 {
    ((u128::from(ns) * u128::from(rate) + u128::from(NS / 2)) / u128::from(NS)) as u64
}

#[derive(Default)]
pub(super) struct Track {
    file: Option<NamedTempFile>,
    present: bool,
    runs: Vec<Range<u64>>,
    pub(super) bytes: u64,
}

impl Track {
    fn append(
        &mut self,
        timeline: &RecordingTimeline,
        packet: AudioPacket,
        budget: &mut u64,
    ) -> io::Result<u8> {
        let AudioPacket {
            host_ns,
            rate,
            samples,
        } = packet;
        if samples.is_empty() || !(8_000..=384_000).contains(&rate) {
            return Ok(0);
        }
        let end_ns = host_ns
            .saturating_add((samples.len() as u64 * NS + u64::from(rate) / 2) / u64::from(rate));
        let first = timeline.segments.partition_point(|s| s.host.end <= host_ns);
        let mut peak = 0f32;
        for segment in &timeline.segments[first..] {
            let begin = segment.host.start.max(host_ns);
            let end = segment.host.end.min(end_ns);
            if end <= begin {
                break;
            }

            let clip_ns = segment.clip_ns + (begin - segment.host.start);
            let start_frame = frames(clip_ns, SAMPLE_RATE);
            let end_frame = frames(clip_ns + (end - begin), SAMPLE_RATE);
            let written = self.runs.last().map_or(0, |r| r.end);
            // Device clocks and the host clock can differ by a few samples.
            // Stretch a contiguous packet to its measured end rather than
            // inserting tiny holes/clicks. Never bridge a pause or a real gap.
            let contiguous = written > 0
                && written >= frames(segment.clip_ns, SAMPLE_RATE)
                && begin == host_ns
                && end - begin >= 4_000_000
                && written.abs_diff(start_frame) <= u64::from(SAMPLE_RATE / 1000);
            let first_frame = if contiguous {
                written
            } else {
                start_frame.max(written)
            };
            if first_frame >= end_frame {
                continue;
            }

            // Interpolate in the native device's sample rate. Use absolute
            // endpoints, including fractional offsets at packet boundaries,
            // so e.g. 44.1 kHz packets never accumulate rounding drift.
            let low = ((begin - host_ns) * u64::from(rate)).div_ceil(NS) as usize;
            let high =
                (((end - host_ns) * u64::from(rate)).div_ceil(NS) as usize).min(samples.len());
            if low >= high {
                continue;
            }
            let native_start = (begin - host_ns) as f64 * f64::from(rate) / NS as f64;
            let phase = (start_frame as f64 - clip_ns as f64 * f64::from(SAMPLE_RATE) / NS as f64)
                * f64::from(rate)
                / f64::from(SAMPLE_RATE);
            let step = f64::from(rate) / f64::from(SAMPLE_RATE);
            let (origin, step) = if contiguous && first_frame != start_frame {
                (
                    native_start,
                    step * (end_frame - start_frame) as f64 / (end_frame - first_frame) as f64,
                )
            } else {
                (
                    native_start + phase + (first_frame - start_frame) as f64 * step,
                    step,
                )
            };
            let mut bytes = Vec::with_capacity((end_frame - first_frame) as usize * 4);
            for offset in 0..end_frame - first_frame {
                let pos = (origin + offset as f64 * step).clamp(low as f64, (high - 1) as f64);
                let i = pos as usize;
                let t = (pos - i as f64) as f32;
                let next = (i + 1).min(high - 1);
                for (a, b) in samples[i].into_iter().zip(samples[next]) {
                    let value = a + (b - a) * t;
                    peak = peak.max(value.abs());
                    bytes.extend_from_slice(&pcm(value).to_le_bytes());
                }
            }
            if bytes.len() as u64 >= *budget {
                return Err(io::ErrorKind::StorageFull.into());
            }
            if self.file.is_none() {
                self.file = Some(NamedTempFile::new()?);
            }
            self.file.as_mut().unwrap().write_all(&bytes)?;
            self.present = true;
            self.bytes += bytes.len() as u64;
            *budget -= bytes.len() as u64;
            if let Some(last) = self.runs.last_mut().filter(|r| r.end == first_frame) {
                last.end = end_frame;
            } else {
                self.runs.push(first_frame..end_frame);
            }
        }
        Ok((peak * 100.).round().min(100.) as u8)
    }
}

fn pcm(value: f32) -> i16 {
    (value * 32768.).round() as i16
}

impl RecordingSpool {
    /// A WASAPI render endpoint that stays silent may never produce a packet.
    pub fn mark_audio(&mut self, source: AudioSource) {
        self.audio[source].present = true;
    }

    pub fn push_audio(
        &mut self,
        source: AudioSource,
        timeline: &RecordingTimeline,
        packet: AudioPacket,
    ) -> io::Result<u8> {
        self.audio[source].append(timeline, packet, &mut self.audio_budget)
    }
}

impl RecordedClip {
    pub fn audio_sources(&self) -> AudioSources {
        AudioSources {
            system: self.audio.system.present,
            microphone: self.audio.microphone.present,
        }
    }
}

struct Reader<'a> {
    file: BufReader<File>,
    runs: &'a [Range<u64>],
    gain: f32,
}

impl Reader<'_> {
    fn mix_into(&mut self, start: u64, out: &mut [[f32; 2]], scratch: &mut [u8]) -> io::Result<()> {
        let end = start + out.len() as u64;
        while let Some(run) = self.runs.first() {
            if run.start >= end {
                break;
            }
            let offset = run.start.saturating_sub(start) as usize;
            let count = (end.min(run.end) - start.max(run.start)) as usize;
            let data = &mut scratch[..count * 4];
            self.file.read_exact(data)?;
            for (dst, src) in out[offset..].iter_mut().zip(data.chunks_exact(4)) {
                dst[0] += f32::from(i16::from_le_bytes([src[0], src[1]])) * self.gain;
                dst[1] += f32::from(i16::from_le_bytes([src[2], src[3]])) * self.gain;
            }
            if run.end > end {
                break;
            }
            self.runs = &self.runs[1..];
        }
        Ok(())
    }
}

pub(super) struct Mixer<'a> {
    readers: Vec<Reader<'a>>,
    position: u64,
    duration_ms: u64,
    scratch: Vec<u8>,
    mixed: Vec<[f32; 2]>,
    output: Vec<[i16; 2]>,
}

impl<'a> Mixer<'a> {
    pub(super) fn new(clip: &'a RecordedClip, volume: AudioMix) -> io::Result<Option<Self>> {
        let mut readers = Vec::new();
        let mut enabled = false;
        for source in AudioSource::ALL {
            let track = &clip.audio[source];
            enabled |= track.present && volume[source] != 0;
            if let Some(file) = &track.file {
                if volume[source] != 0 && !track.runs.is_empty() {
                    readers.push(Reader {
                        file: BufReader::new(file.reopen()?),
                        runs: &track.runs,
                        gain: f32::from(volume[source].min(100)) / (100. * 32768.),
                    });
                }
            }
        }
        Ok(enabled.then_some(Self {
            readers,
            position: 0,
            duration_ms: clip.duration_ms,
            scratch: Vec::new(),
            mixed: Vec::new(),
            output: Vec::new(),
        }))
    }

    /// Interleave by timestamp when both inputs are writable. AVFoundation
    /// can require either track to advance before accepting the other. After
    /// closing the video input, drain all remaining audio (next_video = None).
    pub(super) fn feed(
        &mut self,
        writer: &mut Mp4Writer,
        next_video: Option<u64>,
        cancelled: &impl Fn() -> bool,
    ) -> Result<(), String> {
        let mut stalled = std::time::Instant::now();
        let mut audio_ms = self.position * 1000 / u64::from(SAMPLE_RATE);
        loop {
            if cancelled() {
                return Err("Export cancelled".into());
            }
            let video_ready = next_video.is_some() && writer.video_ready()?;
            if video_ready && next_video.is_some_and(|pts| audio_ms >= pts) {
                return Ok(());
            }
            if audio_ms < self.duration_ms && writer.audio_ready()? {
                audio_ms = (audio_ms + 40).min(self.duration_ms);
                let samples = self
                    .until(audio_ms)
                    .map_err(|e| format!("Cannot read recorded audio: {e}"))?;
                writer.write_audio(samples)?;
                if audio_ms == self.duration_ms {
                    writer.end_audio();
                }
                stalled = std::time::Instant::now();
            } else if video_ready || (next_video.is_none() && audio_ms == self.duration_ms) {
                return Ok(());
            } else if stalled.elapsed().as_secs() >= 15 {
                return Err("Timed out waiting for MP4 inputs".into());
            } else {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }

    fn until(&mut self, end_ms: u64) -> io::Result<&[[i16; 2]]> {
        let end = end_ms * u64::from(SAMPLE_RATE) / 1000;
        let count = end.saturating_sub(self.position) as usize;
        self.scratch.resize(count * 4, 0);
        self.mixed.clear();
        self.mixed.resize(count, [0.; 2]);
        for reader in &mut self.readers {
            reader.mix_into(self.position, &mut self.mixed, &mut self.scratch)?;
        }
        self.output.clear();
        let both = self.readers.len() > 1;
        self.output.extend(self.mixed.iter().map(|frame| {
            frame.map(|x| {
                // Unity gain at normal levels, smooth saturation for overlapping
                // loud inputs without halving a voice when the desktop is quiet.
                let excess = x.abs() - 0.8;
                pcm(if both && excess > 0. {
                    x.signum() * (0.8 + 0.2 * (excess * 5.).tanh())
                } else {
                    x
                })
            })
        }));
        self.position = end;
        Ok(&self.output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AudioSource::{Microphone, System};

    fn spool() -> RecordingSpool {
        let mut spool = RecordingSpool::new(64, 48, 24, 1.).unwrap();
        spool.push_bgra(0, vec![0; 64 * 48 * 4]).unwrap().unwrap();
        spool
    }

    fn packet(host_ms: u64, duration_ms: u64, rate: u32, value: f32) -> AudioPacket {
        AudioPacket {
            host_ns: host_ms * 1_000_000,
            rate,
            samples: vec![[value; 2]; (duration_ms * u64::from(rate) / 1000) as usize],
        }
    }

    #[test]
    fn audio_inputs_share_the_disk_reserve_and_keep_complete_packets_on_exhaustion() {
        let mut spool = spool();
        let mut timeline = RecordingTimeline::default();
        timeline.resume(0);
        spool.audio_budget = 48 * 4 * 10 + 1;
        spool
            .push_audio(System, &timeline, packet(0, 10, 48_000, 0.2))
            .unwrap();
        let err = spool
            .push_audio(Microphone, &timeline, packet(0, 10, 48_000, 0.3))
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        let clip = spool.finish(50).unwrap();
        assert_eq!(clip.spool_bytes(), 64 * 48 * 4 + 48 * 4 * 10);
        assert!(clip.audio_sources().system);
        assert!(!clip.audio_sources().microphone);
    }

    #[test]
    fn late_packet_spanning_pause_excludes_paused_samples_and_pre_roll() {
        let mut spool = spool();
        let mut clock = RecordingTimeline::default();
        clock.resume(10_000_000);
        clock.pause(30_000_000);
        clock.resume(70_000_000);
        clock.pause(90_000_000);
        // A single packet arrives after stop. Loud samples outside the two
        // recording intervals must never be audible in the exported clip.
        let mut data = packet(0, 100, 48_000, 1.);
        data.samples[480..1440].fill([0.25; 2]);
        data.samples[3360..4320].fill([-0.25; 2]);
        assert_eq!(spool.push_audio(System, &clock, data).unwrap(), 25);
        let clip = spool.finish(50).unwrap();
        let mut mixer = Mixer::new(&clip, FULL_VOLUME).unwrap().unwrap();
        assert_eq!(mixer.until(20).unwrap(), &[[8192; 2]; 960]);
        assert_eq!(mixer.until(40).unwrap(), &[[-8192; 2]; 960]);
        assert_eq!(mixer.until(50).unwrap(), &[[0; 2]; 480]);
        assert_eq!(clock.elapsed_ms(NS), 40);
    }

    #[test]
    fn silent_gaps_and_overlapping_packets_do_not_move_later_samples() {
        let mut spool = spool();
        let mut clock = RecordingTimeline::default();
        clock.resume(NS);
        for (ms, value) in [(1000, 0.5), (1010, 0.25), (1100, -0.5)] {
            spool
                .push_audio(Microphone, &clock, packet(ms, 20, 44_100, value))
                .unwrap();
        }
        let clip = spool.finish(120).unwrap();
        assert_eq!(clip.spool_bytes(), 64 * 48 * 4 + 50 * 48 * 4);
        let mut mixer = Mixer::new(&clip, FULL_VOLUME).unwrap().unwrap();
        assert_eq!(mixer.until(20).unwrap(), &[[16384; 2]; 960]);
        assert_eq!(mixer.until(30).unwrap(), &[[8192; 2]; 480]);
        assert_eq!(mixer.until(100).unwrap(), &[[0; 2]; 3360]);
        assert_eq!(mixer.until(120).unwrap(), &[[-16384; 2]; 960]);
    }

    #[test]
    fn small_device_clock_jitter_does_not_insert_silence() {
        let mut clock = RecordingTimeline::default();
        clock.resume(0);
        let mut spool = spool();
        for index in 0..100 {
            let mut data = packet(index * 10, 10, 48_000, 0.5);
            if index % 2 == 1 {
                data.host_ns += 125_000;
            }
            spool.push_audio(System, &clock, data).unwrap();
        }
        let clip = spool.finish(1000).unwrap();
        let mut mixer = Mixer::new(&clip, FULL_VOLUME).unwrap().unwrap();
        assert!(mixer.until(1000).unwrap().iter().all(|&s| s == [16384; 2]));
    }

    #[test]
    fn repeated_pauses_and_44100hz_non_integral_packets_keep_absolute_time() {
        let mut clock = RecordingTimeline::default();
        let mut now = 1_200_000 * NS;
        for _ in 0..10_000 {
            clock.resume(now);
            now += 41_501_000;
            clock.pause(now);
            now += 1_234_567_890;
        }
        assert_eq!(clock.elapsed_ms(now), 415010);
        let mut spool = spool();
        let mut clock = RecordingTimeline::default();
        clock.resume(now);
        let count = 512;
        for index in 0..1200 {
            let data = AudioPacket {
                host_ns: now + index * count * NS / 44_100,
                rate: 44_100,
                samples: vec![[0.1; 2]; count as usize],
            };
            spool.push_audio(System, &clock, data).unwrap();
        }
        let expected = frames(1200 * count * NS / 44_100, SAMPLE_RATE);
        assert_eq!(spool.audio.system.runs.last().unwrap().end, expected);
        assert!(spool.audio.system.bytes / 4 >= expected - 1);
    }

    #[test]
    fn independent_gains_mute_and_soft_limit_are_repeatable() {
        let mut spool = spool();
        let mut clock = RecordingTimeline::default();
        clock.resume(0);
        spool
            .push_audio(System, &clock, packet(0, 100, 48_000, 0.5))
            .unwrap();
        spool
            .push_audio(Microphone, &clock, packet(50, 50, 44_100, 0.75))
            .unwrap();
        let clip = spool.finish(100).unwrap();
        assert!(Mixer::new(&clip, AudioMix::default()).unwrap().is_none());
        for (system, microphone, first, second) in [
            (100, 0, 16384, 16384),
            (0, 100, 0, 24576),
            (50, 50, 8192, 20480),
        ] {
            let mut mixer = Mixer::new(&clip, AudioMix { system, microphone })
                .unwrap()
                .unwrap();
            assert_eq!(mixer.until(50).unwrap(), &[[first; 2]; 2400]);
            assert_eq!(mixer.until(100).unwrap(), &[[second; 2]; 2400]);
        }
        let mut mixer = Mixer::new(&clip, FULL_VOLUME).unwrap().unwrap();
        let data = mixer.until(100).unwrap();
        assert_eq!(data[2399], [16384; 2]);
        assert!((30000..32767).contains(&data[2400][0]));
    }

    #[test]
    fn static_video_with_audio_can_cancel_and_reexport_as_mixed_or_silent() {
        use crate::recorder::export_mp4_with_mix;
        use std::cell::Cell;
        let mut spool = spool();
        let mut clock = RecordingTimeline::default();
        clock.resume(0);
        // No video changes during the entire clip. Both an initially silent
        // endpoint and an input which starts late must preserve alignment.
        spool.mark_audio(System);
        spool
            .push_audio(Microphone, &clock, packet(2_000, 500, 44_100, 0.25))
            .unwrap();
        let clip = spool.finish(5_000).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("static.mp4");
        std::fs::write(&path, b"original").unwrap();
        let polls = Cell::new(0);
        let cancelled = || {
            polls.set(polls.get() + 1);
            polls.get() > 8
        };
        let result = export_mp4_with_mix(&clip, &path, FULL_VOLUME, cancelled, |_| {});
        assert_eq!(result.unwrap_err(), "Export cancelled");
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        for mix in [
            FULL_VOLUME,
            AudioMix::default(),
            AudioMix {
                system: 100,
                microphone: 0,
            },
        ] {
            export_mp4_with_mix(&clip, &path, mix, || false, |_| {}).unwrap();
            let mp4 = std::fs::read(&path).unwrap();
            assert!(mp4.windows(4).any(|v| v == b"vide"));
            for tag in [b"soun", b"mp4a"] {
                assert_eq!(mp4.windows(4).any(|v| v == tag), mix != AudioMix::default());
            }
        }
    }
}
