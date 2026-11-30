import LauncherArt
import SwiftUI

/// Colours, surfaces and controls of the launcher's dark theme.
enum Theme {
    static func hex(_ value: UInt32, _ alpha: Double = 1) -> Color {
        Color(.sRGB, red: Double((value >> 16) & 0xff) / 255, green: Double((value >> 8) & 0xff) / 255,
              blue: Double(value & 0xff) / 255, opacity: alpha)
    }

    // A Vice City sunset: amber, orange, hot pink and violet over a purple night.
    static let ink = hex(0x07040D)
    static let night = hex(0x160A28)
    static let sun = hex(0xFFC34D)
    static let orange = hex(0xFF7A3D)
    static let pink = hex(0xFF3F8E)
    static let magenta = hex(0xE0218A)
    static let violet = hex(0x9D4EDD)
    static let purple = hex(0x5B21B6)
    static let glow = pink
    static let green = hex(0x34D399)
    static let amber = hex(0xFBBF24)
    static let red = hex(0xF87171)
    static let text = Color.white
    static let muted = Color.white.opacity(0.62)
    static let faint = Color.white.opacity(0.38)
    static let hairline = Color.white.opacity(0.09)

    static let accent = LinearGradient(colors: [orange, pink, violet], startPoint: .topLeading, endPoint: .bottomTrailing)
    static let accentDeep = LinearGradient(colors: [hex(0xFF8A3D), hex(0xEC2F7B), hex(0x8B3CF0)], startPoint: .leading, endPoint: .trailing)
    /// The "VI" of the wordmark: sun to pink to violet, top to bottom.
    static let logo = LinearGradient(colors: [sun, orange, pink, violet], startPoint: .top, endPoint: .bottom)
    static let danger = LinearGradient(colors: [hex(0xF43F5E), hex(0xB91C1C)], startPoint: .leading, endPoint: .trailing)
}

// MARK: - Scene

