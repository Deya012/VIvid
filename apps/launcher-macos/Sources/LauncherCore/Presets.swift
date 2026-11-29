import Foundation

/// The three presets. Each is the base of `tools/macos/play-16gb.sh` plus a few variables.
public enum Preset: String, CaseIterable, Codable, Sendable, Identifiable {
    case performance
    case normal
    case quality

    public var id: String { rawValue }

    /// Quality asks for this much RAM, in whole GiB.
    public static let qualityMinimumRAMGB = 24

    public var title: String {
        switch self {
        case .performance: "Performance"
        case .normal: "Normal"
        case .quality: "Quality"
        }
    }

    /// The settings in a few words.
    public var settingsLine: String {
        switch self {
        case .performance: "720p · 50% render scale · textures ≤ 512"
        case .normal: "720p · textures ≤ 1024"
        case .quality: "1080p · textures ≤ 2048"
        }
    }

    /// What is known about the preset, without promising frame rates nobody measured.
    public var summary: String {
        switch self {
        case .performance: "Half-resolution rendering. Softer image, less GPU work. Not yet measured."
        case .normal: "The settings of play-16gb.sh, plus VICTORY_FOLLOW_CHANGED. Validated on an M4 with 16 GB: 30 minutes in the prologue, about 2 fps."
        case .quality: "Needs 24 GB or more. Not yet validated."
        }
    }

    public func isAvailable(ramGB: Int) -> Bool {
        self != .quality || ramGB >= Self.qualityMinimumRAMGB
    }

    /// Why the preset is greyed out on this Mac, or nil if it is not.
    public func unavailableReason(ramGB: Int) -> String? {
        guard !isAvailable(ramGB: ramGB) else { return nil }
        return "Needs \(Self.qualityMinimumRAMGB) GB of memory; this Mac has \(ramGB) GB. At 1080p with 2048 textures the game outgrows the memory Metal can use on \(ramGB) GB, and the image freezes."
    }

    /// The preset to use on this Mac: a saved Quality falls back to Normal below 24 GB.
    public func effective(ramGB: Int) -> Preset {
        isAvailable(ramGB: ramGB) ? self : .normal
    }
}

/// An override in the "Avancé" section: keep the preset's value, leave the variable out, or set one.
public enum Setting<Value: Codable & Equatable & Sendable>: Codable, Equatable, Sendable {
    case preset
    case unset
    case value(Value)
}

/// What the "Avancé" section changes on top of the preset.
public struct Overrides: Codable, Equatable, Sendable {
    /// `VICTORY_OUTPUT` (`<w>x<h>`); `.unset` is the title's own 1920x1080.
    public var output: Setting<String> = .preset
    /// `VICTORY_TEXTURE_MAX_SIDE`; `.unset` is no cap.
    public var textureMaxSide: Setting<Int> = .preset
    /// `VICTORY_RENDER_SCALE`, 0.5 to 1.0; `.unset` is the title's own scale.
    public var renderScale: Setting<Double> = .preset
    /// `VICTORY_AMBIENT`: `.preset` keeps the base's `0` (off), `.unset` leaves it to the host,
    /// another level is `constant:<level>`.
    public var ambient: Setting<Double> = .preset
    /// `VICTORY_HOLD_BYTE`: `.preset` sets it for game version 1.0.2.1 only, `.value(true)`
    /// forces it, `.value(false)` or `.unset` leaves it out.
    public var holdByte: Setting<Bool> = .preset
    /// `VICTORY_POOL_WINDOWS_LOOK=1` instead of 0: buildings and scenery come back (with 0 the
    /// GPU reads zeros for data it reads by address), but the world loads about twice as slowly
    /// and takes about 2 GB more. Experimental, off by default.
    public var fullScenery = false

    public init() {}

