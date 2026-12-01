<p align="center">
  <img src="docs/images/gta6-macos-banner.svg" alt="GTA 6 (GTA VI) running natively on macOS with Metal and Rust, on Apple Silicon Macs" width="100%">
</p>

<h1 align="center">GTA 6 Native macOS: Metal + Rust</h1>

<p align="center">
  <b>GTA VI (GTA 6)'s Xbox Series build, running natively on a Mac with Metal and Rust.</b><br>
  The console's own x86-64 code runs in our process, its system calls are rewritten in Rust for macOS,<br>
  and its GPU work, shaders included, goes straight to Metal.
</p>

<p align="center">
  <img alt="Actively developed" src="https://img.shields.io/badge/status-actively%20developed-2ea44f">
  <img alt="Native Metal" src="https://img.shields.io/badge/graphics-native%20Metal-black">
  <img alt="Runtime written in Rust" src="https://img.shields.io/badge/runtime-Rust-b7410e">
  <img alt="The prologue loads and the player has control" src="https://img.shields.io/badge/prologue-in%20game%2C%20with%20control-2ea44f">
  <img alt="2 to 3 fps in the world" src="https://img.shields.io/badge/world-2--3%20fps-orange">
  <img alt="30 minutes on a 16 GB Mac with no out-of-memory error" src="https://img.shields.io/badge/16%20GB%20Mac-30%20min%2C%20no%20OOM-blueviolet">
  <img alt="Apple Silicon M1 or newer" src="https://img.shields.io/badge/Apple%20Silicon-M1%2B-555555">
  <img alt="macOS 15 or newer" src="https://img.shields.io/badge/macOS-15%2B-blue">
  <img alt="GPL-3.0" src="https://img.shields.io/badge/licence-GPL--3.0-lightgrey">
</p>

<p align="center">
  <img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/v0.1.0/prison-yard-1080p.png" alt="The prologue's prison yard at sunset, rendered natively on Metal on a 16 GB M4, with the game's prompt: Approach a cellmate to interact with them." width="90%"><br>
  <sub>The prologue's prison yard, nine minutes in, on an M4 with 16 GB. The player has control; the spikes and the dark figures are the defects still being fixed.</sub>
</p>

<p align="center">
  <img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/media-2026-11-30/prison-yard-scenery-off.png" alt="The yard without the experimental option: figures in shadow, almost no scenery" width="45%">
  <img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/media-2026-11-30/prison-yard-scenery-on.png" alt="The same shot with the experimental option: buildings, fence and watchtower appear" width="45%"><br>
  <sub><b>30 November 2026, work in progress:</b> the same shot in our unpublished arm64 build, without (left) and with (right) the experimental <code>VICTORY_POOL_WINDOWS_LOOK=1</code>: seen in two runs of two with it, in none of three without. It uses about 1.45 GB more memory, and rooms without direct light are still almost black.</sub>
</p>

> [!IMPORTANT]
> **No game files here, ever.** Bring your own legally obtained copy of the game. This is an unofficial research project, not affiliated with Rockstar Games, Take-Two Interactive, Microsoft or Apple.

<p align="center">
  <a href="#play-it">Play it</a> · <a href="#faq">FAQ</a> · <a href="#help-wanted">Help wanted</a>
</p>

> [!NOTE]
> **This project is active, not abandoned.** I am working on it right now, and fixes land here as they are checked.
>
> **The Rosetta path is no longer maintained as of 30 November 2026.** Native arm64 is now the main path, and it will be published here once it is correct. Until then, the build you can run is the Rosetta one, as is.

## 🧭 Its own path

This started as a fork, and its credits stay. From here it goes **its own way, apart from the other macOS projects**, with its own priorities:

