import CryptoKit
import Foundation

/// What a build of the recompiled title writes last in its folder (`victory-arm64.json`), and
/// erases when it starts: files alone prove nothing about which code they hold.
public struct Arm64Manifest: Codable, Equatable, Sendable {
    public static let fileName = "victory-arm64.json"

    public var format: Int
    public var gameVersion: String
    /// Of the game folder's own executable.
    public var exeSha256: String
    /// The `VICTORY_OUTPUT` the title was lifted for; empty for the title's 1080p.
    public var output: String
    /// The arm64 victory, as an absolute path.
    public var binary: String
    public var binarySha256: String
    /// Bytes of the recompiled executable's library.
    public var librarySize: Int
}

/// What runs the title's code.
public enum Engine: Equatable, Sendable {
    /// The main path: the title recompiled for the Mac's processor.
    case arm64
    /// The fallback until arm64 is published; unmaintained.
    case rosetta

    public var label: String {
        switch self {
        case .arm64: "arm64"
        case .rosetta: "Rosetta · unmaintained"
        }
    }
}

/// Whether a recompiled title matches the game, the port and the run's variables. A check only:
/// the launcher does not start arm64 runs yet. The game's DLLs are not covered by the manifest.
public enum Arm64 {
    /// Patches of the title's code, which recompiled code does not carry.
    public static let unsupported = ["VICTORY_RENDER_SCALE", "VICTORY_UPSCALER"]

    /// Off until arm64 runs from the launcher are confirmed: every run is Rosetta's meanwhile.
    public static let confirmed = false

    /// arm64 when its library was found valid (and for the current output), else Rosetta.
    public static func engine(libraryValid: Bool, confirmed: Bool = confirmed) -> Engine {
        confirmed && libraryValid ? .arm64 : .rosetta
    }

    /// The manifest of a finished library, or nil.
    public static func manifest(in folder: URL) -> Arm64Manifest? {
        FileManager.default.contents(atPath: folder.appendingPathComponent(Arm64Manifest.fileName).path)
            .flatMap { try? JSONDecoder().decode(Arm64Manifest.self, from: $0) }
            .flatMap { $0.format == 1 ? $0 : nil }
    }

    /// What an arm64 run adds to `environment`: the library, and the binary run-native.sh starts
    /// instead of the x86-64 one. The caller has checked the library ([`problem`]).
    public static func environment(_ environment: LaunchEnvironment, folder: URL, manifest: Arm64Manifest) -> LaunchEnvironment {
        var env = environment
        env.set("VICTORY_LIFT_DIR", folder.path, .engine)
        env.set("VICTORY_BINARY", manifest.binary, .engine)
        return env
    }

    /// Whether `preset` can run on arm64 at all: none of its variables patches the title's code.
    public static func supports(_ preset: Preset) -> Bool {
        !EnvironmentBuilder.presetValues(preset).contains { $0.1 != nil && unsupported.contains($0.0) }
    }

    /// Why the recompiled title in `folder` cannot be used, or nil. Reads whole files: call it off
    /// the main thread.
    public static func problem(
        folder: URL, gameFolder: URL, gameVersion: String?, repository: URL, environment: LaunchEnvironment,
        hash: (URL) -> String? = FileHashes.shared.sha256
    ) -> String? {
        let fm = FileManager.default
        guard let data = fm.contents(atPath: folder.appendingPathComponent(Arm64Manifest.fileName).path) else {
            return "No finished library in this folder."
        }
        guard let manifest = try? JSONDecoder().decode(Arm64Manifest.self, from: data), manifest.format == 1 else {
            return "\(Arm64Manifest.fileName) is not readable by this launcher."
        }
        guard let exe = GameFolder.executable(in: gameFolder) else { return "Choose the game folder." }
        let scripts = fm.contents(atPath: repository.appendingPathComponent(PortRepository.binaryScript).path) ?? Data()
        guard String(decoding: scripts, as: UTF8.self).contains("VICTORY_BINARY") else {
            return "This checkout cannot start another binary (native-binary.sh has no VICTORY_BINARY)."
        }
        guard manifest.gameVersion == gameVersion else {
            return "Built for game version \(manifest.gameVersion)."
        }
        if let key = unsupported.first(where: { environment[$0] != nil }) {
            return "\(key) has no effect on recompiled code: use another preset."
        }
        guard manifest.output == environment["VICTORY_OUTPUT"] ?? "" else {
            return "Built for \(manifest.output.isEmpty ? "1920x1080" : manifest.output), not the current output."
        }
        let stem = exe.deletingPathExtension().lastPathComponent.lowercased()
        let library = folder.appendingPathComponent(stem).appendingPathComponent("lib\(stem).dylib")
        let size = (try? fm.attributesOfItem(atPath: library.path)[.size] as? Int) ?? nil
        guard size == manifest.librarySize, fm.fileExists(atPath: folder.appendingPathComponent("rt/librt.dylib").path) else {
            return "The library is incomplete or was rebuilt."
        }
        guard manifest.binary.hasPrefix("/"), fm.isExecutableFile(atPath: manifest.binary),
              hash(URL(fileURLWithPath: manifest.binary)) == manifest.binarySha256.lowercased()
        else { return "The arm64 VIvid engine is missing or was rebuilt." }
        guard hash(exe) == manifest.exeSha256.lowercased() else {
            return "Built from another executable than this folder's."
        }
        return nil
    }
}

/// SHA-256 of files, kept while their size and modification date do not change.
public final class FileHashes: @unchecked Sendable {
    public static let shared = FileHashes()
    private struct Key: Hashable { let path: String, size: Int, modified: Date }
    private let lock = NSLock()
    private var known: [Key: String] = [:]

    public init() {}

    public func sha256(_ url: URL) -> String? {
        guard let a = try? FileManager.default.attributesOfItem(atPath: url.path),
              let size = a[.size] as? Int, let modified = a[.modificationDate] as? Date else { return nil }
        let key = Key(path: url.path, size: size, modified: modified)
        lock.lock()
        let cached = known[key]
        lock.unlock()
        if let cached { return cached }
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        var hasher = SHA256()
        do {
            while try autoreleasepool(invoking: {
                guard let chunk = try handle.read(upToCount: 4 << 20), !chunk.isEmpty else { return false }
                hasher.update(data: chunk)
                return true
            }) {}
        } catch { return nil }
        let text = hasher.finalize().map { String(format: "%02x", $0) }.joined()
        lock.lock()
        known[key] = text
        lock.unlock()
        return text
    }
}
