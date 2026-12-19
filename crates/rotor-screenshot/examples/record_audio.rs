//! Synthetic A/V sync fixture. No screen, microphone, or profile access.
//! Output is four seconds: red + 440 Hz, blue + 880 Hz, green + both,
//! black + silence. A two-second 1800 Hz tone is paused out.
use rotor_common::recording::AudioSource;
use rotor_platform::audio::AudioPacket;
use rotor_screenshot::recorder::{
    export_mp4_with_mix, AudioMix, RecordingSpool, RecordingTimeline,
};
use std::{f32::consts::TAU, path::PathBuf};

fn main() -> Result<(), String> {
    let dir = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("Pass a new output directory")?,
    );
    std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let mut spool = RecordingSpool::new(320, 180, 24, 1.)?;
    let mut clock = RecordingTimeline::default();
    let second = 1_000_000_000;
    clock.resume(second);
    clock.pause(2 * second);
    clock.resume(4 * second);
    clock.pause(7 * second);
    for (n, color) in [
        (1, [0, 0, 255, 255]),
        (4, [255, 0, 0, 255]),
        (5, [0, 255, 0, 255]),
        (6, [0, 0, 0, 255]),
    ] {
        spool
            .push_bgra(clock.elapsed_ms(n * second), color.repeat(320 * 180))?
            .map_err(|e| format!("{e:?}"))?;
    }
    for (source, rate, hz) in [
        (AudioSource::System, 48_000, 440.),
        (AudioSource::Microphone, 44_100, 880.),
    ] {
        for i in 0..500 {
            let samples = (0..rate / 100)
                .map(|j| {
                    let freq = match (i / 100, source) {
                        (1 | 2, _) => 1800.,
                        (0, AudioSource::System) | (3, AudioSource::Microphone) | (4, _) => hz,
                        _ => 0.,
                    };
                    let t = (i * (rate / 100) + j) as f32 / rate as f32;
                    [0.3 * (TAU * freq * t).sin(); 2]
                })
                .collect();
            spool
                .push_audio(
                    source,
                    &clock,
                    AudioPacket {
                        host_ns: second + u64::from(i) * 10_000_000,
                        rate,
                        samples,
                    },
                )
                .map_err(|e| e.to_string())?;
        }
    }
    let clip = spool.finish(clock.elapsed_ms(7 * second))?;
    for (name, system, microphone) in [
        ("mixed", 100, 100),
        ("mic", 0, 100),
        ("system", 100, 0),
        ("silent", 0, 0),
    ] {
        export_mp4_with_mix(
            &clip,
            &dir.join(format!("{name}.mp4")),
            AudioMix { system, microphone },
            || false,
            |_| {},
        )?;
    }
    Ok(())
}
