// swift-tools-version:5.10
// VIctory Launcher: a small macOS app that checks the Mac, picks a preset and runs
// tools/macos/run-native.sh. Builds with the Command Line Tools alone (no Xcode):
//   swift build            the app's code
//   swift test             the preset and log tests (Swift Testing)
//   ./build-app.sh         "VIctory Launcher.app" in build/
import PackageDescription

let package = Package(
    name: "VIctoryLauncher",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "VIctoryLauncher", targets: ["VIctoryLauncher"]),
        .executable(name: "make-icon", targets: ["make-icon"]),
    ],
    targets: [
        // Everything the app decides without a window: presets, checks, jobs, log reading.
        .target(name: "LauncherCore"),
        // The icon, drawn with Core Graphics paths (no image file in the repository).
        .target(name: "LauncherArt"),
        .executableTarget(name: "VIctoryLauncher", dependencies: ["LauncherCore", "LauncherArt"]),
        .executableTarget(name: "make-icon", dependencies: ["LauncherArt"]),
        .testTarget(name: "LauncherCoreTests", dependencies: ["LauncherCore"]),
    ]
)
