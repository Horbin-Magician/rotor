use super::{AudioPacket, AudioSource, Feed};
use std::ffi::{c_char, c_void, CStr};

type Callback =
    unsafe extern "C" fn(*const Feed, u64, u32, *const f32, *const f32, usize, *const c_char);

extern "C" {
    fn rotor_audio_host_ns() -> u64;
    fn rotor_audio_start(
        microphone: bool,
        display: u32,
        context: *const c_void,
        callback: Callback,
    ) -> *mut c_void;
    fn rotor_audio_stop(stream: *mut c_void);
}

pub fn host_time_ns() -> u64 {
    unsafe { rotor_audio_host_ns() }
}

pub(super) struct Stream {
    handle: *mut c_void,
    // The bridge clears its callback under the same lock used for delivery
    // before this allocation can be dropped, even during a permission prompt.
    _context: Box<Feed>,
}

impl Stream {
    pub(super) fn start(source: AudioSource, display: u32, feed: Feed) -> Result<Self, String> {
        let context = Box::new(feed);
        let handle = unsafe {
            rotor_audio_start(
                source == AudioSource::Microphone,
                display,
                std::ptr::from_ref(context.as_ref()).cast(),
                receive,
            )
        };
        if handle.is_null() {
            return Err("Could not create ScreenCaptureKit audio session".into());
        }
        Ok(Self {
            handle,
            _context: context,
        })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe { rotor_audio_stop(self.handle) };
    }
}

unsafe extern "C" fn receive(
    context: *const Feed,
    host_ns: u64,
    rate: u32,
    left: *const f32,
    right: *const f32,
    count: usize,
    error: *const c_char,
) {
    let feed = &*context;
    if !error.is_null() {
        feed.fail(CStr::from_ptr(error).to_string_lossy().into_owned());
    } else if count == 0 {
        feed.ready();
    } else {
        // Pointers into AVAudioPCMBuffer are valid only during this callback.
        let samples = std::slice::from_raw_parts(left, count)
            .iter()
            .zip(std::slice::from_raw_parts(right, count))
            .map(|(&l, &r)| [l, r])
            .collect();
        feed.push(AudioPacket {
            host_ns,
            rate,
            samples,
        });
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    #[test]
    fn audio_callback_converts_native_pcm_and_preserves_host_timestamps() {
        let dir = tempfile::tempdir().unwrap();
        let test = dir.path().join("audio_callback");
        let build = Command::new("clang")
            .args([
                "-mmacosx-version-min=15.0",
                "-fobjc-arc",
                "-fblocks",
                "-O2",
                "tests/audio_callback.m",
                "-framework",
                "Foundation",
                "-framework",
                "AVFoundation",
                "-framework",
                "CoreMedia",
                "-framework",
                "ScreenCaptureKit",
                "-o",
            ])
            .arg(&test)
            .status()
            .unwrap();
        assert!(build.success());
        assert!(Command::new(test).status().unwrap().success());
    }
}