1. **Native arm64 is the main, maintained path.** As of **30 November 2026, the Rosetta path is no longer maintained**: running the game through a translation layer is less optimised than native arm64 code, so all work now goes to arm64. The arm64 build is not published yet: it reaches the world in our tests, and its memory ordering is being made correct first. Until it lands, the build here still runs through Rosetta, as it is.
2. **Solid foundations before features.** Correctness first, memory second, speed third. A fix comes with a test, and an optimisation stays only if its measured gain is worth its code.
3. **Light on an ordinary Mac.** A 16 GB Mac is the target, not the minimum to survive.
4. **Honest numbers.** What is not measured or not confirmed is written as such, and wrong figures get corrected here.

---

## ✨ Where it's at

| | |
| --- | --- |
| 🚀 **Boot, movie, menus** | ✅ About 30 fps, with sound, keyboard and controllers |
| 📖 **Story mode** | ✅ Loads and drops you into the prologue |
| 🕹️ **Prologue** | ✅ The prison yard, lit, with the player in control |
| 🧠 **16 GB Macs** | ✅ 30-minute runs with no out-of-memory error; the game holds at about 12.3 GB |
| 🐢 **Frame rate in the world** | 🟠 2 to 3 fps at 720p. The goal is 30 |
| 🎨 **Picture** | 🟠 Polygon spikes, very dark characters, and missing buildings and walls. In arm64 tests, an experimental option brought the prison yard's buildings back (two runs of two); rooms without direct light stay almost black (see What's next) |
| 🧩 **Shaders** | 🟠 About 240 are still refused in a 30-minute prologue run, and their work is skipped |
| 🛡️ **Stability** | 🟠 One crash in three runs of 25 to 30 minutes, while the prologue streams its next cutscene |
| ⚡ **arm64, no Rosetta** | 🛠️ **Main path.** Three 30-minute 720p runs ended cleanly, with no trap and no missing code: one on the earlier recompiled library, and two on a full rebuild, one of them with the scenery option. Median world frames went from 267 to 384 ms in those two, in different scenes, so they say nothing about speed. No comparison with Rosetta yet; not published yet |
| 🧊 **Rosetta** | ⛔ No longer maintained as of 30 November 2026; still the only build published until arm64 lands |

## 🔥 What this fork changed

This fork gathers the work of the public forks of Native VIctory for macOS (see [CONTRIBUTORS.md](CONTRIBUTORS.md)) and adds a full night of fixes aimed at one thing: **getting the prologue to play on an ordinary 16 GB Mac**.

| | Before | Now |
| --- | --- | --- |
| Slowest world shader to translate | about 576 s | **about 15 s** (the same output, checked on 312 shaders) |
| Warming the whole shader cache | hours | **about 3 minutes**, on every core |
| A shader still translating | the world freezes until it is done | **the frame waits its budget, then goes on** |
| Time in the world before running out of memory | about 3 minutes | **30 minutes, memory flat** |
| GPU memory in the world | grew to 14.8 GB | **about 8.8 GB, steady** |
| Frame rate in the world | about 0.5 fps | **2 to 3 fps** |
| 720p output | crashed (divide by zero in FidelityFX) | **works** |

<details>
<summary><b>The changes, one by one</b></summary>

