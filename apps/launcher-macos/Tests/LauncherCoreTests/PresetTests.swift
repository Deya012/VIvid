import Foundation
import Testing
@testable import LauncherCore

/// The variables tools/macos/play-16gb.sh sets for every run, plus VICTORY_FOLLOW_CHANGED=0
/// (the filter can miss a remap) and VICTORY_AMBIENT=0 (the stand-in washes the image out), as the
/// presets must keep them.
private let play16GBBase: [String: String] = [
    "VICTORY_POOL_WINDOWS": "1",
    "VICTORY_POOL_WINDOWS_LOOK": "0",
    "VICTORY_POOL_WINDOW_MIB": "16",
    "VICTORY_METAL_RESIDENCY_SETS": "heap",
    "VICTORY_METAL_TEXTURE_BUDGET_MB": "4348",
    "VICTORY_TEXTURE_DROP_TOP_MIP": "3",
    "VICTORY_PREWARM_TO_DISK": "1",
    "VICTORY_HOLD_BYTE": "1471b6330:1",
    "VICTORY_PEEK": "rdi+0,rdi+8,rdi+10,rdi+18,rdi+20,rdi+28",
    "VICTORY_FOLLOW_CHANGED": "0",
    "VICTORY_AMBIENT": "0",
]

private func env(_ preset: Preset, _ overrides: Overrides = Overrides(), version: String? = "1.0.2.1") -> [String: String] {
    EnvironmentBuilder.build(preset: preset, overrides: overrides, gameVersion: version).dictionary
}

@Suite struct PresetMapping {
    @Test func performanceIsTheBasePlusHalfScale() {
        #expect(env(.performance) == play16GBBase.merging([
            "VICTORY_OUTPUT": "1280x720",
            "VICTORY_TEXTURE_MAX_SIDE": "512",
            "VICTORY_RENDER_SCALE": "0.5",
        ]) { $1 })
    }

    @Test func normalIsPlay16GB() {
        // play-16gb.sh without --1080p, plus the base's two additions.
        #expect(env(.normal) == play16GBBase.merging([
            "VICTORY_OUTPUT": "1280x720",
            "VICTORY_TEXTURE_MAX_SIDE": "1024",
        ]) { $1 })
    }

    @Test func qualityLeavesTheOutputToTheTitle() {
        let quality = env(.quality)
        #expect(quality["VICTORY_OUTPUT"] == nil)
        #expect(quality == play16GBBase.merging(["VICTORY_TEXTURE_MAX_SIDE": "2048"]) { $1 })
    }

    @Test func entriesKeepAStableOrderAndTheirSource() {
        let built = EnvironmentBuilder.build(preset: .normal, gameVersion: "1.0.2.1")
        #expect(built.entries.map(\.key) == EnvironmentBuilder.base.map(\.0) + ["VICTORY_OUTPUT", "VICTORY_TEXTURE_MAX_SIDE"])
        #expect(built.entries.filter { $0.source == .preset }.map(\.key) == ["VICTORY_OUTPUT", "VICTORY_TEXTURE_MAX_SIDE"])
        #expect(built.notes.isEmpty)
    }
}

@Suite struct QualityGate {
    @Test(arguments: [8, 16, 18, 23])
    func qualityIsOffBelow24GB(ramGB: Int) {
        #expect(!Preset.quality.isAvailable(ramGB: ramGB))
        #expect(Preset.quality.unavailableReason(ramGB: ramGB) != nil)
        #expect(Preset.quality.effective(ramGB: ramGB) == .normal)
        #expect(Preset.performance.isAvailable(ramGB: ramGB) && Preset.normal.isAvailable(ramGB: ramGB))
    }

    @Test(arguments: [24, 32, 64, 128])
    func qualityIsOnFrom24GB(ramGB: Int) {
        #expect(Preset.quality.isAvailable(ramGB: ramGB))
        #expect(Preset.quality.unavailableReason(ramGB: ramGB) == nil)
        #expect(Preset.quality.effective(ramGB: ramGB) == .quality)
    }

    @Test func ramIsCountedInWholeGiBAsRunNativeDoes() {
        let mac = MacInfo(ramBytes: 17_179_869_184, chip: "Apple M4", appleSilicon: true, macOS: "27.0")
        #expect(mac.ramGB == 16)
        #expect(MacInfo(ramBytes: 25_769_803_776, chip: "", appleSilicon: true, macOS: "").ramGB == 24)
    }
}

@Suite struct HoldByte {
    @Test func keptForTheVersionItsAddressBelongsTo() {
        #expect(env(.normal, version: "1.0.2.1")["VICTORY_HOLD_BYTE"] == "1471b6330:1")
    }

    @Test(arguments: [String?.none, "1.0.3.0", "1.0.2.0"])
    func leftOutForAnyOtherVersion(version: String?) {
        let built = EnvironmentBuilder.build(preset: .normal, gameVersion: version)
        #expect(built["VICTORY_HOLD_BYTE"] == nil)
        #expect(built.notes.count == 1)
    }

