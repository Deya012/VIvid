<p align="center">
  <img src="docs/images/gta6-macos-banner.svg" alt="GTA 6, native on Mac: the Xbox Series game on Apple Silicon, with Rust and Metal. No Wine, no CrossOver, no D3DMetal." width="100%">
</p>

<p align="center">
  <img alt="Native Metal" src="https://img.shields.io/badge/graphics-native%20Metal-ff7fa6?style=for-the-badge&labelColor=1a0f33">
  <img alt="Written in Rust" src="https://img.shields.io/badge/runtime-Rust-ff9d55?style=for-the-badge&labelColor=1a0f33">
  <img alt="Apple Silicon, M1 and newer" src="https://img.shields.io/badge/Apple%20Silicon-M1%20and%20newer-b98bff?style=for-the-badge&labelColor=1a0f33">
  <img alt="Runs on 16 GB Macs" src="https://img.shields.io/badge/memory-16%20GB-37d67a?style=for-the-badge&labelColor=1a0f33">
</p>

<h1 align="center">GTA 6 (GTA VI), running natively on a Mac</h1>

<p align="center">
  The Xbox Series version of the game, with its system calls rewritten in <b>Rust</b><br>
  and its graphics sent straight to <b>Metal</b>. No Windows, no Wine, no Game Porting Toolkit.
</p>

<p align="center">
  <a href="#-where-it-stands"><b>Where it stands</b></a> &nbsp;·&nbsp;
  <a href="#-see-it"><b>See it</b></a> &nbsp;·&nbsp;
  <a href="#-play-it"><b>Play it</b></a> &nbsp;·&nbsp;
  <a href="#-how-it-works"><b>How it works</b></a> &nbsp;·&nbsp;
  <a href="#-whats-next"><b>What's next</b></a>
</p>

<p align="center">
  <img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/media-2026-11-30/prison-yard-scenery-on.png" alt="The prologue's prison yard at sunset: buildings, fence, watchtower and the player in an INMATE uniform" width="100%"><br>
  <sub>The prologue in <b>native arm64</b>, captured on an M4 Mac with 16 GB. Experimental scenery option on.</sub>
</p>

> [!WARNING]
> **Experimental.** The game boots, loads the prologue and gives you control, at **2 to 4 fps**. It is a project to follow, not yet a way to play.

## 📍 Where it stands

<p align="center">
  <img src="docs/images/progress.svg" alt="The port is about 55 percent done by our own estimate: boot and menus 95, native arm64 85, shaders 97, story mode 80, stability 75, memory 70, scenery 60, characters 45, light 40, speed 10." width="100%">
</p>

<p align="center"><sub>1 December 2026. Our own estimates, except shaders, which are counted. The current download uses Rosetta 2; the native arm64 build is not published.</sub></p>

## 👀 See it

<table>
  <tr>
    <td width="50%" align="center"><img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/media-2026-11-30/prison-yard-scenery-off.png" alt="The yard without the scenery option"><br><sub><b>Before.</b> Almost no scenery.</sub></td>
    <td width="50%" align="center"><img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/media-2026-11-30/prison-yard-scenery-on.png" alt="The yard with the scenery option"><br><sub><b>After.</b> The same place, scenery option on.</sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/v0.1.0/prison-yard-1080p.png" alt="The prison yard at 1080p in the published build"><br><sub><b>In game at 1080p</b>, in the first published build.</sub></td>
    <td width="50%" align="center"><img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/media-2026-11-30/launcher-play.png" alt="The VIctory Launcher's Play page"><br><sub><b>The launcher</b>, shown with demonstration data.</sub></td>
  </tr>
</table>

## 🎮 Play it

> [!IMPORTANT]
> **No game files here, ever.** You bring your own legally obtained copy of the Xbox Series version.

