#!/bin/bash
# Plays the game on a 16 GB Apple Silicon Mac with the settings validated on an M4 (16 GB) on
# 29 November 2026: the prologue's world for 30 minutes with no out-of-memory error.
# Usage: tools/macos/play-16gb.sh [--1080p] <game folder or game_scarlett_master.exe>
#
# Build first (once, and after each update):
#   cargo build --release --target x86_64-apple-darwin -p victory
# Optional, before the first run after an update: warm the shader cache with every core
# (a few minutes, see docs/native-host.md, "Warm-up ahead of a run").
#
# Close other heavy apps first: the game needs about 12 GB.
# Keyboard (click the window first): W/A/S/D move, I/J/K/L camera, Enter or Space = A,
# Esc = B, Tab = Menu, arrows = D-pad. Xbox, DualShock 4 and DualSense pads work too.
set -uo pipefail

output=1280x720
if [[ "${1:-}" == "--1080p" ]]; then
  output=""
  shift
fi
[[ $# -eq 1 ]] || { sed -n 2,13p "$0"; exit 2; }

# Only the 16 MiB slices of title memory the GPU uses are wired for it. Known side effect: data
# the game reads by address in slices no GPU work named reads as zeros, which is why buildings and
# walls are missing. VICTORY_POOL_WINDOWS_LOOK=1 brings them back (experimental: about twice as
# long to reach the world and about 2 GB more memory; a proper fix is in progress).
export VICTORY_POOL_WINDOWS=1 VICTORY_POOL_WINDOWS_LOOK="${VICTORY_POOL_WINDOWS_LOOK:-0}" VICTORY_POOL_WINDOW_MIB=16
# Each frame follows only the descriptor views the game's recent page-table changes meet.
export VICTORY_FOLLOW_CHANGED=1
# Texture memory: residency by heap sets, top mip levels dropped, sides capped at 1024.
export VICTORY_METAL_RESIDENCY_SETS=heap VICTORY_METAL_TEXTURE_BUDGET_MB=4348
export VICTORY_TEXTURE_DROP_TOP_MIP=3 VICTORY_TEXTURE_MAX_SIDE=1024
# Translated shaders stay in the disk cache instead of memory (about 0.6-0.9 GB less).
export VICTORY_PREWARM_TO_DISK=1
# The title's own watchdog does not cut long loads (game version 1.0.2.1).
export VICTORY_HOLD_BYTE=1471b6330:1
# If the title faults, the log keeps the object it was given and the call chain (no cost otherwise).
export VICTORY_PEEK=rdi+0,rdi+8,rdi+10,rdi+18,rdi+20,rdi+28
# 720p output by default (1080p holds too, a little slower): FidelityFX's console build takes a
# 1920x1080 output only, so other sizes use the title's own upscaler.
[[ -n "$output" ]] && export VICTORY_OUTPUT="$output"

exec "$(dirname "$0")/run-native.sh" --console series-s "$1"
