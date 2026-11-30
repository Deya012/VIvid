import Foundation

/// One line of the "Vérifications" panel.
public struct Check: Identifiable, Equatable, Sendable {
    public enum Kind: String, CaseIterable, Sendable {
        case mac, rosetta, shaderConverter, rust, victory
    }

    public enum Status: Equatable, Sendable {
        case checking, ok, warning, missing
    }

    /// What the panel offers to fix a check.
    public enum Fix: Equatable, Sendable {
        case openURL(String, label: String)
        case copyCommand(String, label: String)
        /// Runs tools/macos/native-setup.sh.
        case build
        case chooseRepository
    }

    public var id: Kind
    public var title: String
    public var status: Status
    public var detail: String
    public var fixes: [Fix] = []

    public init(_ id: Kind, _ title: String, _ status: Status, _ detail: String, fixes: [Fix] = []) {
        self.id = id
        self.title = title
        self.status = status
        self.detail = detail
        self.fixes = fixes
    }

    /// The game cannot run while this check is not OK.
    public var blocksPlay: Bool {
        switch id {
        case .mac, .rosetta, .shaderConverter, .victory: status != .ok && status != .warning
        case .rust: false
        }
    }

    public static func pending(_ id: Kind) -> Check {
        let titles: [Kind: String] = [
            .mac: "This Mac", .rosetta: "Rosetta 2", .shaderConverter: "Metal Shader Converter",
            .rust: "Rust toolchain", .victory: "victory binary",
        ]
        return Check(id, titles[id] ?? id.rawValue, .checking, "Checking…")
    }
}

/// The Mac the launcher runs on.
public struct MacInfo: Equatable, Sendable {
    public var ramBytes: UInt64
    public var chip: String
    public var appleSilicon: Bool
    public var macOS: String

    /// Whole GiB, as run-native.sh counts them (`hw.memsize / 1073741824`).
    public var ramGB: Int { Int(ramBytes / 1_073_741_824) }

    public static func current() -> MacInfo {
        let version = ProcessInfo.processInfo.operatingSystemVersion
        return MacInfo(
            ramBytes: ProcessInfo.processInfo.physicalMemory,
            chip: sysctlString("machdep.cpu.brand_string") ?? "Mac",
            appleSilicon: sysctlInt("hw.optional.arm64") == 1,
            macOS: "\(version.majorVersion).\(version.minorVersion)" + (version.patchVersion > 0 ? ".\(version.patchVersion)" : "")
        )
    }

    private static func sysctlString(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0 else { return nil }
        var buffer = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buffer, &size, nil, 0) == 0 else { return nil }
        return String(cString: buffer)
    }

    private static func sysctlInt(_ name: String) -> Int32? {
        var value: Int32 = 0
        var size = MemoryLayout<Int32>.size
        return sysctlbyname(name, &value, &size, nil, 0) == 0 ? value : nil
    }
}

/// The probes behind each check. They block (a few seconds at most): call them off the main thread.
public enum Checks {
    public static let shaderConverterPath = "/usr/local/lib/libmetalirconverter.dylib"
    public static let shaderConverterPage = "https://developer.apple.com/metal/shader-converter/"
    /// Converters before 3.0 lack this export, and victory refuses them (#295).
    public static let shaderConverterExport = "_IRCompilerSetFunctionConstantResourceSpace"

    public static func mac(_ info: MacInfo) -> Check {
        let line = "\(info.chip), \(info.ramGB) GB, macOS \(info.macOS)"
        if !info.appleSilicon {
            return Check(.mac, "This Mac", .missing, line + ". Requires Apple Silicon (M1 or later).")
        }
        if info.ramGB < 16 {
            return Check(.mac, "This Mac", .warning, line + ". Under 16 GB: the game will run out of memory.")
        }
        return Check(.mac, "This Mac", .ok, line)
    }

    public static func rosetta() -> Check {
        let installed = Shell.run(["/usr/bin/arch", "-x86_64", "/usr/bin/true"], timeout: 20).ok
        return installed
            ? Check(.rosetta, "Rosetta 2", .ok, "Installed. Unmaintained path, used until arm64 is published.")
            : Check(.rosetta, "Rosetta 2", .missing, "Not installed. The game's x86-64 code runs under it.",
                    fixes: [.copyCommand("softwareupdate --install-rosetta --agree-to-license", label: "Copy Install Command")])
    }

