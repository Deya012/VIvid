// Writes the launcher's icon as a macOS .iconset folder; build-app.sh turns it into AppIcon.icns.
// Usage: make-icon <output.iconset>
import Foundation
import LauncherArt

guard CommandLine.arguments.count == 2 else {
    FileHandle.standardError.write(Data("usage: make-icon <output.iconset>\n".utf8))
    exit(2)
}
let folder = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
do {
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    for (name, pixels) in LauncherIcon.iconsetFiles {
        guard let png = LauncherIcon.png(pixels: pixels) else {
            FileHandle.standardError.write(Data("make-icon: could not draw \(name)\n".utf8))
            exit(1)
        }
        try png.write(to: folder.appendingPathComponent(name))
    }
} catch {
    FileHandle.standardError.write(Data("make-icon: \(error.localizedDescription)\n".utf8))
    exit(1)
}