    /// Missing keys are `.preset`, so a new override does not break saved settings.
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        output = (try? c.decodeIfPresent(Setting<String>.self, forKey: .output)) ?? .preset
        textureMaxSide = (try? c.decodeIfPresent(Setting<Int>.self, forKey: .textureMaxSide)) ?? .preset
        renderScale = (try? c.decodeIfPresent(Setting<Double>.self, forKey: .renderScale)) ?? .preset
        ambient = (try? c.decodeIfPresent(Setting<Double>.self, forKey: .ambient)) ?? .preset
        holdByte = (try? c.decodeIfPresent(Setting<Bool>.self, forKey: .holdByte)) ?? .preset
        fullScenery = (try? c.decodeIfPresent(Bool.self, forKey: .fullScenery)) ?? false
    }

    public var isEmpty: Bool { self == Overrides() }
}

/// One variable passed to the run, and where its value comes from.
public struct EnvEntry: Equatable, Sendable, Identifiable {
    public enum Source: String, Sendable {
        case base, preset, override
    }

    public var key: String
    public var value: String
    public var source: Source
    public var id: String { key }

    public init(_ key: String, _ value: String, _ source: Source) {
        self.key = key
        self.value = value
        self.source = source
    }
}

/// The variables of a run, in a stable order, with the notes the "Avancé" section shows.
public struct LaunchEnvironment: Equatable, Sendable {
    public var entries: [EnvEntry] = []
    /// Variables left out on purpose, with why (e.g. the hold byte on another game version).
    public var notes: [String] = []

    public subscript(key: String) -> String? {
        entries.first { $0.key == key }?.value
    }

    public var dictionary: [String: String] {
        Dictionary(entries.map { ($0.key, $0.value) }, uniquingKeysWith: { _, last in last })
    }

    /// `KEY=value` words, as a shell would show them.
    public var commandLine: String {
        entries.map { "\($0.key)=\($0.value)" }.joined(separator: " ")
    }

    mutating func set(_ key: String, _ value: String, _ source: EnvEntry.Source) {
        if let i = entries.firstIndex(where: { $0.key == key }) {
            entries[i] = EnvEntry(key, value, source)
        } else {
            entries.append(EnvEntry(key, value, source))
        }
    }

    mutating func remove(_ key: String) {
        entries.removeAll { $0.key == key }
    }
}

public enum EnvironmentBuilder {
    /// The game version `VICTORY_HOLD_BYTE`'s address belongs to.
    public static let holdByteGameVersion = "1.0.2.1"
    public static let holdByte = ("VICTORY_HOLD_BYTE", "1471b6330:1")

    /// The base every preset shares: `tools/macos/play-16gb.sh` (29 November 2026, M4 16 GB)
    /// without its texture cap and output size, which the presets set, plus
    /// `VICTORY_FOLLOW_CHANGED=1` and `VICTORY_AMBIENT=0`.
    public static let base: [(String, String)] = [
        // Only the 16 MiB slices of title memory the GPU uses are wired for it.
        ("VICTORY_POOL_WINDOWS", "1"),
        ("VICTORY_POOL_WINDOWS_LOOK", "0"),
        ("VICTORY_POOL_WINDOW_MIB", "16"),
        // Texture memory: residency by heap sets, a budget, top mip levels dropped.
        ("VICTORY_METAL_RESIDENCY_SETS", "heap"),
        ("VICTORY_METAL_TEXTURE_BUDGET_MB", "4348"),
        ("VICTORY_TEXTURE_DROP_TOP_MIP", "3"),
        // Translated shaders stay in the disk cache instead of memory.
        ("VICTORY_PREWARM_TO_DISK", "1"),
        // The title's own watchdog does not cut long loads (game version 1.0.2.1 only).
        holdByte,
        // If the title faults, the log keeps the object it was given and the call chain.
        ("VICTORY_PEEK", "rdi+0,rdi+8,rdi+10,rdi+18,rdi+20,rdi+28"),
        // Only the views over title pages whose mappings changed are followed, not every one
        // (about 30 ms less CPU time a frame, measured on 29 November).
        ("VICTORY_FOLLOW_CHANGED", "1"),
        // The host's ambient stand-in (on by default since the integration of 29 November) lights
        // far too many textures and washes the whole image out: off until it picks its targets.
        ("VICTORY_AMBIENT", "0"),
    ]

