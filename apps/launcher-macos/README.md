# VIctory Launcher

A small native macOS app that runs the port without a terminal: choose the game folder, pick a
preset, press Play. It checks the Mac, builds `victory` when needed, streams the run's log and
stops the game cleanly.

It drives the repository's own scripts (`tools/macos/run-native.sh`, `native-setup.sh`,
`native-binary.sh`), so a run from the launcher is the same run as one from Terminal.

## Build

Apple Silicon and the Command Line Tools are enough (`xcode-select --install`); Xcode is not needed.

```bash
apps/launcher-macos/build-app.sh
open "apps/launcher-macos/build/VIctory Launcher.app"
```

The app remembers the checkout it was built from. If you move the checkout, choose it again in
Settings.

## Use

1. **Game folder.** On first launch, choose the folder of your own dump that contains
   `game_scarlett_master.exe`. The launcher reads the game's version from `MicrosoftGame.config`.
2. **System.** Each requirement shows its state and a fix:
   - Rosetta 2 (`arch -x86_64 /usr/bin/true`);
   - Apple's Metal Shader Converter 3.0 or later at `/usr/local/lib/libmetalirconverter.dylib`
     ([download](https://developer.apple.com/metal/shader-converter/));
   - rustup and cargo;
   - the `victory` binary, found the way `tools/macos/native-binary.sh` finds it. **Build
     victory** runs `tools/macos/native-setup.sh` with its output in the console.
3. **Preset**, then **Play**. The status reads *Loading*, then *In the world* once the log shows
   meshes drawn, with the frame count, frame rate and Metal memory. **Stop** sends SIGINT to the
   run's process group, as Ctrl-C does in Terminal (run-native.sh's trap stops the game), then
   SIGTERM and SIGKILL if it is still there after 10 and 20 seconds. Behind a lock file, `lockf`
   itself is spared (it dies on SIGINT), so the lock is released only once the game is gone.
   **Logs** shows the run's `runs/<date>/victory.log`.
4. **Warm Up Shaders** builds `victory` for the Mac's own processor
   (`cargo build --release -p victory --target aarch64-apple-darwin`), then runs
   `victory translate --cache`, which translates the shaders earlier runs kept into the cache the
   game reads. It uses every core; do not run it during a game.

## Presets

Every run uses `--console series-s` and the base of `tools/macos/play-16gb.sh`, validated on an
M4 with 16 GB (the prologue for 30 minutes with no out-of-memory error, about 2 fps), plus
`VICTORY_FOLLOW_CHANGED=0` (the filter on changed mappings can miss a remap and leave a stale
view) and `VICTORY_AMBIENT=0` (the
host's ambient stand-in lights far too many textures for now and washes the image out):

```
VICTORY_POOL_WINDOWS=1 VICTORY_POOL_WINDOWS_LOOK=0 VICTORY_POOL_WINDOW_MIB=16
VICTORY_METAL_RESIDENCY_SETS=heap VICTORY_METAL_TEXTURE_BUDGET_MB=4348
VICTORY_TEXTURE_DROP_TOP_MIP=3 VICTORY_PREWARM_TO_DISK=1
VICTORY_HOLD_BYTE=1471b6330:1 VICTORY_PEEK=rdi+0,rdi+8,rdi+10,rdi+18,rdi+20,rdi+28
VICTORY_FOLLOW_CHANGED=0 VICTORY_AMBIENT=0
```

| Preset | Adds | Status |
|---|---|---|
| Performance | `VICTORY_OUTPUT=1280x720 VICTORY_TEXTURE_MAX_SIDE=512 VICTORY_RENDER_SCALE=0.5` | not measured yet |
| Normal (default) | `VICTORY_OUTPUT=1280x720 VICTORY_TEXTURE_MAX_SIDE=1024` | `play-16gb.sh`'s settings, validated on 16 GB |
| Quality | `VICTORY_TEXTURE_MAX_SIDE=2048`, no `VICTORY_OUTPUT` (the title's 1080p) | Macs with 24 GB or more only; not validated |

`VICTORY_HOLD_BYTE` writes a fixed address of game version 1.0.2.1, so the launcher sets it only
when `MicrosoftGame.config` says 1.0.2.1 (Advanced can force it on or off).

**Advanced** overrides the output size, texture cap, render scale, `VICTORY_AMBIENT` (off by
default; a level, or the host's default), the hold byte and **Full scenery**
(`VICTORY_POOL_WINDOWS_LOOK=1` instead of 0: missing buildings and scenery come back;
experimental, off by default), shows the resulting variables and copies the same run as a Terminal
command.

## Sharing a Mac

**Settings > Wait for a lock file**: when set, the game starts only once
`/usr/bin/lockf -k <file>` holds that file, so runs started by other tools go one at a time.
Empty by default.

**Settings > Mark the Mac busy while playing**: when set, that file exists while the game runs. A
small shell inside the lock creates it and removes it once run-native.sh has exited; Stop spares
that shell (and `lockf`), so the marker goes and the lock is freed only after the game. Build
queues that watch the file can pause meanwhile. Empty by default.

## arm64 and Rosetta

arm64, the title recompiled for the Mac's processor, is the main path. Rosetta is no longer
maintained and serves only until arm64 is published; every run uses it for now.

The launcher already checks a recompiled title (Settings): its `victory-arm64.json` must match the
game's version and executable, the arm64 binary, the library and the current output, with no
`VICTORY_RENDER_SCALE` or `VICTORY_UPSCALER`. The game's DLLs are not covered. Once arm64 is
confirmed, a valid library makes it the engine, else Rosetta; that choice is off
(`Arm64.confirmed`) and no arm64 variable is passed to a run.

## Development

```bash
cd apps/launcher-macos
swift build          # the app
./test.sh            # unit tests (presets, log reading, process groups)
```

- `Sources/LauncherCore`: everything decided without a window, and tested: presets and their
  variables, saved settings, checks, the jobs' command lines, the process-group runner, the log
  reader.
- `Sources/VIctoryLauncher`: the SwiftUI app.
- `Sources/LauncherArt` and `make-icon`: the icon, drawn with Core Graphics paths at build time.
  No image file is committed (`docs/asset-policy.md`).

Two things differ from an Xcode setup, because the Command Line Tools lack some macro plugins:
SwiftUI's `@State` is a macro whose plugin ships with Xcode only, so view state lives in the
`AppModel`; and SwiftPM does not load Swift Testing's macro plugin from the Command Line Tools,
so `test.sh` passes its path (with Xcode selected it is plain `swift test`).
