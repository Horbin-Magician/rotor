"""Decode the synthetic native MP4 exports on macOS or Windows. Requires ffmpeg and ffprobe."""
from array import array
import json
import math
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
RATE = 48_000


def decode(path, *args):
    return subprocess.check_output(
        ["ffmpeg", "-loglevel", "error", "-i", str(path), *args, "-"]
    )


def amplitude(samples, frequency):
    omega = 2 * math.pi * frequency / RATE
    real = sum(x * math.cos(i * omega) for i, x in enumerate(samples))
    imag = sum(x * math.sin(i * omega) for i, x in enumerate(samples))
    return 2 * math.hypot(real, imag) / len(samples)


def check(path):
    info = json.loads(subprocess.check_output([
        "ffprobe", "-loglevel", "error", "-show_streams", "-of", "json", str(path)
    ]))
    streams = info["streams"]
    audio = path.stem != "silent"
    expected = ["aac", "h264"] if audio else ["h264"]
    assert sorted(s["codec_name"] for s in streams) == expected, path
    for stream in streams:
        # Allow a frame of AAC priming/padding on each end.
        assert abs(float(stream["duration"]) - 4) < 0.05, stream
        assert abs(float(stream["start_time"])) < 0.05, stream
        if stream["codec_name"] == "aac":
            assert int(stream["sample_rate"]) == RATE and stream["channels"] == 2
    video = decode(path, "-map", "0:v:0", "-vf", "fps=25,scale=1:1,format=rgb24", "-f", "rawvideo")
    samples = array("f")
    if audio:
        samples.frombytes(decode(path, "-map", "0:a:0", "-f", "f32le", "-ac", "1", "-ar", str(RATE)))
    for n, primary in enumerate([0, 2, 1, None]):
        # Probe both sides of every transition, including the resume at 1 s.
        for offset in [2, 22]:
            start = (25 * n + offset) * 3
            rgb = video[start:start + 3]
            assert len(rgb) == 3
            assert (max(rgb) < 20 if primary is None else rgb[primary] > 220), (path, n, rgb)
            if not audio:
                continue
            start = n * RATE + offset * RATE // 25
            chunk = samples[start:start + RATE // 25]
            assert len(chunk) == RATE // 25
            for hz, present in [
                (440, n in (0, 2) and path.stem in ("system", "mixed")),
                (880, n in (1, 2) and path.stem in ("mic", "mixed")),
                (1800, False),  # played only while paused
            ]:
                power = amplitude(chunk, hz)
                assert (power > 0.15 if present else power < 0.035), (path, n, offset, hz, power)
    print(f"{path.name} passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        directory = Path(temp) / "exports"
        subprocess.run([
            "cargo", "run", "--locked", "-p", "rotor-screenshot", "--example", "record_audio",
            "--", str(directory)
        ], cwd=ROOT, check=True)
        for name in ["system", "mic", "mixed", "silent"]:
            check(directory / f"{name}.mp4")
