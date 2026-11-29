import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// The launcher's icon: a night-purple tile with a sunset "V" of two slanted bars, drawn with paths on a
/// 1024-unit grid. Our own drawing; nothing from any game.
public enum LauncherIcon {
    private static func color(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
        CGColor(
            srgbRed: CGFloat((hex >> 16) & 0xff) / 255, green: CGFloat((hex >> 8) & 0xff) / 255,
            blue: CGFloat(hex & 0xff) / 255, alpha: alpha
        )
    }

    /// Draws the icon in the square (0, 0, side, side) of `context` (y up).
    public static func draw(in context: CGContext, side: CGFloat) {
        context.saveGState()
        context.scaleBy(x: side / 1024, y: side / 1024)
        let space = CGColorSpace(name: CGColorSpace.sRGB)!

        // The tile, on macOS's icon grid (824 units, corner radius 185), with a soft shadow.
        let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
        let tilePath = CGPath(roundedRect: tile, cornerWidth: 185, cornerHeight: 185, transform: nil)
        context.saveGState()
        context.setShadow(offset: CGSize(width: 0, height: -10), blur: 24, color: color(0x000000, 0.35))
        context.addPath(tilePath)
        context.setFillColor(color(0x1A0F2E))
        context.fillPath()
        context.restoreGState()

        context.saveGState()
        context.addPath(tilePath)
        context.clip()
        let body = CGGradient(colorsSpace: space, colors: [color(0x2E1A4F), color(0x0C0717)] as CFArray, locations: [0, 1])!
        context.drawLinearGradient(body, start: CGPoint(x: 512, y: 924), end: CGPoint(x: 512, y: 100), options: [])
        // A sunset glow behind the letter.
        let glow = CGGradient(colorsSpace: space, colors: [color(0xFF3F8E, 0.32), color(0xFF3F8E, 0)] as CFArray, locations: [0, 1])!
        context.drawRadialGradient(glow, startCenter: CGPoint(x: 512, y: 540), startRadius: 0,
                                   endCenter: CGPoint(x: 512, y: 540), endRadius: 380, options: [])
        context.restoreGState()

        // A thin light edge on the tile.
        context.addPath(CGPath(roundedRect: tile.insetBy(dx: 2, dy: 2), cornerWidth: 183, cornerHeight: 183, transform: nil))
        context.setStrokeColor(color(0xFFFFFF, 0.10))
        context.setLineWidth(4)
        context.strokePath()

        // The "V": two slanted bars meeting on a flat foot.
        let v = CGMutablePath()
        v.addLines(between: [
            CGPoint(x: 292, y: 744), CGPoint(x: 414, y: 744), CGPoint(x: 512, y: 470),
            CGPoint(x: 610, y: 744), CGPoint(x: 732, y: 744), CGPoint(x: 568, y: 292),
            CGPoint(x: 456, y: 292),
        ])
        v.closeSubpath()
        context.saveGState()
        context.setShadow(offset: CGSize(width: 0, height: -8), blur: 18, color: color(0x000000, 0.45))
        context.addPath(v)
        context.setFillColor(color(0xFF3F8E))
        context.fillPath()
        context.restoreGState()
        context.saveGState()
        context.addPath(v)
        context.clip()
        let letter = CGGradient(colorsSpace: space, colors: [color(0xFFC34D), color(0xFF7A3D), color(0xFF3F8E), color(0x9D4EDD)] as CFArray,
                                locations: [0, 0.3, 0.62, 1])!
        context.drawLinearGradient(letter, start: CGPoint(x: 512, y: 744), end: CGPoint(x: 512, y: 292),
                                   options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
        context.restoreGState()

        context.restoreGState()
    }

    /// The icon as a square bitmap of `pixels` a side.
    public static func image(pixels: Int) -> CGImage? {
        guard let context = CGContext(
            data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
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