- **One branch with the forks' work.** The GFX10 → DXIL translator of [pragyaangaur/VIctory-macOS](https://github.com/pragyaangaur/VIctory-macOS) on the native host, the 32-byte view addresses of upstream #545, and fixes from the other forks.
- **A faster translator.** Analyses that were redone for every lane-mask read are now made once per program (`wave_blocks`, block cycles, readers of each value, dominators, `once_blocks` in linear time). Each step was checked: the same DXIL on the same sample of shaders.
- **More shaders translate.** Lane-mask joins whose data no lane carries to a read, wave64 EXEC masks written by `s_bitreplicate` or one dword at a time, uniform selects of constant masks: 21 more shaders translate in a 199-shader sample, and none that already translated changed.
- **No frozen world.** A frame waits for a missing shader at most its budget, once, then puts it off. Bypass workers keep the prewarm queue moving when a worker is stuck on a slow shader. A compute pass that writes buffers the game may read back waits longer first (`VICTORY_COMPUTE_OUTPUT_WAIT`).
- **Memory on 16 GB.**
  - The GPU only keeps 16 MiB slices of the console memory it really uses (`VICTORY_POOL_WINDOW_MIB`).
  - Textures drop their top levels and cap their size (`VICTORY_TEXTURE_DROP_TOP_MIP`, `VICTORY_TEXTURE_MAX_SIDE`).
  - A GPU leak is fixed: heap entries the game had cleared kept 4.6 GB of replaced memory runs alive.
  - Two host leaks are fixed: autorelease pools around Metal submission, and a sweep of the descriptor views table, which grew by about 150 MB a minute.
  - Translated shaders stay in the disk cache instead of memory (`VICTORY_PREWARM_TO_DISK`, about 0.9 GB less).
- **Resolution.** 720p and other output sizes use the game's own upscaler, as FidelityFX's console build only takes 1080p. `VICTORY_RENDER_SCALE` now sizes the game's render targets too.
- **A shader cache that lasts.** Its key only changes with the translator and the entry format, and `victory translate --cache` warms it on every core.
- **Less CPU per frame.** The descriptor views table no longer serializes every lookup, and repeated graphics-state work is memoized: across separate 720p runs, which do not show exactly the same scenes, the median time per frame went from about 660 to about 430 ms. `VICTORY_FOLLOW_CHANGED=1` follows only the views recent page-table changes meet (62 to 30 ms of that step), but it is off: it can miss a remap next to a view, and the fix is in progress.
- **Textures checked faster.** Texture change detection uses a 128-bit non-cryptographic hash instead of BLAKE3 (about 2.4 times cheaper per byte in the game; `VICTORY_TEXTURE_HASH=blake3` goes back).
- **Timing tools.** `VICTORY_TRACE_FRAME_TIME` and `VICTORY_GPU_PASS_TIME` say where each frame's CPU and GPU time goes, pass by pass.
- **A launcher app.** [VIctory Launcher](apps/launcher-macos/README.md), a native macOS app: choose your game folder, pick a preset, press Play.

</details>

## 🧱 How it works

<p align="center">
  <img src="docs/images/how-it-works.svg" alt="How it works: the game's own code, from your copy, calls a Rust runtime that uses macOS and a graphics layer that uses Metal; console shaders are translated to Metal." width="100%">
</p>

The other way to run the game on a Mac stacks it on Wine, a Windows Direct3D 12 layer and Apple's D3DMetal. Here those layers are gone, so there are fewer places for things to break.

| | |
| --- | --- |
| **Graphics** | The console's D3D12.X calls go straight to Apple **Metal**; no MoltenVK, no D3DMetal |
| **Runtime** | **Rust**: the Windows and Xbox system calls, files, threads, audio and input are reimplemented for macOS |
| **Game code** | The game's own machine code: recompiled to native **arm64** (main path, not published yet); Rosetta 2 in the published build (no longer maintained) |
| **Shaders** | Console GFX10 shaders translated to DXIL, then to Metal by Apple's Metal Shader Converter |

<a id="play-it"></a>

## 🎮 Play it

**You need**

