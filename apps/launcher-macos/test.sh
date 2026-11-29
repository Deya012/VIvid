#!/bin/bash
# Runs the launcher's unit tests (Swift Testing).
# Usage: apps/launcher-macos/test.sh [swift test options]
#
# With the Command Line Tools alone, SwiftPM does not load Swift Testing's macro plugin, so the
# tests fail to compile ("plugin for module 'TestingMacros' not found"); this points it there.
# With Xcode selected, it is plain `swift test`.
cd "$(dirname "$0")" || exit 1
developer=$(xcode-select -p 2>/dev/null)
plugins="$developer/usr/lib/swift/host/plugins/testing"
extra=()
if [[ "$developer" == */CommandLineTools && -f "$plugins/libTestingMacros.dylib" ]]; then
  extra=(-Xswiftc -plugin-path -Xswiftc "$plugins")
fi
exec swift test ${extra[@]+"${extra[@]}"} "$@"