    /// What each preset adds to the base; nil leaves the variable out.
    public static func presetValues(_ preset: Preset) -> [(String, String?)] {
        switch preset {
        case .performance:
            [("VICTORY_OUTPUT", "1280x720"), ("VICTORY_TEXTURE_MAX_SIDE", "512"), ("VICTORY_RENDER_SCALE", "0.5")]
        case .normal:
            [("VICTORY_OUTPUT", "1280x720"), ("VICTORY_TEXTURE_MAX_SIDE", "1024"), ("VICTORY_RENDER_SCALE", nil)]
        case .quality:
            [("VICTORY_OUTPUT", nil), ("VICTORY_TEXTURE_MAX_SIDE", "2048"), ("VICTORY_RENDER_SCALE", nil)]
        }
    }

    /// The output sizes the title knows (`crates/victory-loader/src/resolution.rs`, `MODES`).
    public static let outputModes = ["1280x720", "1664x936", "1920x1080", "2560x1440", "3840x2160"]
    /// Powers of two `VICTORY_TEXTURE_MAX_SIDE` accepts (128 to 8192); the ones offered.
    public static let textureSides = [512, 1024, 2048, 4096]
    public static let renderScaleRange: ClosedRange<Double> = 0.5...1.0

    /// The variables of a run with `preset` and `overrides`, for a game whose version is
    /// `gameVersion` (nil when unknown).
    public static func build(preset: Preset, overrides: Overrides = Overrides(), gameVersion: String?) -> LaunchEnvironment {
        var env = LaunchEnvironment()
        for (key, value) in base {
            env.set(key, value, .base)
        }
        for (key, value) in presetValues(preset) {
            if let value { env.set(key, value, .preset) }
        }

        apply(overrides.output, to: "VICTORY_OUTPUT", in: &env) { mode in
            outputModes.contains(mode) ? mode : nil
        }
        apply(overrides.textureMaxSide, to: "VICTORY_TEXTURE_MAX_SIDE", in: &env) { side in
            side >= 128 && side <= 8192 && side.nonzeroBitCount == 1 ? String(side) : nil
        }
        apply(overrides.renderScale, to: "VICTORY_RENDER_SCALE", in: &env) { scale in
            renderScaleRange.contains(scale) ? formatScale(scale) : nil
        }
        switch overrides.ambient {
        case .preset:
            break
        case .unset:
            env.remove("VICTORY_AMBIENT")
        case .value(let level) where level <= 0:
            env.set("VICTORY_AMBIENT", "0", .override)
        case .value(let level):
            env.set("VICTORY_AMBIENT", "constant:\(formatScale(level))", .override)
        }

        if overrides.fullScenery {
            env.set("VICTORY_POOL_WINDOWS_LOOK", "1", .override)
        }

        switch overrides.holdByte {
        case .preset:
            if gameVersion != holdByteGameVersion {
                env.remove(holdByte.0)
                env.notes.append(
                    gameVersion.map {
                        "\(holdByte.0) left out: its address is for game version \(holdByteGameVersion); this folder holds \($0)."
                    } ?? "\(holdByte.0) left out: unknown game version (no readable MicrosoftGame.config); its address is for \(holdByteGameVersion) only."
                )
            }
        case .value(true):
            env.set(holdByte.0, holdByte.1, .override)
        case .value(false), .unset:
            env.remove(holdByte.0)
        }
        return env
    }

    private static func apply<V>(
        _ setting: Setting<V>, to key: String, in env: inout LaunchEnvironment, _ format: (V) -> String?
    ) {
        switch setting {
        case .preset:
            break
        case .unset:
            env.remove(key)
        case .value(let v):
            if let text = format(v) { env.set(key, text, .override) }
        }
    }

    /// `0.5`, `0.75`, `1`: no trailing zeros, a dot whatever the locale.
    public static func formatScale(_ value: Double) -> String {
        var text = String(format: "%.3f", locale: Locale(identifier: "en_US_POSIX"), value)
        while text.hasSuffix("0") { text.removeLast() }
        if text.hasSuffix(".") { text.removeLast() }
        return text
    }
}

extension Setting: Hashable where Value: Hashable {}