**You need** an Apple Silicon Mac with macOS 15 or newer, 16 GB of memory and about 20 GB free, plus [rustup](https://rustup.rs) and Apple's free [Metal Shader Converter](https://developer.apple.com/metal/shader-converter/) (3.0 or newer).

**1. Get it**

```bash
git clone https://github.com/Deya012/gta6-native-macos-metal-rust.git
```

**2. Build it**

```bash
cd gta6-native-macos-metal-rust && tools/macos/native-setup.sh
```

**3. Play**

```bash
tools/macos/play-16gb.sh "/path/to/your/game folder"
```

> [!TIP]
> Close heavy apps first. The first launch is slow while shaders are built; the next ones are faster. Put `VICTORY_POOL_WINDOWS_LOOK=1` in front of the last command for more scenery (experimental, about 1.5 GB more memory).

**Prefer an app?** Build the [launcher](apps/launcher-macos/README.md) with `apps/launcher-macos/build-app.sh`, choose your game folder, press Play.

<details>
<summary><b>⌨️ Controls</b></summary>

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

</details>

## 🧠 How it works

<p align="center">
  <img src="docs/images/how-it-works.svg" alt="The game's own code, from your copy, calls a Rust runtime that uses macOS and a graphics layer that uses Metal; console shaders are translated to Metal." width="100%">
</p>

| | |
| --- | --- |
| 🎨 **Graphics** | The console's Direct3D 12 calls become Metal calls. No MoltenVK, no D3DMetal |
| 🦀 **Runtime** | Windows and Xbox system calls, files, threads, sound and input, rewritten in Rust |
| ⚡ **Game code** | Native arm64 in our tests; Rosetta 2 in the current download |
| ✨ **Shaders** | Console shaders translated on your Mac, then converted to Metal by Apple's converter |

## 🚀 What's next

- [x] Boot, menus, sound, controllers
- [x] The prologue, with the player in control
- [x] **Native arm64, without Rosetta**: it runs, 30 minutes at a time in our tests on a 16 GB Mac
- [x] The prison yard's scenery, as an option
- [ ] The native arm64 download, and its speed measured against Rosetta
- [ ] **The light**: dark rooms, then faces, hair and the remaining spikes
- [ ] **Speed**: one processor thread does most of each frame's work today

Every measurement and every change, the long way: [docs/what-changed.md](docs/what-changed.md) · The runtime in depth: [docs/native-host.md](docs/native-host.md)

## 💬 Questions

<details>
<summary><b>Can you play GTA 6 on a Mac?</b></summary>
<br>
Not properly yet. It reaches the prologue with you in control, at a few frames a second and with visible defects.
</details>

<details>
<summary><b>Is it an emulator or a port?</b></summary>
<br>
An unofficial compatibility runtime. The game's own code runs in a macOS process; its system and graphics calls are rewritten in Rust and Metal.
</details>

<details>
<summary><b>Does it use Wine, CrossOver or the Game Porting Toolkit?</b></summary>
<br>
No. Only Apple's Metal Shader Converter, for shaders.
</details>

<details>
<summary><b>Which Macs?</b></summary>
<br>
Apple Silicon with macOS 15 or newer and 16 GB of memory or more. It is tested on an M4 with 16 GB.
</details>

<details>
<summary><b>Where do I get the game?</b></summary>
<br>
Not here. You need your own legally obtained copy.
</details>

---

<details>
<summary><b>⚖️ Legal</b></summary>
<br>

This project contains no game code, assets, keys, or Microsoft or Apple SDK files, and never will. Emulation is built from documentation, observation and clean-room analysis. You must supply your own legally obtained copy of the game. Do not post game files or links to them in issues or pull requests.

Not affiliated with or endorsed by Rockstar Games, Take-Two Interactive, Microsoft or Apple. All trademarks belong to their owners.

</details>

<details>
<summary><b>🙏 Credits</b></summary>
<br>

Built on **Native VIctory for macOS** by Lakshan Sivakumar (its repository was no longer reachable on 30 November 2026), on [VIctory](https://github.com/Marvisak/VIctory) by Marvisak, and on [VIctory for macOS](https://github.com/pragyaangaur/VIctory-macOS) by Pragyaan Gaur, with the work of everyone who contributed to them and to their public forks. The base project's history is kept here; the forks' work was published as snapshots that do not keep each author's commits, so **every author is named in [CONTRIBUTORS.md](CONTRIBUTORS.md)**. The arm64 recompiler being prepared builds on the work of Anastasios Konstantaras, Lakshan Sivakumar, Bahadır and others, who will be named with it. Licensed under the [GPL-3.0](LICENSE).

</details>

<p align="center"><sub>Unofficial research project. Not affiliated with Rockstar Games, Take-Two Interactive, Microsoft or Apple. <a href="LICENSE">GPL-3.0</a> · <a href="CONTRIBUTORS.md">everyone who wrote this code</a></sub></p>
