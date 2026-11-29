import Foundation

/// The game folder: the one that holds `game_scarlett_master.exe`.
public enum GameFolder {
    public static let executableName = "game_scarlett_master.exe"

    /// The game's executable in `folder` (any letter case, as run-native.sh's `-iname`), or nil.
    public static func executable(in folder: URL) -> URL? {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        return names.first { $0.lowercased() == executableName }.map { folder.appendingPathComponent($0) }
    }

    /// The folder to remember for what the user picked: the folder itself, or the folder of a
    /// picked executable. Nil if there is no game there.
    public static func resolve(picked: URL) -> URL? {
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: picked.path, isDirectory: &isDirectory) else { return nil }
        let folder = isDirectory.boolValue ? picked : picked.deletingLastPathComponent()
        return executable(in: folder) == nil ? nil : folder.standardizedFileURL
    }

    /// The game's version from its `MicrosoftGame.config` (`<Identity ... Version="1.0.2.1"/>`),
    /// or nil if there is none or it says no version.
    public static func version(in folder: URL) -> String? {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        guard let name = names.first(where: { $0.lowercased() == "microsoftgame.config" }),
              let data = FileManager.default.contents(atPath: folder.appendingPathComponent(name).path),
              data.count < 1 << 20,
              let text = String(data: data, encoding: .utf8) ?? String(data: data, encoding: .utf16)
        else { return nil }
        return version(fromConfig: text)
    }

    /// The `Version` attribute of the first `<Identity>` element. Pure, for testing.
    public static func version(fromConfig text: String) -> String? {
        guard let identity = text.range(of: #"<Identity\b[^>]*>"#, options: .regularExpression) else { return nil }
        let element = String(text[identity])
        guard let attribute = element.range(of: #"\bVersion\s*=\s*"[^"]*""#, options: .regularExpression) else { return nil }
        let value = element[attribute].split(separator: "\"", omittingEmptySubsequences: false)
        return value.count >= 2 && !value[1].isEmpty ? String(value[1]) : nil
    }
}

/// The checkout of the port the launcher drives: the folder with `tools/macos/run-native.sh`.
public enum PortRepository {
    public static let runScript = "tools/macos/run-native.sh"
    public static let binaryScript = "tools/macos/native-binary.sh"
    public static let setupScript = "tools/macos/native-setup.sh"

    public static func isRepository(_ url: URL) -> Bool {
        let fm = FileManager.default
        return fm.isExecutableFile(atPath: url.appendingPathComponent(runScript).path)
            && fm.fileExists(atPath: url.appendingPathComponent(binaryScript).path)
    }

    /// The nearest folder at or above `start` that is a checkout of the port.
    public static func find(from start: URL) -> URL? {
        var url = start.standardizedFileURL
        while true {
            if isRepository(url) { return url }
            let parent = url.deletingLastPathComponent()
            if parent.path == url.path { return nil }
            url = parent
        }
    }

    /// Where the launcher finds the port: the folder chosen in its settings, the one
    /// build-app.sh wrote into the app (`VictoryRepositoryPath`), or a folder above the app.
    public static func locate(saved: String?, bundled: String?, bundleURL: URL) -> URL? {
        for path in [saved, bundled].compactMap({ $0 }) where !path.isEmpty {
            let url = URL(fileURLWithPath: path)
            if isRepository(url) { return url.standardizedFileURL }
        }
        return find(from: bundleURL)
    }
}
