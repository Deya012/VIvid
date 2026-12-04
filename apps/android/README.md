# VIvid on Android

The APK runs a synthetic Windows x64 CPU probe and inspects a local PE file through Android's document picker. On an arm64 phone the APK starts Bionic Box64 with the x86-64 Android build of the Rust host. An x86-64 emulator runs that same host directly. Android game boot, graphics, input and audio are still open.

## Build and install

Use Android SDK Platform 35, Android NDK r27 or newer, JDK 17 or 21, Gradle 8.11.1, the repository's pinned Rust toolchain, and cargo-ndk. Set `ANDROID_HOME` and `ANDROID_NDK_HOME` to your SDK and NDK directories. From the repository root:

```sh
rustup target add x86_64-linux-android
cargo install cargo-ndk --locked
gradle -p apps/android assembleDebug -Pbox64=/absolute/path/to/box64 -Pbox64License=/absolute/path/to/box64-source/LICENSE
adb -s DEVICE install -r apps/android/build/outputs/apk/debug/VIvid-debug.apk
adb -s DEVICE shell am start -n org.vividemu.android/.MainActivity
```

Supply an **AArch64 Bionic Box64** executable. With the NDK's `llvm-readelf -l -d box64` its interpreter should be `/system/bin/linker64` and its dependencies should include `libc.so`. The APK was tested with upstream Box64 commit `76a690cf67ccdfd45900751873d972954001b12c`. Upstream's Android release job builds this configuration with `-DANDROID=1 -DARM_DYNAREC=1`. Its `box64-MiceWine-Release` artifact contains a zip-format `.rat` archive with the executable at `files/usr/bin/box64`. Keep the download outside the source tree or under ignored build output. [Upstream build](https://github.com/ptitSeb/box64/actions/runs/47058985323)

## Verify

On Android 12 (API 31) or later, open VIvid. The CPU probe should report `x86-64 PE entry returned 42`. On arm64 the report also identifies Bionic Box64. This exercises image mapping, page protection, a Win64 call with four register arguments, and return to Rust.

Use **Inspect a PE file** to read an x86-64 PE32+ file on the device. The host reports its entry RVA, section count and import/export counts. Inspection accepts up to 256 MiB and leaves the file untouched. The app requests no network or broad storage permissions.
