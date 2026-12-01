<p align="center">
  <img src="docs/images/gta6-macos-banner.svg" alt="GTA 6 (GTA VI) running natively on macOS with Metal and Rust, on Apple Silicon Macs" width="100%">
</p>

<h1 align="center">GTA 6 Native macOS: Metal + Rust</h1>

<p align="center">
  <b>The Xbox Series version of GTA VI (GTA 6), running natively on an Apple Silicon Mac.</b><br>
  No Wine, no CrossOver: the game's code talks to Rust, and its graphics go straight to Metal.<br>
  <sub>The build published today still runs the game's code through Rosetta 2; the native arm64 one is being prepared.</sub><br>
  <b>Experimental, and not playable yet: about 2 to 4 fps in the world.</b>
</p>

<p align="center">
  <a href="#where-it-stands">Where it stands</a> · <a href="#play-it">Play it</a> · <a href="#whats-next">What's next</a> · <a href="#faq">FAQ</a> · <a href="#help-wanted">Help</a>
</p>

<p align="center">
  <img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/media-2026-11-30/prison-yard-scenery-on.png" alt="The prologue's prison yard, native Metal, with the experimental scenery option" width="90%"><br>
  <sub>The prison yard, with the experimental scenery option, in the arm64 build (30 November 2026).</sub>
</p>

> [!IMPORTANT]
> **No game files here, ever.** Bring your own legally obtained copy. This is an unofficial research project, not affiliated with Rockstar Games, Take-Two Interactive, Microsoft or Apple.

<a id="where-it-stands"></a>

## 📍 Where it stands (1 December 2026)

| What | State |
| --- | --- |
| Boot, movie, menus, sound, keyboard and pad | ✅ Works, about 30 fps in the menus |
| Story mode: the prologue | ✅ Loads; you control the character |
| Frame rate in the world | 🟠 **2 to 3 fps** at 720p in the published build. Arm64 tests: medians from 260 to 490 ms a frame (about 2 to 4 fps), in different scenes |
| The world | 🟠 The yard's buildings appear with an option (off by default), seen in arm64 tests. Rooms without direct light are almost black. Spikes at necks, hair and faces that change from one moment to the next |
| Stability | 🟠 Five 30-minute arm64 runs ended cleanly, two of them with the scenery option. The published build had one crash in three long runs |
| Memory | 🟠 About 12 GB in the published build, 13 to 14.5 GB with the scenery option, on a 16 GB Mac |
| **Native arm64** (no Rosetta) | 🛠️ Runs and is stable in our tests; being prepared for publication. Not proven faster than Rosetta yet |
| Rosetta build | ⛔ The one you can run today. Not maintained any more |

**In short:** it boots, loads the prologue and lets you move, but it is far too slow and the picture has real defects.

<p align="center">
  <img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/media-2026-11-30/prison-yard-scenery-off.png" alt="The yard without the option" width="45%">
  <img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/media-2026-11-30/prison-yard-scenery-on.png" alt="The yard with the option" width="45%"><br>
  <sub>The same shot without (left) and with (right) <code>VICTORY_POOL_WINDOWS_LOOK=1</code>.</sub>
</p>

<a id="play-it"></a>

## 🎮 Play it

