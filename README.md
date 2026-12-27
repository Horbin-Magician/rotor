<p align="center"><img width="100" src="./assets/icons/icon.png" alt="Rotor logo"></p>

# Rotor

A native desktop toolbox built with Rust, GPUI and gpui-component.

[中文](doc/README_CN.md) · [Validation status](doc/validation-status.md) · [Packaging and recovery](native/README.md)

## Features

- Indexed file search with keyboard navigation, exclusions and Windows administrator launch.
- Multi-display screenshots, pinned images, crop/zoom, pen/rectangle/arrow/text annotations, PNG and clipboard export.
- Region recording with optional system sound, microphone narration and mixed MP4 audio, plus silent animated GIF export.
- Local Chinese/English OCR using bundled ONNX models; annotations use installed system fonts.
- Input and selection translation with Google or AI translation, using global DeepSeek, OpenAI, Claude and custom provider settings.
- Configurable quick actions, shortcut recording, automatic settings saves, light/dark themes and English/Chinese interfaces.
- Native tray, single-instance handling, startup integration and signed updater verification.

If your profile uses the old DeepSeek or custom URL engine, choose Google or AI translation in **Settings → Translation**. For AI translation, configure the provider in **Settings → AI**. Rotor leaves the old settings in the profile and ignores the old credentials.

## Current platform status

Rotor supports only Windows and macOS. Linux and other operating systems are not supported.
Display enumeration, screen capture and window geometry use native APIs in `rotor-platform`.

Release drafts default to Windows x64 and macOS arm64 (macOS 15.0+).
See [validation status](doc/validation-status.md) for executed checks, installation
results and pending manual acceptance. A CI matrix entry is not platform acceptance.

Rotor keeps its version-independent name and `.rotor` production profile path,
with no 2.x import or in-place upgrade. Both app identities check the
`native-update.json` attached to the latest GitHub release.

Current [native interface screenshots](doc/screenshots/README.md) show search,
annotation, translation and settings using synthetic data.

## Code structure

[`rotor-ui`](crates/rotor-ui/src) handles input and rendering and submits work to
[`rotor-runtime`](crates/rotor-runtime/src/services.rs). Workers return typed
`RuntimeEvent` values. [`rotor-desktop`](crates/rotor-desktop/src/dispatch.rs)
owns windows and checks request and window identities before delivering results.

| Workflow | Responsibilities |
| --- | --- |
| Settings | The runtime orders writes. `rotor-common` atomically replaces the TOML file before publishing the new shared snapshot. |
| Capture and pins | `rotor-platform` calls native APIs. `rotor-screenshot` coordinates capture, region detection, OCR, recording and pin storage. `rotor-canvas` handles annotations and composition. |
| Search, translation and updates | `rotor-searcher` manages indexing and pagination. `rotor-translator` handles translation and chat. `rotor-updater` verifies updates and hands off installation. |

## Development

Requirements: the Rust toolchain pinned in `rust-toolchain.toml`, MSVC C++ Build Tools and a Windows SDK on Windows. NSIS 3.11 is needed for Windows packaging. Node.js, Yarn, a browser runtime and frontend build commands are not required for native builds.