    public static func shaderConverter(path: String = shaderConverterPath) -> Check {
        let download = Check.Fix.openURL(shaderConverterPage, label: "Download from Apple")
        guard FileManager.default.fileExists(atPath: path) else {
            return Check(.shaderConverter, "Metal Shader Converter", .missing,
                         "Not found at \(path). Required to translate shaders. Free with an Apple ID.",
                         fixes: [download])
        }
        let nm = Shell.run(["/usr/bin/nm", "-gU", path], timeout: 30)
        if !nm.ok {
            return Check(.shaderConverter, "Metal Shader Converter", .ok, "Installed (version not checked)")
        }
        if !nm.stdout.contains(shaderConverterExport) {
            return Check(.shaderConverter, "Metal Shader Converter", .missing,
                         "Older than 3.0, which victory refuses. Install 3.0 or later.",
                         fixes: [download])
        }
        return Check(.shaderConverter, "Metal Shader Converter", .ok, "Installed (3.0 or later)")
    }

    /// rustup and cargo where tools/macos/native-binary.sh's `find_rustup` looks for them.
    public static func rust(environment: [String: String] = Shell.childEnvironment()) -> Check {
        let home = environment["HOME"] ?? NSHomeDirectory()
        let dirs = (environment["PATH"] ?? "").split(separator: ":").map(String.init)
            + [(environment["CARGO_HOME"] ?? home + "/.cargo") + "/bin", "/opt/homebrew/opt/rustup/bin"]
        func find(_ tool: String) -> String? {
            dirs.map { $0 + "/" + tool }.first { FileManager.default.isExecutableFile(atPath: $0) }
        }
        let fixes: [Check.Fix] = [
            .openURL("https://rustup.rs", label: "rustup.rs"),
            .copyCommand("curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh", label: "Copy Install Command"),
        ]
        switch (find("rustup"), find("cargo")) {
        case (.some, .some):
            return Check(.rust, "Rust toolchain", .ok, "rustup and cargo found")
        case (nil, _):
            return Check(.rust, "Rust toolchain", .missing,
                         "rustup not found. Needed to build victory (Homebrew's rust formula does not work).", fixes: fixes)
        case (_, nil):
            return Check(.rust, "Rust toolchain", .missing, "cargo not found.", fixes: fixes)
        }
    }

    /// The `victory` binary, found as tools/macos/native-binary.sh's `native_binary` finds it
    /// (Cargo's target directory, then `x86_64-apple-darwin/release/victory`).
    public static func victory(repository: URL?, environment: [String: String] = Shell.childEnvironment()) -> (Check, String?) {
        guard let repository else {
            return (Check(.victory, "victory binary", .missing,
                          "Port checkout not found (the folder with tools/macos/run-native.sh).",
                          fixes: [.chooseRepository]), nil)
        }
        let out = Shell.run(
            ["/bin/bash", "-c", "source tools/macos/native-binary.sh && native_binary"],
            in: repository, environment: environment, timeout: 120
        )
        let path = out.stdout.trimmingCharacters(in: .whitespacesAndNewlines)
        guard out.ok, path.hasPrefix("/") else {
            let why = out.stderr.split(separator: "\n").last.map(String.init) ?? "cargo did not answer."
            return (Check(.victory, "victory binary", .missing, "Cannot locate the build output: \(why)", fixes: [.build]), nil)
        }
        guard FileManager.default.isExecutableFile(atPath: path) else {
            return (Check(.victory, "victory binary", .missing,
                          "Not built yet. Build runs tools/macos/native-setup.sh (a few minutes).",
                          fixes: [.build]), path)
        }
        let date = (try? FileManager.default.attributesOfItem(atPath: path)[.modificationDate] as? Date)
            .map { "Built " + $0.formatted(.dateTime.month(.abbreviated).day().hour().minute()) } ?? "Built"
        return (Check(.victory, "victory binary", .ok, date, fixes: [.build]), path)
    }
}
