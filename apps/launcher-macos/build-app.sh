#!/bin/bash
# Builds "VIctory Launcher.app" from this Swift package. The Command Line Tools are enough.
# Usage: apps/launcher-macos/build-app.sh [--debug]
# Output: apps/launcher-macos/build/VIctory Launcher.app
#
# The app finds the port's checkout from the path written into it here; move the checkout and
# it asks for the folder again (Settings > Port checkout).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
config=release
[[ "${1:-}" == "--debug" ]] && config=debug

[[ "$(uname -m)" == arm64 ]] || { echo "The launcher, like the port, needs an Apple Silicon Mac." >&2; exit 1; }
command -v swift >/dev/null || { echo "swift not found: run  xcode-select --install" >&2; exit 1; }

cd "$here"
echo "Building ($config)…"
swift build ${JOBS:+-j "$JOBS"} -c "$config" --product VIctoryLauncher
swift build ${JOBS:+-j "$JOBS"} -c "$config" --product make-icon
bin="$(swift build -c "$config" --show-bin-path)"

out="$here/build"
app="$out/VIctory Launcher.app"
contents="$app/Contents"
rm -rf "$app" "$out/AppIcon.iconset"
mkdir -p "$contents/MacOS" "$contents/Resources"
cp "$bin/VIctoryLauncher" "$contents/MacOS/VIctoryLauncher"

echo "Drawing the icon…"
"$bin/make-icon" "$out/AppIcon.iconset"
iconutil -c icns "$out/AppIcon.iconset" -o "$contents/Resources/AppIcon.icns"
rm -rf "$out/AppIcon.iconset"

build_number=$(git -C "$repo" rev-list --count HEAD 2>/dev/null || echo 1)
commit=$(git -C "$repo" rev-parse --short HEAD 2>/dev/null || echo unknown)
cat > "$contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleExecutable</key><string>VIctoryLauncher</string>
  <key>CFBundleIdentifier</key><string>org.nativevictory.launcher</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>VIctory Launcher</string>
  <key>CFBundleDisplayName</key><string>VIctory Launcher</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundleVersion</key><string>$build_number</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.games</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSArchitecturePriority</key><array><string>arm64</string></array>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
  <key>NSHumanReadableCopyright</key><string>GPL-3.0-or-later</string>
</dict>
</plist>
EOF
# Paths go through plutil, which escapes them.
plutil -insert VictoryRepositoryPath -string "$repo" "$contents/Info.plist"
plutil -insert VictoryCommit -string "$commit" "$contents/Info.plist"
plutil -lint "$contents/Info.plist" >/dev/null

# Ad hoc signature of the whole bundle (the linker signs only the executable).
codesign --force --sign - --identifier org.nativevictory.launcher "$app"

echo "Built $app"
echo "Open it with:  open \"$app\""