**You need** an Apple Silicon Mac (M1 or newer) with macOS 15 or newer, 16 GB of memory or more and about 20 GB free; [rustup](https://rustup.rs) (not Homebrew's `rust`); Apple's free [Metal Shader Converter](https://developer.apple.com/metal/shader-converter/) 3.0 or newer; and your own copy of the game's Xbox Series files (the folder with `game_scarlett_master.exe`).

```bash
git clone https://github.com/Deya012/gta6-native-macos-metal-rust.git
```

```bash
cd gta6-native-macos-metal-rust && tools/macos/native-setup.sh
```

```bash
tools/macos/play-16gb.sh "/path/to/your/game folder"
```

The setup says what to install if something is missing. Close other heavy apps before playing. The first run is slow, because shaders and pipelines are built as the game meets them; later runs are faster. To see the scenery in the yard (experimental, more memory), put `VICTORY_POOL_WINDOWS_LOOK=1` before the last command.

**Prefer an app?** Build the [VIctory Launcher](apps/launcher-macos/README.md) with `apps/launcher-macos/build-app.sh`, choose your folder and press Play.

<p align="center">
  <img src="https://github.com/Deya012/gta6-native-macos-metal-rust/releases/download/media-2026-11-30/launcher-play.png" alt="The VIctory Launcher's Play page" width="70%"><br>
  <sub>The launcher, shown with demonstration data.</sub>
</p>

<details>
<summary><b>Controls</b></summary>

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

<a id="whats-next"></a>

## 🗺️ What's next

1. **Publish the arm64 build**, the main path, with a real speed comparison against Rosetta.
2. **Fix the picture**: missing lights (a likely cause is being tested), the hair and face defects, the spikes.
3. **Speed**: one processor thread does most of a frame's work (about 390 of 480 ms in one run), while the graphics chip needs about 120 ms. A change that cuts frames by 6 to 25 % exists but may crash, so it is off.

Measurements, past fixes and open problems in full: [docs/what-changed.md](docs/what-changed.md). How the runtime works: [docs/native-host.md](docs/native-host.md).

<p align="center">
  <img src="docs/images/how-it-works.svg" alt="How it works: the game's own code, from your copy, calls a Rust runtime that uses macOS and a graphics layer that uses Metal; console shaders are translated to Metal." width="100%">
</p>

<a id="faq"></a>

## ❓ FAQ

**Can you play GTA 6 on a Mac?** Not properly yet. It boots and reaches the prologue with you in control, at a few frames a second and with visible defects.

**Is it an emulator or a port?** An unofficial compatibility runtime. The game's own code runs in a macOS process; its system and graphics calls are rewritten in Rust and Metal.

**Wine, CrossOver, Game Porting Toolkit?** None. Only Apple's Metal Shader Converter, for shaders.

**Does it need Rosetta?** The build published today does. The arm64 one will not.

**Which Macs?** Apple Silicon, macOS 15 or newer, 16 GB or more. Tested on an M4 with 16 GB.

**Where do I download the game?** Not here. You need your own legally obtained copy.

<a id="help-wanted"></a>

## 🤝 Help wanted

Testers on any Apple Silicon Mac (open an issue with your log), graphics and Metal people (refused shaders, dark lighting), compiler people (the arm64 recompiler) and Rust people. Start with [CONTRIBUTING.md](CONTRIBUTING.md). One rule: [nothing from the game is ever committed](docs/asset-policy.md), not even a screenshot.

## ⚖️ Legal

This project contains no game code, assets, keys, or Microsoft or Apple SDK files, and never will. Emulation is built from documentation, observation and clean-room analysis. You must supply your own legally obtained copy of the game. Do not post game files or links to them in issues or pull requests.

Not affiliated with or endorsed by Rockstar Games, Take-Two Interactive, Microsoft or Apple. All trademarks belong to their owners.

## 🙏 Credits

Built on **Native VIctory for macOS** by Lakshan Sivakumar (its repository was no longer reachable on 30 November 2026), on [VIctory](https://github.com/Marvisak/VIctory) by Marvisak, and on [VIctory for macOS](https://github.com/pragyaangaur/VIctory-macOS) by Pragyaan Gaur, with the work of everyone who contributed to them and to their public forks. The base project's history is kept here; the forks' work was published as snapshots that do not keep each author's commits, so **every author is named in [CONTRIBUTORS.md](CONTRIBUTORS.md)**. The arm64 recompiler being prepared builds on the work of Anastasios Konstantaras, Lakshan Sivakumar, Bahadır and others, who will be named with it. Licensed under the [GPL-3.0](LICENSE).
