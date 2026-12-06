# Dorso for Windows

**Blurs your screen when you slouch.** An unofficial Windows port of [Dorso](https://github.com/tldev/dorso).

Dorso for Windows watches your posture through your webcam. When you start slouching or leaning into the screen, it
gradually blurs your display until you sit back up. Sit well and the blur clears straight away.

[![Download](https://img.shields.io/github/v/release/TonyAttalla/dorso-windows?include_prereleases&style=for-the-badge&logo=windows&label=Download&color=0078D4)](https://github.com/TonyAttalla/dorso-windows/releases)
[![Windows build](https://img.shields.io/github/actions/workflow/status/TonyAttalla/dorso-windows/windows.yml?branch=main&style=for-the-badge&label=build)](https://github.com/TonyAttalla/dorso-windows/actions/workflows/windows.yml)

> This is a community port and is **not affiliated with the original Dorso app or its authors**.
> On a Mac? Get the original from [dorso.app](https://dorso.app/) or the
> [Mac App Store](https://apps.apple.com/us/app/posturr-posture-monitor/id6758276540?mt=12).

## Features

- **Webcam posture tracking** using the face detection built into Windows. No ML models or extra downloads.
- **Progressive warnings** that get stronger the more you slouch: full-screen **blur**, a coloured edge **glow**, a
  **solid colour**, or none.
- **Works on every monitor** and never blocks your clicks.
- **Calibrated to you.** Sit up straight and look at each corner of your screens once, and Dorso learns your good posture.
- **Catches leaning in**, not just slumping down, by noticing when your face gets closer to the screen.
- **Tray icon and taskbar button** that turn green or orange with your posture, plus a small status window.
- **Adjustable:** intensity, dead zone (how much movement is allowed), warning delay and detection speed.
- **Blur when away** (optional) for when you step away from your desk.
- **Pauses itself** when your PC is locked or asleep, and optionally on battery or when only your laptop screen is in use.
- **Pause for** 5, 10 or 30 minutes or an hour (for a call, a snack, a stretch), and it turns itself back on.
- **Start with Windows**, and a **Ctrl+Alt+P** hotkey to turn it on or off.
- **Private:** runs entirely on your PC with no network access at all.

## Install

1. Download **`dorso.exe`** (or the zip) from the [latest release](https://github.com/TonyAttalla/dorso-windows/releases).
2. Run it. It isn't code-signed yet, so Windows may say *"Windows protected your PC"*. Click **More info → Run anyway**.
3. Make sure desktop apps can use your camera:
   **Settings → Privacy & security → Camera → Let desktop apps access your camera**.
4. Follow the calibration. Nothing needs installing, and settings are kept in `%APPDATA%\Dorso`.

**Requirements:** Windows 10 version 2004 or later, or Windows 11 (64-bit), and a webcam.

## Using it

**Calibration** runs the first time you open Dorso. Sit up straight, the way you want to sit while working, and look at
the ring in each corner of each screen, pressing **Space** (or clicking) at each one. You can recalibrate any time.

**The taskbar button** shows that Dorso is running, and its icon shows your posture:
green is good, orange is slouching, grey is away, paused or off. Click it to open a status window with **Turn off** (or **Resume now** during a pause),
**Recalibrate** and **Settings** buttons. Closing that window keeps Dorso running. To quit, use **Settings → Quit**.

**The tray icon** (click `^` near the clock if it's hidden) opens the same settings menu:

| Setting | What it does |
| --- | --- |
| Pause for | Pause for 5, 10 or 30 minutes or 1 hour; **Resume now** ends it early |
| Warning style | Blur, Glow, Solid colour or None |
| Intensity | Gentle → Aggressive: how quickly the warning builds once you slouch |
| Dead zone | Strict → Loose: how far you can move before anything happens |
| Warning delay | How long you can slouch before the warning starts |
| Detection speed | 10, 4 or 2 checks a second (lower saves battery) |
| Camera | Which webcam to use |
| Blur when away | Blur the screen when nobody is in front of the camera |
| Pause on battery / Pause on the go | Stop watching when unplugged, or when only the laptop screen is on |
| Start with Windows / Show in taskbar | Launch at sign-in; keep the taskbar button |
| Preview warning | Shows the current warning style for 3 seconds |
| Open settings file | Edit every option in Notepad. Changes apply when you save |

### Tips for best results

- Put the camera roughly at eye level, facing you, with your face well lit (avoid a bright window behind you).
- Calibrate in the posture you actually want to keep, not an exaggerated one.
- If it warns too eagerly, loosen the **Dead zone** or lower the **Intensity**. If it misses slouches, do the reverse.
- If you switch cameras or move your desk setup, recalibrate.

## Privacy

Camera frames are analysed in memory on your PC and immediately discarded. Nothing is recorded, saved or sent anywhere,
and Dorso for Windows makes no network connections. The webcam light stays on while Dorso is watching, which is expected.

## How it differs from the Mac app

| | Mac (original) | Windows (this port) |
| --- | --- | --- |
| Tracking | Camera (body pose) or AirPods | Camera (face position and size) |
| Warnings | Blur, glow, border, solid | Blur, glow, solid |
| Controls | Menu bar and settings window | Tray menu, taskbar status window, settings file |
| Analytics, desk profiles | Yes | Not yet |

AirPods tracking isn't possible on Windows because there's no way for apps to read AirPods head movement.

## Status

This is an early **pre-release**. It builds and passes its tests on every change, but it's new, so expect rough edges.
If something doesn't work (the blur, your particular webcam, multi-monitor or high-DPI setups),
please [open an issue](https://github.com/TonyAttalla/dorso-windows/issues) and attach `%APPDATA%\Dorso\dorso.log`.

## Building from source

The Windows app lives in [`windows/`](windows/) and is written in Rust.

```powershell
# Install Rust from https://rustup.rs, then:
cd windows
cargo build --release   # -> windows\target\release\dorso.exe
cargo test
```

See [windows/README.md](windows/README.md) for how it works and the code layout. Every push also builds `dorso.exe`
on GitHub Actions (**Actions → windows → latest run → Artifacts**).

The rest of this repository (`Sources/`, `Tests/`, `build.sh` and so on) is the original macOS app, kept as-is so this
fork can stay in sync with upstream.

## Credits and license

Dorso was created by [tldev](https://github.com/tldev) and
[its contributors](https://github.com/tldev/dorso#contributors). This port reuses its posture-detection approach and
thresholds. Huge thanks to them for building it and releasing it under the MIT License.

Dorso for Windows is also MIT licensed. See [LICENSE](LICENSE).

Looking for another platform? **macOS:** [Dorso](https://github.com/tldev/dorso) ·
**Linux:** [postured](https://github.com/vadi2/postured) or [dorso-linux](https://github.com/Gheop/dorso-linux).
