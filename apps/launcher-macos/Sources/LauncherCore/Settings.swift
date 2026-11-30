import Foundation

/// What the launcher remembers between launches (UserDefaults, as JSON).
public struct LauncherSettings: Codable, Equatable, Sendable {
    public var gameFolder: String?
    /// The port's checkout, when chosen by hand (else the one build-app.sh wrote into the app).
    public var repositoryFolder: String?
    public var preset: Preset = .normal
    public var overrides = Overrides()
    /// A file to hold with `/usr/bin/lockf -k` before the game starts; empty for none.
    public var lockFile: String = ""
    /// A file present while the game runs (inside the lock), for other tools to pause on; empty
    /// for none.
    public var busyMarker: String = ""
    /// The folder of the recompiled title (arm64); empty for none. Only checked, not run yet.
    public var arm64Folder: String = ""

    public init() {}

    /// Missing keys keep their defaults, so older or partial settings still load.
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        gameFolder = try c.decodeIfPresent(String.self, forKey: .gameFolder)
        repositoryFolder = try c.decodeIfPresent(String.self, forKey: .repositoryFolder)
        preset = (try? c.decodeIfPresent(Preset.self, forKey: .preset)) ?? .normal
        overrides = (try? c.decodeIfPresent(Overrides.self, forKey: .overrides)) ?? Overrides()
        lockFile = try c.decodeIfPresent(String.self, forKey: .lockFile) ?? ""
        busyMarker = try c.decodeIfPresent(String.self, forKey: .busyMarker) ?? ""
        arm64Folder = try c.decodeIfPresent(String.self, forKey: .arm64Folder) ?? ""
    }

    public static let defaultsKey = "VIctoryLauncher.settings.v1"

    public static func load(from defaults: UserDefaults = .standard) -> LauncherSettings {
        guard let data = defaults.data(forKey: defaultsKey),
              let settings = try? JSONDecoder().decode(LauncherSettings.self, from: data)
        else { return LauncherSettings() }
        return settings
    }

    public func save(to defaults: UserDefaults = .standard) {
        if let data = try? JSONEncoder().encode(self) {
            defaults.set(data, forKey: Self.defaultsKey)
        }
    }
}
