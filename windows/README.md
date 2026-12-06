# Dorso for Windows (unofficial)

An unofficial Windows port of [Dorso](https://github.com/tldev/dorso) (MIT), the macOS app that **blurs your screen when you slouch**.
Written in Rust. It uses only built-in Windows APIs, so there are no ML models, runtimes or DLLs to ship: one ~1 MB `.exe`.

Everything runs locally. No accounts, no network, and camera frames never leave memory.

## Requirements

- Windows 10 version 2004 (May 2020 Update) or later, or Windows 11, x64
- A webcam
- Camera access for desktop apps: **Settings → Privacy & security → Camera → Let desktop apps access your camera**

## Using it

1. Run `dorso.exe`. On first launch it explains itself and starts **calibration**: sit up straight and look at the ring in
   each corner of every screen, pressing **Space** (or clicking) at each one. **Esc** cancels.
2. Dorso lives in the system tray (click the `^` arrow if you don't see it). The icon shows your state:
   green = good posture, orange = slouching, grey = away/paused/off, blue = calibrating.
3. Dorso also keeps a button on the taskbar so you can see it's running. Its icon changes with your posture.
   Click it for a small status window with **Turn off/on**, **Recalibrate** and **Settings…**. Closing that window
   keeps Dorso running; quit from Settings. Right-click the button → *Pin to taskbar* to keep it there.
4. Slouch and the screen gradually blurs. Sit up and it clears.

Click the tray icon for the menu:

| Item | What it does |
| --- | --- |
| Enabled | Master on/off (also **Ctrl+Alt+P** by default) |
| Pause for | Pause for 5, 10 or 30 minutes or 1 hour, then resume automatically. **Resume now** ends it early |
| Recalibrate… | Re-run the corner calibration |
| Warning style | Blur (default), Glow (coloured edge glow), Solid colour, or None |
| Intensity | Gentle → Aggressive: how fast the warning ramps up past the dead zone |
| Dead zone | Strict → Loose: how far you can move before any warning |
| Warning delay | Slouch this long before the warning starts |
| Detection speed | 10 / 4 / 2 checks per second (lower saves battery) |
| Camera | Pick a camera (switching starts a recalibration) |
| Blur when away | Blur the screen when nobody is in front of the camera |
| Pause on battery | Stop watching while unplugged |
| Pause on the go | Stop watching when the laptop screen is the only display |
| Start with Windows | Launch at sign-in |
| Show in taskbar | Keep the taskbar button (on by default); turn off for tray-only |
| Preview warning (3 s) | Shows the current warning style so you can see what it looks like |
| Open settings file | Opens `%APPDATA%\Dorso\config.toml` in Notepad. Edits apply as soon as you save |

Dorso also pauses automatically (and turns the camera off) while the PC is locked or asleep.
A small log is kept at `%APPDATA%\Dorso\dorso.log` for troubleshooting.

## How it works

- **Camera** (`src/win/camera.rs`): `MediaCapture` + `MediaFrameReader` grab frames on a background thread, and the
  built-in `Windows.Media.FaceAnalysis.FaceDetector` finds your face. The camera is opened in *shared* mode first, so
  Teams/Zoom can keep using it, falling back to exclusive mode if needed.
- **Posture engine** (`src/engine.rs`): a line-by-line port of Dorso's camera logic, with the same thresholds. The lowest
  head position seen during calibration is the "bad posture" line; dropping below it by more than the dead zone is a
  slouch. The face getting >5% bigger than the calibrated size counts as leaning toward the screen. Readings are
  smoothed over 5 frames, it takes 8 bad frames to warn and 5 good ones to clear, and the warning follows
  `severity^(1/intensity)`. The engine is plain Rust and unit-tested on any OS (`cargo test`).
- **Blur** (`src/win/overlay.rs`): one click-through, always-on-top layered window per monitor. The window is excluded
  from screen capture (`WDA_EXCLUDEFROMCAPTURE`), which lets it capture the screen *beneath itself*. It shrinks that 8×,
  box-blurs it, scales it back up and displays it, refreshing ~15×/s only while visible. If your Windows is too old for
  capture exclusion, it dims instead.
- **Tray, calibration, settings** (`src/win/app.rs`, `tray.rs`, `calibration.rs`, `src/config.rs`): plain Win32.

### Differences from the macOS app

- Camera tracking uses face detection (Dorso's fallback path) rather than Vision body pose, since Windows has no
  built-in body-pose API. In practice the signal is the same: head height plus face size.
- **No AirPods mode**: Windows has no API for AirPods head tracking.
- Settings live in the tray menu plus a TOML file instead of a settings window. Analytics, desk profiles and
  onboarding screens aren't ported.

## Building

On Windows (recommended):

```powershell
# Install Rust from https://rustup.rs (MSVC toolchain), then, from the repo root:
cd windows
cargo build --release
# -> windows\target\release\dorso.exe
cargo test
```

Cross-compiling from Linux with MinGW (`gcc-mingw-w64-x86-64`):

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
```

The repo's `.github/workflows/windows.yml` builds and tests on `windows-latest` and uploads `dorso.exe` as an artifact
(Actions → windows → latest run → Artifacts). Actions must be enabled on the fork first.

To regenerate the app icon after changing `src/art.rs`: `cargo test -- --ignored write_app_icon`.

## Status

Early pre-release. The posture engine, settings and pixel code are unit-tested, and every push is built and tested on
GitHub's Windows runners. Areas most worth reporting problems with:

- the blur appearing "frozen" or dark instead of blurring what's beneath it
- particular webcams, or the camera failing to start alongside other apps
- calibration and overlays on multi-monitor or high-DPI setups

## License

MIT, like the original. See [LICENSE](LICENSE). Dorso for macOS is by its contributors at
[tldev/dorso](https://github.com/tldev/dorso).