```powershell
cargo run -p rotor-desktop -- --no-elevate --data-dir target/dev-profile
cargo fmt --all -- --check
cargo check --workspace --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

All application and shared crates live under `crates/`; models and icons are under `assets/`. `xtask/` owns versioning, staging, packaging and signature verification; `native/` contains distribution recipes.

The default development identity uses `.rotor-dev`. The `production` feature selects the production identity and its `.rotor` profile. `--data-dir` or `ROTOR_DATA_DIR` selects an explicit profile.

Development builds, including `cargo build --release`, fall back to this checkout's `assets/` when no deployed assets are found. This lookup is independent of the working directory. `--resource-dir` or `ROTOR_RESOURCE_DIR` explicitly overrides the resource root. Production builds require deployed assets (or an explicit override) and never fall back to the build checkout; use the staging commands below when distributing the app.

## Screen recording

Use the screenshot shortcut, press **R**, then select an area. Before selecting, click **System** (**S**) or **Microphone** (**M**) to enable either or both. Both start off. Rotor remembers your choices and shows them before the next recording. The area limits the picture only. System sound can include other apps and notifications. Use headphones to keep speakers out of the microphone.

- The live toolbar has the same two switches and input meters. Click it to focus keyboard controls. **Space** pauses or resumes. **Enter** stops. While paused the inputs stay open for immediate resume, and paused samples are discarded.
- Allow screen and system audio recording and microphone access when requested. If an input fails, check permissions and the default device, then click the warning icon to retry. Other inputs and video continue.
- Set each recorded source to 0–100% before saving MP4. Both enabled sources mix into one stereo AAC track. Set both to 0% for silent video. You can export again with a different mix until you close the recording.

For a synthetic sync check, run `python3 scripts/test-record-audio.py` (use `python` on Windows). Only this optional check uses `ffmpeg` and `ffprobe` to decode the native exports. It needs no screen or microphone access.

## Keyboard shortcuts

In Settings, click a shortcut to record it. Press `Esc` to cancel.

- Press one combination and wait 1.2 seconds to save it, or press a second combination within that time, such as `Ctrl+K` then `Ctrl+S`.
- To use a modifier alone, press and release it within 300 ms. For a double tap, tap the same modifier again within 400 ms.
- Disable a built-in shortcut to keep its keys for later. Re-enabling it checks for conflicts again. Use **…** to clear a binding, restore a default or assign `Esc` to a pin action. Clearing a quick action's shortcut disables the action.
- On Windows, record `PrintScreen` or select it from the menu for a global shortcut. Windows or another app may already reserve it.

Global shortcuts include quick actions. Pins have a separate set. Within each set, enabled shortcuts cannot duplicate another shortcut or serve as its first step. Assign taps on a given modifier to just one set so a single release cannot trigger two actions.

Rotor checks global modifier taps only when needed and records no typed text. Very brief taps may be missed. On Windows, mouse movement can interrupt a tap.

A global sequence reserves its second combination only briefly after the first. Press `Esc` to cancel. On Windows, ordinary keys typed in other apps may not interrupt the sequence.

Settings shows the keys to press. Development builds add Alt (Option on macOS) only to the first combination of a global shortcut. Modifier taps stay unchanged. Pass `--production-shortcuts` to use the stored keys without changing profiles.

| Action | Stored Windows shortcut | Effective development shortcut |
|---|---|---|
| File search | Ctrl+Shift+F | Ctrl+Alt+Shift+F |
| Screenshot | Ctrl+Shift+S | Ctrl+Alt+Shift+S |
| Selection translation | Ctrl+Shift+D | Ctrl+Alt+Shift+D |
| Input translation | Ctrl+Shift+W | Ctrl+Alt+Shift+W |

On macOS, the stored shortcuts above use Cmd+Shift+F/S/D/W. Selection translation copies with Cmd+C.

In development mode, Ctrl+Alt+Shift+G opens Settings. Pin defaults are S to save, Enter to copy, H to hide and Esc to close. Text editing handles confirmation and cancellation separately.

## Build a native package

```powershell
cargo run -p xtask -- build
cargo run -p xtask -- stage target/native-stage
cargo run -p xtask -- verify target/native-stage
$env:NSIS_MAKENSIS = 'C:/Program Files (x86)/NSIS/makensis.exe'
cargo run -p xtask -- package target/native-stage target/native-package
```

Use new stage/package directories. For production identity, pass `--production` to both build and stage. Follow [native/README.md](native/README.md) for signatures, native update recovery and silent installation checks.

The root `Cargo.toml` defines the version. Run `cargo run -p xtask -- version` to inspect it.
Commit `doc/releases/<version>.md` before running `scripts/bump-version.py` as described in
[release operations](native/release-operations.md). The default operation commits, tags
and pushes. Use `--dry-run` to preview or `--no-push` to keep the release local.

## Contributing and license

Keep business crates free of GPUI, Tauri and WebView dependencies. Use isolated synthetic profiles for tests and preserve user data during failures and recovery.

[MIT License](LICENSE). Text annotations use installed system fonts.