/// The window's background: a sun setting over the sea, drawn with paths. It holds still while a
/// game or a build runs, and while the window is in the background.
struct Backdrop: View {
    var paused: Bool
    /// Behind a page of text: the scene recedes.
    var dimmed: Bool
    @Environment(\.controlActiveState) private var activeState

    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 20, paused: paused || activeState == .inactive)) { timeline in
            Canvas { context, size in
                Self.draw(in: &context, size: size, time: timeline.date.timeIntervalSinceReferenceDate)
            }
        }
        .overlay(Theme.ink.opacity(dimmed ? 0.975 : 0))
        .ignoresSafeArea()
    }

    static func draw(in context: inout GraphicsContext, size: CGSize, time: TimeInterval) {
        let w = size.width, h = size.height, horizon = (h * 0.47).rounded()
        func vertical(_ rect: CGRect, _ stops: [Gradient.Stop]) {
            context.fill(Path(rect), with: .linearGradient(Gradient(stops: stops),
                startPoint: CGPoint(x: 0, y: rect.minY), endPoint: CGPoint(x: 0, y: rect.maxY)))
        }
        // Sky.
        vertical(CGRect(x: 0, y: 0, width: w, height: horizon), [
            .init(color: Theme.hex(0x140A2B), location: 0), .init(color: Theme.hex(0x3A1466), location: 0.38),
            .init(color: Theme.hex(0x8E2280), location: 0.70), .init(color: Theme.hex(0xE8487A), location: 0.90),
            .init(color: Theme.hex(0xFF8A52), location: 1),
        ])
        // Stars, fixed, in the dark of the sky.
        for k in 0..<60 {
            let x = CGFloat((k * 7919) % 1000) / 1000 * w, y = CGFloat((k * 4733) % 1000) / 1000 * horizon * 0.5
            let a = 0.15 + 0.35 * abs(sin(time * 0.5 + Double(k)))
            context.fill(Path(ellipseIn: CGRect(x: x, y: y, width: 1.5, height: 1.5)), with: .color(.white.opacity(a)))
        }
        // Sun: its lower part cut by bands that widen towards the sea.
        let r = min(h * 0.235, w * 0.17), sun = CGPoint(x: w * 0.745, y: horizon - r * 0.46)
        context.fill(Path(CGRect(x: 0, y: 0, width: w, height: horizon)), with: .radialGradient(
            Gradient(colors: [Theme.hex(0xFF9A5A, 0.55), Theme.hex(0xFF3F8E, 0)]), center: sun, startRadius: r * 0.7, endRadius: r * 2.6))
        var disc = context
        disc.clip(to: Path(CGRect(x: 0, y: 0, width: w, height: horizon)))
        var bands = Path()
        var y = sun.y - r
        bands.addRect(CGRect(x: sun.x - r, y: y, width: 2 * r, height: r * 0.98))
        y += r * 0.98
        for k in 0..<7 {
            let gap = r * (0.018 + 0.012 * CGFloat(k))
            bands.addRect(CGRect(x: sun.x - r, y: y + gap, width: 2 * r, height: r * 0.115))
            y += gap + r * 0.115
        }
        disc.clip(to: bands)
        disc.fill(Path(ellipseIn: CGRect(x: sun.x - r, y: sun.y - r, width: 2 * r, height: 2 * r)), with: .linearGradient(
            Gradient(colors: [Theme.hex(0xFFE08A), Theme.hex(0xFF9A4D), Theme.hex(0xFF4D86)]),
            startPoint: CGPoint(x: sun.x, y: sun.y - r), endPoint: CGPoint(x: sun.x, y: sun.y + r * 0.6)))
        // Sea, and the sun's path on it.
        vertical(CGRect(x: 0, y: horizon, width: w, height: h - horizon), [
            .init(color: Theme.hex(0x7A2272), location: 0), .init(color: Theme.hex(0x2A1150), location: 0.32),
            .init(color: Theme.ink, location: 0.85), .init(color: Theme.ink, location: 1),
        ])
        for k in 0..<26 {
            let d = CGFloat(k) / 26, yy = horizon + 4 + (h - horizon) * 0.34 * d * d
            let half = r * (0.92 - 0.35 * d) * (0.55 + 0.45 * abs(sin(time * 0.6 + Double(k) * 1.7)))
            let shift = CGFloat(sin(time * 0.35 + Double(k) * 2.3)) * 14 * d
            context.fill(Path(roundedRect: CGRect(x: sun.x - half + shift, y: yy, width: 2 * half, height: 1.5 + 3 * d), cornerRadius: 2),
                         with: .color(Theme.hex(0xFF8A6A, 0.50 * (1 - d))))
        }
        context.fill(Path(CGRect(x: 0, y: horizon - 1, width: w, height: 1.5)), with: .color(Theme.hex(0xFFC28A, 0.55)))
        // The side the text is on stays dark.
        context.fill(Path(CGRect(x: 0, y: 0, width: w, height: h)), with: .linearGradient(
            Gradient(stops: [.init(color: Theme.ink.opacity(0.78), location: 0), .init(color: Theme.ink.opacity(0.50), location: 0.26),
                             .init(color: Theme.ink.opacity(0), location: 0.50)]),
            startPoint: .zero, endPoint: CGPoint(x: w, y: 0)))
    }
}

// MARK: - Mark

private struct Mark: Shape {
    func path(in rect: CGRect) -> Path { Path(LauncherMark.path(in: rect)) }
}

/// The launcher's tile, drawn to the edge of its frame at any size.
struct LogoTile: View {
    var size: CGFloat

    var body: some View {
        RoundedRectangle(cornerRadius: size * 0.235, style: .continuous)
            .fill(LinearGradient(stops: [
                .init(color: Theme.hex(0x6D28D9), location: 0), .init(color: Theme.hex(0xE0338F), location: 0.45),
                .init(color: Theme.hex(0xFF6B4A), location: 0.78), .init(color: Theme.hex(0xFFB34D), location: 1),
            ], startPoint: .top, endPoint: .bottom))
            .overlay {
                Mark()
                    .fill(.white)
                    .frame(width: size * 0.60, height: size * 0.60 * LauncherMark.aspect)
                    .offset(y: size * 0.024)
            }
            .frame(width: size, height: size)
    }
}

/// A symbol in a square box: every one the same size and centred, whatever its own shape.
struct Glyph: View {
    let symbol: String
    var box: CGFloat