- an Apple Silicon Mac (M1 or newer), macOS 15 or newer, 16 GB of memory or more, and about 20 GB free;
- [rustup](https://rustup.rs) (not Homebrew's `rust`);
- Apple's free [Metal Shader Converter](https://developer.apple.com/metal/shader-converter/) 3.0 or newer;
- your own copy of the game's Xbox Series files (the folder with `game_scarlett_master.exe`).

**1. Get it and build it**

```bash
git clone https://github.com/Deya012/gta6-native-macos-metal-rust.git
```

```bash
cd gta6-native-macos-metal-rust && tools/macos/native-setup.sh
```

The setup script checks Rosetta, the Xcode command line tools, rustup and the Metal Shader Converter, says exactly what to install if something is missing, then builds the game's host.

**2. Play**

```bash
tools/macos/play-16gb.sh "/path/to/your/game folder"
```

That is `tools/macos/run-native.sh` with the settings that hold on a 16 GB Mac, at 720p. Add `--1080p` before the folder for 1080p (it holds too, but much slower for now: see What's next). `VICTORY_POOL_WINDOWS_LOOK=1` in front is an experiment for the missing buildings and walls; it uses more memory and may load more slowly. Close other heavy apps first: the game needs about 12 GB. It takes about a minute to reach the world, and the script presses Enter for you for the first 80 seconds to get past the start screen.

**Or without a terminal:** build the [VIctory Launcher](apps/launcher-macos/README.md) app (`apps/launcher-macos/build-app.sh`), choose your game folder, pick a preset and press Play.

<p align="center">
  <img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/media-2026-11-30/launcher-play.png" alt="The VIctory Launcher's Play page: a drawn sunset, the game folder, three presets and a Play button" width="80%"><br>
  <sub>The launcher's Play page, shown with demonstration data.</sub>
</p>

**3. Faster next time (optional)**

The first run translates shaders as it meets them. After it, warm the whole cache on every core, with no game running, in a few minutes:

```bash
cargo build --release -p victory --target aarch64-apple-darwin && target/aarch64-apple-darwin/release/victory translate --cache
```

**Controls** (click the game window first)

| Keyboard | Pad |
| --- | --- |
| W A S D | move (left stick) |
| I J K L | camera (right stick) |
| Enter, Space | A |
| Esc, Backspace | B |
| X, Y | X, Y |
| Arrow keys | D-pad |
| Tab | Menu |
| Q, E · Z, C | shoulders · triggers |

An Xbox pad, a DualShock 4 or a DualSense connected to the Mac works too, alongside the keyboard.

Each run's full log is under `runs/`. `tools/macos/tester-report.sh` makes a copy you can share, with your home folder, user name and Mac's name replaced.

## 🗺️ What's next

1. **The picture**:
   - **Missing buildings and walls.** The likely cause: with `VICTORY_POOL_WINDOWS_LOOK=0`, data the game reads by address in memory slices no GPU work named reads as zeros. With the same arm64 binary and the same shot, `LOOK=1` showed the buildings, fence and watchtower in two runs of two, and three runs without it did not. It then held two 30-minute arm64 runs, for about 1.45 GB more; in the one whose memory was read, with the camera still, the game took about 13 to 14.5 GB on a 16 GB Mac. It is still off by default. A lighter version was tried and gained nothing. Rooms without indirect light stay almost black: the host keeps the title's ray-tracing structure builder off, so light rays probably find nothing (a separate bug).
   - **Refused and wrong shaders.** `v_readfirstlane` across host waves is fixed for compute (two programs change, one was wrong). Votes on lane masks are still wrong in some inherited forms, and fixes are being reviewed.
   - **Other defects.** The spikes, the floor still missing and the dark lighting.
2. **Frame rate**:
   - **1080p.** The GPU spends about 650 ms per frame in AMD FidelityFX, the game's console upscaler that it picks at 1080p. With the game's own upscaler (`VICTORY_UPSCALER=6`) the GPU time dropped to about 130 ms in one pair of short runs, but the one picture captured was all white, so it is not validated.
   - **CPU.** A single submission thread is the limit: about 390 ms of a 480 ms frame in one run, against about 120 ms of GPU work. Not copying again what the GPU itself just wrote gave 6 to 25 % shorter frames in seven pairs of runs, but crashes or freezes came up in 3 of 18 runs with it (0 of 28 without), two of those three with another experiment on, so it is not in this build.
   - **Memory.** One run in three was slower with no known cause, while the Mac compressed memory continuously; a lower texture budget saved 0.6 to 0.8 GB but did not fix that.
   - **arm64.** The main path from now on: correct memory ordering first, then long stable runs at 720p.
3. **Stability**: the rare crash while the prologue streams its next cutscene. If you hit it, keep the run's log: the play script already records what is needed to find the cause.

The deep detail, with every diagnostic switch, is in [docs/native-host.md](docs/native-host.md). The original project's list of known problems is in [docs/ROADMAP.md](docs/ROADMAP.md).

<a id="faq"></a>

## ❓ FAQ

**Can you play GTA 6 on a Mac?**
Not properly yet. This project boots the Xbox Series version on an Apple Silicon Mac, with menus, sound and controllers, and reaches the prologue with the player in control, at 2 to 3 frames per second and with visible picture defects.

**Is it an emulator, a port or a compatibility layer?**
It is an unofficial compatibility runtime: the game's own code runs in a native macOS process, and its system and graphics calls are reimplemented in Rust and Metal. It is not an official port, and the game itself is not rewritten.

**Does it use Wine, CrossOver, Whisky or the Game Porting Toolkit?**
No. It uses Apple's Metal Shader Converter to convert shaders.

**Does it need Rosetta?**
The build published today does, but that path is no longer maintained as of 30 November 2026. Native arm64 is the main path now and will be published once it is correct.

**Which Macs?**
Apple Silicon with macOS 15 or newer and 16 GB of memory or more. It has been tested on an M4 with 16 GB; reports from other Macs are welcome.

**Is there a PC version to run instead?**
No PC version of GTA 6 with a release date had been announced when this was written (November 2026).

**Where do I download the game?**
Not here. You need your own legally obtained copy.

<a id="help-wanted"></a>

## 🤝 Help wanted

- **Testers**: run it on your Mac and open an issue with your log. Every Mac helps, from M1 to M5 and from 16 GB up.
- **Graphics and Metal**: refused shaders, the dark lighting, frame rate.
- **Compilers**: the arm64 recompiler.
- **Rust and systems**: missing Windows and Xbox system calls, speed, tests.

Start with [CONTRIBUTING.md](CONTRIBUTING.md). One rule above all: [nothing from the game is ever committed](docs/asset-policy.md), not even a screenshot.

## 📚 Documentation

| | |
| --- | --- |
| [docs/native-host.md](docs/native-host.md) | The native host in depth: loader, system calls, findings, every switch |
| [docs/metal-backend.md](docs/metal-backend.md) | The Metal backend and the Metal Shader Converter |
| [docs/architecture.md](docs/architecture.md) | VIctory's overall design |
| [docs/ROADMAP.md](docs/ROADMAP.md) | The original project's open problems |
| [docs/asset-policy.md](docs/asset-policy.md) | What may and may not be committed |

## ⚖️ Legal

This project contains no game code, assets, keys, or Microsoft or Apple SDK files, and never will. Emulation is built from documentation, observation and clean-room analysis. You must supply your own legally obtained copy of the game. Do not post game files or links to them in issues or pull requests.

Not affiliated with or endorsed by Rockstar Games, Take-Two Interactive, Microsoft or Apple. All trademarks belong to their owners.

## 🙏 Credits

Built on **Native VIctory for macOS** by Lakshan Sivakumar (its repository was no longer reachable on 30 November 2026), on [VIctory](https://github.com/Marvisak/VIctory) by Marvisak, and on [VIctory for macOS](https://github.com/pragyaangaur/VIctory-macOS) by Pragyaan Gaur, with the work of everyone who contributed to them and to their public forks. The base project's history is kept here; the forks' work was published as snapshots that do not keep each author's commits, so **every author is named in [CONTRIBUTORS.md](CONTRIBUTORS.md)**. The arm64 recompiler being prepared builds on the work of Anastasios Konstantaras, Lakshan Sivakumar, Bahadır and others, who will be named with it. Licensed under the [GPL-3.0](LICENSE).
