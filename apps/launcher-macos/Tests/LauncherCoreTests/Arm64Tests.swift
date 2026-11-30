import Foundation
import Testing
@testable import LauncherCore

@Suite struct Arm64Library {
    /// A game, a port and a finished library that all match; `edit` breaks one thing.
    private func problem(
        _ preset: Preset = .normal, overrides: Overrides = Overrides(), version: String? = "1.0.2.1",
        edit: (URL, inout Arm64Manifest) throws -> Void = { _, _ in }
    ) throws -> String? {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("arm64-\(UUID().uuidString)")
        defer { try? fm.removeItem(at: root) }
        func write(_ path: String, _ text: String) throws {
            let url = root.appendingPathComponent(path)
            try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(text.utf8).write(to: url)
        }
        try write("game/game_scarlett_master.exe", "exe")
        try write("port/tools/macos/native-binary.sh", "VICTORY_BINARY")
        try write("lift/rt/librt.dylib", "rt")
        try write("lift/game_scarlett_master/libgame_scarlett_master.dylib", "library")
        try write("victory", "binary")
        let binary = root.appendingPathComponent("victory")
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: binary.path)
        var manifest = Arm64Manifest(
            format: 1, gameVersion: "1.0.2.1",
            exeSha256: FileHashes().sha256(root.appendingPathComponent("game/game_scarlett_master.exe"))!,
            output: "1280x720", binary: binary.path, binarySha256: FileHashes().sha256(binary)!, librarySize: 7)
        try edit(root, &manifest)
        if manifest.format != 0 {
            try JSONEncoder().encode(manifest).write(to: root.appendingPathComponent("lift/victory-arm64.json"))
        }
        return Arm64.problem(
            folder: root.appendingPathComponent("lift"), gameFolder: root.appendingPathComponent("game"), gameVersion: version,
            repository: root.appendingPathComponent("port"),
            environment: EnvironmentBuilder.build(preset: preset, overrides: overrides, gameVersion: version))
    }

    @Test func acceptsOnlyAMatchingLibrary() throws {
        #expect(try problem() == nil)
        #expect(try problem { _, m in m.format = 0 } != nil, "no manifest: files alone prove nothing")
        #expect(try problem { _, m in m.format = 2 } != nil)
        #expect(try problem(version: "1.0.3.0") != nil)
        #expect(try problem(version: nil) != nil)
        #expect(try problem { _, m in m.output = "" } != nil)
        #expect(try problem { _, m in m.librarySize = 8 } != nil)
        #expect(try problem { _, m in m.exeSha256 = "0" } != nil)
        #expect(try problem { _, m in m.binarySha256 = "0" } != nil)
        #expect(try problem { root, _ in try Data().write(to: root.appendingPathComponent("port/tools/macos/native-binary.sh")) } != nil)
        #expect(try problem { root, _ in try FileManager.default.removeItem(at: root.appendingPathComponent("lift/rt")) } != nil)
    }

    @Test func refusesCodePatchesAndAnotherOutput() throws {
        #expect(try problem(.performance)?.hasPrefix("VICTORY_RENDER_SCALE") == true)
        #expect(try problem(.quality) != nil)
        var native = Overrides()
        native.output = .unset
        #expect(try problem(overrides: native) { _, m in m.output = "" } == nil)
    }

    @Test func theEngineIsArm64OnlyOnceConfirmedAndValid() {
        #expect(Arm64.engine(libraryValid: true, confirmed: true) == .arm64)
        #expect(Arm64.engine(libraryValid: false, confirmed: true) == .rosetta)
        #expect(Arm64.engine(libraryValid: true, confirmed: false) == .rosetta)
        #expect(!Arm64.confirmed && Arm64.engine(libraryValid: true) == .rosetta)
    }

    @Test func anArm64RunAddsItsLibraryAndBinaryAndNothingElse() {
        let base = EnvironmentBuilder.build(preset: .normal, gameVersion: "1.0.2.1")
        let manifest = Arm64Manifest(format: 1, gameVersion: "1.0.2.1", exeSha256: "", output: "1280x720",
                                     binary: "/b/victory", binarySha256: "", librarySize: 1)
        let env = Arm64.environment(base, folder: URL(fileURLWithPath: "/lift"), manifest: manifest)
        #expect(env.dictionary == base.dictionary.merging(["VICTORY_LIFT_DIR": "/lift", "VICTORY_BINARY": "/b/victory"]) { $1 })
        #expect(env.entries.filter { $0.source == .engine }.count == 2)
    }

    @Test func performanceCannotRunOnArm64() {
        #expect(!Arm64.supports(.performance) && Arm64.supports(.normal) && Arm64.supports(.quality))
    }

    @Test func readsAFinishedManifestOnly() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("manifest-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        #expect(Arm64.manifest(in: dir) == nil)
        var m = Arm64Manifest(format: 2, gameVersion: "", exeSha256: "", output: "", binary: "", binarySha256: "", librarySize: 0)
        try JSONEncoder().encode(m).write(to: dir.appendingPathComponent(Arm64Manifest.fileName))
        #expect(Arm64.manifest(in: dir) == nil)
        m.format = 1
        try JSONEncoder().encode(m).write(to: dir.appendingPathComponent(Arm64Manifest.fileName))
        #expect(Arm64.manifest(in: dir) == m)
    }

    @Test func noPresetAsksForArm64() {
        for preset in Preset.allCases {
            let env = EnvironmentBuilder.build(preset: preset, gameVersion: "1.0.2.1")
            #expect(env["VICTORY_LIFT_DIR"] == nil && env["VICTORY_BINARY"] == nil)
        }
    }

    @Test func hashesFilesAndSeesThemChange() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("hash-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: url) }
        let hashes = FileHashes()
        try Data("abc".utf8).write(to: url)
        #expect(hashes.sha256(url) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        try Data("abcd".utf8).write(to: url)
        #expect(hashes.sha256(url)?.hasPrefix("88d4266f") == true)
    }
}