    @Test func overridesForceOrDropIt() {
        var always = Overrides()
        always.holdByte = .value(true)
        #expect(env(.normal, always, version: "9.9")["VICTORY_HOLD_BYTE"] == "1471b6330:1")
        var never = Overrides()
        never.holdByte = .value(false)
        #expect(env(.normal, never)["VICTORY_HOLD_BYTE"] == nil)
    }
}

@Suite struct AdvancedOverrides {
    @Test func outputCanBeChangedOrLeftToTheTitle() {
        var o = Overrides()
        o.output = .value("1664x936")
        #expect(env(.quality, o)["VICTORY_OUTPUT"] == "1664x936")
        o.output = .unset
        #expect(env(.performance, o)["VICTORY_OUTPUT"] == nil)
        // Not one of the title's modes: the preset's stays.
        o.output = .value("1000x500")
        #expect(env(.normal, o)["VICTORY_OUTPUT"] == "1280x720")
    }

    @Test func textureCapTakesPowersOfTwoFrom128To8192() {
        var o = Overrides()
        o.textureMaxSide = .value(4096)
        #expect(env(.normal, o)["VICTORY_TEXTURE_MAX_SIDE"] == "4096")
        o.textureMaxSide = .unset
        #expect(env(.normal, o)["VICTORY_TEXTURE_MAX_SIDE"] == nil)
        for bad in [100, 3000, 64, 16384] {
            o.textureMaxSide = .value(bad)
            #expect(env(.normal, o)["VICTORY_TEXTURE_MAX_SIDE"] == "1024")
        }
    }

    @Test func renderScaleStaysWithinWhatTheHostAccepts() {
        var o = Overrides()
        o.renderScale = .value(0.75)
        #expect(env(.normal, o)["VICTORY_RENDER_SCALE"] == "0.75")
        o.renderScale = .value(1)
        #expect(env(.performance, o)["VICTORY_RENDER_SCALE"] == "1")
        o.renderScale = .unset
        #expect(env(.performance, o)["VICTORY_RENDER_SCALE"] == nil)
        o.renderScale = .value(0.25)
        #expect(env(.performance, o)["VICTORY_RENDER_SCALE"] == "0.5")
    }

    @Test func ambientIsOffUnlessALevelOrTheHostDefaultIsAsked() {
        var o = Overrides()
        for preset in Preset.allCases {
            #expect(env(preset, o)["VICTORY_AMBIENT"] == "0")
        }
        o.ambient = .unset
        #expect(env(.normal, o)["VICTORY_AMBIENT"] == nil)
        o.ambient = .value(0)
        #expect(env(.normal, o)["VICTORY_AMBIENT"] == "0")
        o.ambient = .value(0.5)
        #expect(env(.normal, o)["VICTORY_AMBIENT"] == "constant:0.5")
    }

    @Test func fullSceneryLooksIntoPoolWindows() {
        var o = Overrides()
        #expect(env(.normal, o)["VICTORY_POOL_WINDOWS_LOOK"] == "0")
        o.fullScenery = true
        let built = EnvironmentBuilder.build(preset: .normal, overrides: o, gameVersion: "1.0.2.1")
        #expect(built["VICTORY_POOL_WINDOWS_LOOK"] == "1")
        #expect(built.entries.first { $0.key == "VICTORY_POOL_WINDOWS_LOOK" }?.source == .override)
        #expect(!o.isEmpty)
    }

    @Test func overridesAreMarkedAsSuch() {
        var o = Overrides()
        o.textureMaxSide = .value(2048)
        let built = EnvironmentBuilder.build(preset: .normal, overrides: o, gameVersion: "1.0.2.1")
        #expect(built.entries.first { $0.key == "VICTORY_TEXTURE_MAX_SIDE" }?.source == .override)
        #expect(!o.isEmpty && Overrides().isEmpty)
    }

    @Test func scalesPrintWithADotWhateverTheLocale() {
        #expect(EnvironmentBuilder.formatScale(0.5) == "0.5")
        #expect(EnvironmentBuilder.formatScale(0.625) == "0.625")
        #expect(EnvironmentBuilder.formatScale(1.0) == "1")
    }
}

@Suite struct SavedSettings {
    @Test func roundTripsThroughJSON() throws {
        var s = LauncherSettings()
        s.gameFolder = "/Games/Folder"
        s.preset = .performance
        s.overrides.renderScale = .value(0.75)
        s.overrides.output = .unset
        s.lockFile = "/tmp/game.lock"
        let back = try JSONDecoder().decode(LauncherSettings.self, from: JSONEncoder().encode(s))
        #expect(back == s)
    }

    @Test func missingKeysKeepTheirDefaults() throws {
        let s = try JSONDecoder().decode(LauncherSettings.self, from: Data(#"{"gameFolder":"/G","overrides":{}}"#.utf8))
        #expect(s.gameFolder == "/G")
        #expect(s.preset == .normal)
        #expect(s.overrides.isEmpty)
        #expect(s.lockFile.isEmpty)
    }
}
