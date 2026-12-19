use super::{AudioPacket, AudioSource, Feed};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use windows::Win32::{
    Media::{
        Audio::{
            eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
            MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR,
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
            WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
        },
        KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE},
        Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT},
    },
    System::{
        Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        },
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    },
};

pub fn host_time_ns() -> u64 {
    // WASAPI returns QPC converted to 100 ns units. Raw QPC ticks need the
    // actual counter frequency, which varies across hardware.
    static FREQUENCY: LazyLock<u64> = LazyLock::new(|| {
        let mut value = 0;
        unsafe { QueryPerformanceFrequency(&mut value) }.expect("QPC frequency unavailable");
        value as u64
    });
    let mut counter = 0;
    unsafe { QueryPerformanceCounter(&mut counter) }.expect("QPC unavailable");
    (counter as u128 * 1_000_000_000 / u128::from(*FREQUENCY)) as u64
}

pub(super) struct Stream {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Stream {
    pub(super) fn start(source: AudioSource, _: u32, feed: Feed) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let worker = thread::Builder::new()
            .name(format!("rotor-audio-{source:?}"))
            .spawn(move || unsafe {
                // All WASAPI interfaces, including GetBuffer/ReleaseBuffer, stay
                // in this apartment and are released before CoUninitialize.
                if let Err(error) = CoInitializeEx(None, COINIT_MULTITHREADED).ok() {
                    feed.fail(error.to_string());
                    return;
                }
                if let Err(error) = capture(source, &feed, &cancelled) {
                    feed.fail(error.to_string());
                }
                CoUninitialize();
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

unsafe fn capture(
    source: AudioSource,
    feed: &Feed,
    stop: &AtomicBool,
) -> Result<(), Box<dyn std::error::Error>> {
    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let (flow, flags) = match source {
        AudioSource::System => (eRender, AUDCLNT_STREAMFLAGS_LOOPBACK),
        AudioSource::Microphone => (eCapture, 0),
    };
    let device = devices.GetDefaultAudioEndpoint(flow, eConsole)?;
    let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
    let mix = client.GetMixFormat()?;
    let format = Format::read(mix);
    let initialized = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, mix, None);
    CoTaskMemFree(Some(mix.cast()));
    let format = format?;
    initialized?;
    let input: IAudioCaptureClient = client.GetService()?;
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    client.Start()?;
    feed.ready();
    let result = read_packets(&input, format, feed, stop);
    let _ = client.Stop();
    Ok(result?)
}

unsafe fn read_packets(
    input: &IAudioCaptureClient,
    format: Format,
    feed: &Feed,
    stop: &AtomicBool,
) -> windows::core::Result<()> {
    let mut next_ns = 0u64;
    while !stop.load(Ordering::Acquire) {
        if input.GetNextPacketSize()? == 0 {
            // A silent render endpoint may not deliver packets at all.
            thread::sleep(Duration::from_millis(4));
            continue;
        }
        let mut data = std::ptr::null_mut();
        let (mut frames, mut flags, mut qpc) = (0, 0, 0);
        input.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
        if frames == 0 {
            continue;
        }
        let duration = u64::from(frames) * 1_000_000_000 / u64::from(format.rate);
        let host_ns = if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 || qpc == 0 {
            let estimate = host_time_ns().saturating_sub(duration);
            if estimate.abs_diff(next_ns) < 20_000_000 {
                next_ns
            } else {
                estimate
            }
        } else {
            qpc.saturating_mul(100)
        };
        next_ns = host_ns.saturating_add(duration);
        let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
        let samples = if silent {
            Vec::new()
        } else {
            let bytes = std::slice::from_raw_parts(data, frames as usize * format.stride);
            bytes
                .chunks_exact(format.stride)
                .map(|frame| format.stereo(frame))
                .collect()
        };
        input.ReleaseBuffer(frames)?;
        if !silent {
            feed.push(AudioPacket {
                host_ns,
                rate: format.rate,
                samples,
            });
        }
    }
    Ok(())
}

struct Format {
    rate: u32,
    stride: usize,
    bytes: usize,
    float: bool,
    mask: u32,
}

impl Format {
    unsafe fn read(mix: *const WAVEFORMATEX) -> Result<Self, &'static str> {
        let fmt = *mix;
        let (float, mask) = match u32::from(fmt.wFormatTag) {
            WAVE_FORMAT_PCM => (false, 0),
            WAVE_FORMAT_IEEE_FLOAT => (true, 0),
            WAVE_FORMAT_EXTENSIBLE if fmt.cbSize >= 22 => {
                let ext = *mix.cast::<WAVEFORMATEXTENSIBLE>();
                let sub = ext.SubFormat;
                if sub != KSDATAFORMAT_SUBTYPE_PCM && sub != KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                    return Err("Unsupported WASAPI audio subtype");
                }
                (sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, ext.dwChannelMask)
            }
            _ => return Err("Unsupported WASAPI audio format"),
        };
        let bytes = usize::from(fmt.wBitsPerSample / 8);
        let stride = usize::from(fmt.nBlockAlign);
        let rate = fmt.nSamplesPerSec;
        if !matches!(fmt.wBitsPerSample, 16 | 24 | 32)
            || (float && bytes != 4)
            || fmt.nChannels == 0
            || stride != bytes * usize::from(fmt.nChannels)
            || !(8_000..=384_000).contains(&rate)
        {
            return Err("Invalid WASAPI audio layout");
        }
        Ok(Self {
            rate,
            stride,
            bytes,
            float,
            mask,
        })
    }

    fn stereo(&self, frame: &[u8]) -> [f32; 2] {
        let mut output = [0.; 2];
        let mut mask = self.mask;
        for (i, bytes) in frame.chunks_exact(self.bytes).enumerate() {
            let value = match bytes {
                [a, b] => f32::from(i16::from_le_bytes([*a, *b])) / 32768.,
                [a, b, c] => i32::from_le_bytes([0, *a, *b, *c]) as f32 / 2147483648.,
                [a, b, c, d] if self.float => f32::from_le_bytes([*a, *b, *c, *d]),
                [a, b, c, d] => i32::from_le_bytes([*a, *b, *c, *d]) as f32 / 2147483648.,
                _ => unreachable!(),
            };
            if self.stride == self.bytes {
                return [value, value];
            }
            // WAVEFORMATEXTENSIBLE orders channels by speaker-mask bit.
            let speaker = if mask == 0 {
                i
            } else {
                let bit = mask.trailing_zeros();
                mask &= mask - 1;
                bit as usize
            };
            match speaker {
                0 | 1 => output[speaker] += value,
                3 => {} // omit the dedicated LFE channel
                4 | 6 | 9 => output[0] += value * 0.707,
                5 | 7 | 10 => output[1] += value * 0.707,
                _ => {
                    output[0] += value * 0.707;
                    output[1] += value * 0.707;
                }
            }
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm24_mono_and_surround_center_are_audible_on_both_channels() {
        let mono = Format {
            rate: 44_100,
            bytes: 3,
            stride: 3,
            float: false,
            mask: 0,
        };
        assert_eq!(mono.stereo(&[0, 0, 128]), [-1.; 2]);
        let surround = Format {
            rate: 48_000,
            bytes: 4,
            stride: 24,
            float: true,
            mask: 0x3f,
        };
        let bytes: Vec<_> = [0f32, 0., 1., 1., 0., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        assert_eq!(surround.stereo(&bytes), [0.707; 2]);
    }
}
