<p align="center">
  <img src="docs/images/vivid-banner.svg" alt="VIvid: GTA VI, native on Mac, with Rust and Metal. No Wine, no CrossOver, no D3DMetal." width="100%">
</p>

<h1 align="center">VIvid</h1>

<p align="center">
<b>GTA VI, running natively on Apple Silicon.</b><br>
No Wine, no CrossOver, no Game Porting Toolkit: the game's code runs in our own process, under Rosetta or recompiled to arm64, and its GPU work goes straight to Metal.
</p>

<p align="center">
<img alt="Apple Silicon M1 or newer" src="https://img.shields.io/badge/Apple%20Silicon-M1%2B-555555">
<img alt="macOS 15 or newer" src="https://img.shields.io/badge/macOS-15%2B-blue">
<img alt="Status: the prologue runs, not playable yet" src="https://img.shields.io/badge/status-prologue%20runs%2C%20not%20playable-orange">
<img alt="GPL-3.0 licence" src="https://img.shields.io/badge/licence-GPL--3.0-lightgrey">
</p>

<p align="center">
  <img src="https://github.com/Deya012/VIvid/releases/download/media-2026-11-30/prison-yard-scenery-on.png" alt="The prologue's prison yard at sunset: buildings, fence, watchtower and the player in an inmate uniform" width="100%"><br>
  <sub>The prologue in native arm64, captured on an M4 Mac with 16 GB. Experimental scenery option on.</sub>
</p>

> [!IMPORTANT]
> **Not playable yet.** The game boots, plays its boot movie and shows every menu and setup screen with sound, keyboard and controllers. It loads story mode and runs into the prologue. The world is still too dark, missing pieces and slow.
>
> **No game files are included here, ever.** You need your own legally obtained copy of the game.

VIvid was called *Native VIctory for macOS* until December 2026. The code still uses the old internal names (`victory` binary, `victory-*` crates, `VICTORY_*` settings); they will change later, in one step.

## Contents

