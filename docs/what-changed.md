# What this fork changed, and what comes next

The long version of the README, kept here.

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

### The changes, one by one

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
