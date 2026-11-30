import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// The launcher's mark: a solid "V" with softened corners, in a unit-wide box (y down) it fills
/// edge to edge. Shared by the icon and the app, so both are framed alike. Our own drawing.
public enum LauncherMark {
    /// Height over width.
    public static let aspect: CGFloat = 0.86

    private static let points: [CGPoint] = [
        (0, 0), (0.285, 0), (0.5, 0.545), (0.715, 0), (1, 0), (0.645, 0.86), (0.355, 0.86),
    ].map { CGPoint(x: $0.0, y: $0.1) }

    /// The mark in `rect` (y down), scaled to its width.
    public static func path(in rect: CGRect) -> CGPath {
        let p = points.map { CGPoint(x: rect.minX + $0.x * rect.width, y: rect.minY + $0.y * rect.width) }
        let path = CGMutablePath()
        // Starts in the middle of a side, then rounds each corner.
        path.move(to: CGPoint(x: (p[0].x + p[1].x) / 2, y: p[0].y))
        for k in 1...p.count {
            path.addArc(tangent1End: p[k % p.count], tangent2End: p[(k + 1) % p.count], radius: rect.width * 0.035)
        }
        path.closeSubpath()
        return path
    }
}

/// The app's icon: a sunset tile with the mark in white, drawn with paths on a 1024-unit grid.
public enum LauncherIcon {
    private static func color(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
        CGColor(srgbRed: CGFloat((hex >> 16) & 0xff) / 255, green: CGFloat((hex >> 8) & 0xff) / 255,
                blue: CGFloat(hex & 0xff) / 255, alpha: alpha)
    }

    /// Draws the icon in the square (0, 0, side, side) of `context` (y up), on macOS's grid: an
    /// 824-unit tile in 1024.
    public static func draw(in context: CGContext, side: CGFloat) {
        let space = CGColorSpace(name: CGColorSpace.sRGB)!
        context.saveGState()
        // y down, as the mark is.
        context.translateBy(x: 0, y: side)
        context.scaleBy(x: side / 1024, y: -side / 1024)
        let rect = CGRect(x: 100, y: 100, width: 824, height: 824), shape = CGPath(roundedRect: rect, cornerWidth: 186, cornerHeight: 186, transform: nil)

        // One layer, so the shadow follows the finished tile and leaves no fringe around it.
        context.saveGState()
        context.setShadow(offset: CGSize(width: 0, height: -10 * side / 1024), blur: 24 * side / 1024, color: color(0x000000, 0.35))
        context.beginTransparencyLayer(auxiliaryInfo: nil)
        context.addPath(shape)
        context.clip()
        let sky = CGGradient(colorsSpace: space, colors: [color(0x6D28D9), color(0xE0338F), color(0xFF6B4A), color(0xFFB34D)] as CFArray,
                             locations: [0, 0.45, 0.78, 1])!
        context.drawLinearGradient(sky, start: CGPoint(x: 420, y: 100), end: CGPoint(x: 604, y: 924),
                                   options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
        let light = CGGradient(colorsSpace: space, colors: [color(0xFFFFFF, 0.22), color(0xFFFFFF, 0)] as CFArray, locations: [0, 1])!
        context.drawRadialGradient(light, startCenter: CGPoint(x: 330, y: 150), startRadius: 0,
                                   endCenter: CGPoint(x: 330, y: 150), endRadius: 560, options: [])
        context.endTransparencyLayer()
        context.restoreGState()

        let width: CGFloat = 500, height = width * LauncherMark.aspect
        // Its weight sits high: centred by eye, a little under the box's centre.
        let box = CGRect(x: 512 - width / 2, y: 512 - height / 2 + 20, width: width, height: height)
        context.setShadow(offset: CGSize(width: 0, height: -6 * side / 1024), blur: 26 * side / 1024, color: color(0x4A0D5E, 0.40))
        context.addPath(LauncherMark.path(in: box))
        context.setFillColor(color(0xFFFFFF))
        context.fillPath()
        context.restoreGState()
    }

    /// The icon as a square bitmap of `pixels` a side.
    public static func image(pixels: Int) -> CGImage? {
        guard let context = CGContext(
            data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        context.interpolationQuality = .high
        draw(in: context, side: CGFloat(pixels))
        return context.makeImage()
    }

    public static func png(pixels: Int) -> Data? {
        guard let image = image(pixels: pixels) else { return nil }
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(destination, image, nil)
        return CGImageDestinationFinalize(destination) ? data as Data : nil
    }

    /// The files of a macOS `.iconset` folder (for `iconutil -c icns`): name and side in pixels.
    public static let iconsetFiles: [(String, Int)] = [16, 32, 128, 256, 512].flatMap { side in
        [("icon_\(side)x\(side).png", side), ("icon_\(side)x\(side)@2x.png", side * 2)]
    }
}