- [Why native?](#why-native)
- [Where we are](#where-we-are)
- [See it](#see-it)
- [Quick start](#quick-start)
- [Controls](#controls)
- [Reporting a run](#reporting-a-run)
- [Contributing](#contributing)
- [Documentation](#documentation)
- [Legal](#legal) · [Credits](#credits)

## Why native?

The usual way to play Windows games on a Mac stacks Wine, a Direct3D 12 layer and Apple's D3DMetal under the game. VIvid removes those layers:

| Layer | Wine route | VIvid |
| --- | --- | --- |
| Game code (x86-64) | Wine process under Rosetta | Our own process, under Rosetta or recompiled ahead of time to arm64 |
| Windows and Xbox system calls | Wine and an emulator | About 1,000 functions reimplemented in Rust for macOS |
| Console graphics (D3D12.X) | D3D12 → D3DMetal → Metal | Straight to Metal |
| Console shaders (GFX10) | → DXIL → D3DMetal | → DXIL → Apple Metal Shader Converter |

Fewer layers means fewer places for things to break and less time lost on each frame.

<p align="center">
  <img src="docs/images/how-it-works.svg" alt="The game's own code, from your copy, calls a Rust runtime that uses macOS and a graphics layer that uses Metal; console shaders are translated to Metal." width="100%">
</p>

## Where we are

The experimental [Android APK](apps/android/README.md) runs a synthetic x86-64 PE entry on arm64 using Bionic Box64. The game milestones below apply to macOS.

Our own estimates, on a 16 GB M4. A number only goes up with proof: a measurement, a test that failed before the fix and passes after, or paired screenshots.

<p align="center">
  <img src="docs/images/progress.svg" alt="About 55 percent done by our own estimate: boot and menus 95, native arm64 85, shaders 97, story mode 80, stability 75, memory 70, scenery 60, characters 45, light 40, speed 10." width="100%">
</p>

| Area | Done | What is left |
| --- | --- | --- |
| Shader translation | about 97% | 636 of 21,617 shaders still refused, and a refused shader's work is skipped |
| Boot, movies and menus | about 95% | A screen-by-screen defect list, a short audio gap when the stream reopens, mouse support |
| Native arm64 | about 85% | Release build, install in one command, full comparison against x86, long runs |
| Story mode | about 80% | Finish the prologue, then get the next cutscene past its known crash |
| Stability | about 75% | Three 30-minute runs in the world without a crash |
| Memory on 16 GB | about 70% | Hold 30 minutes with more than 10% free |
| Scenery | about 60% | No missing walls or floors in the opening courtyard and room |
| Characters | about 45% | Hair, faces and necks that stay stable from frame to frame |
| Lighting | about 40% | Lit interiors without a substitute, no haze outdoors |
| Frame rate | about 10% | About 1 to 3 fps in the world today; the first goal is 10, then 30 |

Open problems, with what we know about each one, are in **[docs/ROADMAP.md](docs/ROADMAP.md)**.

## See it

<table>
  <tr>
    <td width="50%" align="center"><img src="https://github.com/Deya012/VIvid/releases/download/media-2026-11-30/prison-yard-scenery-off.png" alt="The yard without the scenery option"><br><sub><b>Before.</b> Almost no scenery.</sub></td>
    <td width="50%" align="center"><img src="https://github.com/Deya012/VIvid/releases/download/media-2026-11-30/prison-yard-scenery-on.png" alt="The yard with the scenery option"><br><sub><b>After.</b> The same place, scenery option on.</sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><img src="https://github.com/Deya012/VIvid/releases/download/v0.1.0/prison-yard-1080p.png" alt="The prison yard at 1080p in the published build"><br><sub><b>In game at 1080p</b>, in the first published build.</sub></td>
    <td width="50%" align="center"><img src="https://github.com/Deya012/VIvid/releases/download/media-2026-11-30/launcher-play.png" alt="The launcher's Play page"><br><sub><b>The launcher</b>, shown with demonstration data (before the rename).</sub></td>
  </tr>
</table>

## Quick start

You need:

- an Apple Silicon Mac (M1 or newer) with macOS 15 or newer and about 20 GB free;
- [rustup](https://rustup.rs) (not Homebrew's `rust` package);
- Apple's free [Metal Shader Converter](https://developer.apple.com/metal/shader-converter/) 3.0 or newer;
- your own copy of the Xbox Series game files.

**1. Get the code and build it.**

```bash
git clone https://github.com/Deya012/VIvid.git
```

```bash
cd VIvid && tools/macos/native-setup.sh
```

The setup script checks the Xcode command line tools, rustup, Rosetta and the Metal Shader Converter, tells you exactly what is missing, then builds the game host.

**2. Run the game.** Either open the launcher:

```bash
apps/launcher-macos/build-app.sh && open "apps/launcher-macos/build/VIvid.app"
```

or run it from the terminal:

```bash
tools/macos/run-native.sh /path/to/your/game/folder
```

Point it at the folder that holds `game_scarlett_master.exe`. After a few seconds of black while it loads, the boot movie plays, then the menus. The full log is saved under `runs/`. Add `--headless` to run without a window, or `--seconds 60` to stop after a minute.

## Controls

Click the window first. The keyboard drives the game's gamepad:

| Keys | Pad |
| --- | --- |
| Enter, Space | A |
| Escape, Backspace | B |
| X, Y | X, Y |
| Arrow keys | D-pad |
| W A S D | left stick |
| Tab | Menu (Start) |
| Q, E | left, right shoulder |
| Z, C | left, right trigger |

Xbox, DualShock 4 and DualSense controllers work over USB or Bluetooth while the window is in front. On a PlayStation pad, Cross, Circle, Square and Triangle are A, B, X and Y, and Options is Menu. With several controllers, the one you used last wins.

## Reporting a run

`tools/macos/tester-report.sh` takes the newest log, replaces your home folder, user name and Mac's name, gzips it into `~/victory-reports/` and prints a report with your Mac, the commit and a run summary. It uploads nothing. Other paths, such as a disk named after you, are left as they are: read the file before you share it. Reports from every kind of Mac (M1 to M5, 8 GB to 128 GB) help.

## Contributing

- **Testers:** run the game and send a report. No coding needed.
- **Graphics and Metal:** refused shaders, lighting, frame rate, GPU memory on 16 GB Macs.
- **Compilers:** the arm64 recompiler (memory ordering, SSE, exceptions).
- **Rust and systems:** missing system calls, speed, tests.

Start with **[CONTRIBUTING.md](CONTRIBUTING.md)**, then pick something from [docs/ROADMAP.md](docs/ROADMAP.md). Every fix comes with a test that fails without it.

## Documentation

| Document | What it covers |
| --- | --- |
| [docs/ROADMAP.md](docs/ROADMAP.md) | Open problems, what is known, where to start |
| [docs/native-host.md](docs/native-host.md) | The native host in depth: loader, system calls, findings, every diagnostic switch |
| [docs/metal-backend.md](docs/metal-backend.md) | The Metal backend and the Metal Shader Converter |
| [docs/architecture.md](docs/architecture.md) | Overall design |
| [docs/asset-policy.md](docs/asset-policy.md) | What may and may not be committed |
| [apps/launcher-macos/README.md](apps/launcher-macos/README.md) | The VIvid launcher app |

## Legal

This project contains no game code, assets, keys, or Microsoft or Apple SDK files, and never will. It is built from documentation, observation and clean-room analysis. Do not post game files or links to them in issues or pull requests.

Not affiliated with or endorsed by Rockstar Games, Take-Two Interactive, Microsoft or Apple. All trademarks belong to their owners.

## Credits

VIvid builds on [VIctory](https://github.com/Marvisak/VIctory) by Marvisak and its contributors, on [VIctory for macOS](https://github.com/pragyaangaur/VIctory-macOS) by Pragyaan Gaur and its contributors, and on Native VIctory for macOS, where this port started. Their full history is kept in this repository. Code ported from other projects names its author and commit, and everyone whose work is here is listed in [CONTRIBUTORS.md](CONTRIBUTORS.md). Licensed under the [GPL-3.0](LICENSE).
