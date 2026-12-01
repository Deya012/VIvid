// Metal keeps its shader caches in a folder named after the process's bundle identifier. Without one,
// every such process shares a folder, where one architecture's run empties the other's entries: the
// game and the tests then compile each other's pipelines again and again. These are the crate's tests and tools.
fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if os == "macos" {
        // Embedded in `__TEXT,__info_plist`, which `NSBundle` reads for an executable with no bundle.
        let arch = if arch == "aarch64" { "arm64" } else { &arch };
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>io.github.deya012.victory.tests.{arch}</string><key>CFBundleName</key><string>victory</string></dict></plist>\n"
        );
        let path = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("Info.plist");
        std::fs::write(&path, plist).unwrap();
        println!("cargo:rustc-link-arg=-Wl,-sectcreate,__TEXT,__info_plist,{}", path.display());
    }
    println!("cargo:rerun-if-changed=build.rs");
}