    var body: some View {
        Image(systemName: symbol)
            .resizable()
            .scaledToFit()
            .fontWeight(.semibold)
            .frame(width: box, height: box)
    }
}

// MARK: - Surfaces

/// A solid panel: readable over the scene, no glow. The selected one is outlined.
struct GlassModifier: ViewModifier {
    var radius: CGFloat = 14
    var highlighted = false

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
        content
            .background(shape.fill(Theme.hex(highlighted ? 0x2A1640 : 0x150D24, highlighted ? 0.94 : 0.88)))
            .overlay(shape.strokeBorder(highlighted ? AnyShapeStyle(Theme.accent) : AnyShapeStyle(Color.white.opacity(0.09)),
                                        lineWidth: highlighted ? 2 : 1))
            .clipShape(shape)
    }
}

extension View {
    func glass(radius: CGFloat = 14, highlighted: Bool = false) -> some View {
        modifier(GlassModifier(radius: radius, highlighted: highlighted))
    }
}

// MARK: - Buttons

/// The big call to action: a lit capsule.
struct GlowButtonStyle: ButtonStyle {
    var danger = false
    var height: CGFloat = 54
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: height > 44 ? 16 : 13, weight: .bold))
            .tracking(height > 44 ? 1.6 : 0.4)
            .foregroundStyle(.white)
            .padding(.horizontal, height > 44 ? 34 : 18)
            .frame(height: height)
            .background(Capsule().fill(danger ? Theme.danger : Theme.accentDeep))
            .overlay(Capsule().strokeBorder(Color.white.opacity(0.28), lineWidth: 1))
            .overlay(Capsule().fill(Color.white.opacity(configuration.isPressed ? 0.10 : 0)))
            .shadow(color: (danger ? Theme.red : Theme.glow).opacity(enabled ? 0.5 : 0), radius: 20, y: 6)
            .saturation(enabled ? 1 : 0)
            .opacity(enabled ? 1 : 0.45)
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
            .contentShape(Capsule())
    }
}

/// A quiet glass capsule for secondary actions.
struct GlassButtonStyle: ButtonStyle {
    var compact = false
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: compact ? 11 : 12.5, weight: .semibold))
            .foregroundStyle(Theme.text.opacity(enabled ? 0.92 : 0.35))
            .padding(.horizontal, compact ? 10 : 14)
            .frame(height: compact ? 26 : 34)
            .background(Capsule().fill(Color.white.opacity(configuration.isPressed ? 0.16 : 0.08)))
            .overlay(Capsule().strokeBorder(Color.white.opacity(0.14), lineWidth: 1))
            .contentShape(Capsule())
    }
}

// MARK: - Small pieces

struct Chip: View {
    let text: String
    var color: Color = Theme.muted
    var icon: String?

    var body: some View {
        HStack(spacing: 4) {
            if let icon { Image(systemName: icon).font(.system(size: 9, weight: .bold)) }
            Text(text)
        }
        .font(.system(size: 10.5, weight: .semibold))
        .foregroundStyle(color)
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(Capsule().fill(color.opacity(0.14)))
        .overlay(Capsule().strokeBorder(color.opacity(0.25), lineWidth: 0.5))
    }
}

struct Eyebrow: View {
    let text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text.uppercased())
            .font(.system(size: 10.5, weight: .bold))
            .tracking(1.8)
            .foregroundStyle(Theme.faint)
    }
}

struct PageHeader: View {
    let title: String
    let subtitle: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title)
                .font(.system(size: 30, weight: .heavy))
                .foregroundStyle(Theme.text)
            Text(subtitle)
                .font(.system(size: 13))
                .foregroundStyle(Theme.muted)
        }
    }
}

/// A symbol on a tinted rounded square.
struct SymbolBadge: View {
    let symbol: String
    var color: Color?
    var size: CGFloat = 36

    var body: some View {
        RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
            .fill(color.map { AnyShapeStyle($0.opacity(0.16)) } ?? AnyShapeStyle(Theme.accent.opacity(0.22)))
            .overlay {
                Glyph(symbol: symbol, box: size * 0.48)
                    .foregroundStyle(color.map { AnyShapeStyle($0) } ?? AnyShapeStyle(Theme.accent))
            }
            .frame(width: size, height: size)
    }
}
