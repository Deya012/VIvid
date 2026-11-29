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

// MARK: - Backdrop

/// The window's background: a slow aurora over a perspective floor, drawn with paths.
/// It holds still while a game or a build runs, and while the window is in the background.
struct Backdrop: View {
    var paused: Bool
    @Environment(\.controlActiveState) private var activeState

    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 30, paused: paused || activeState == .inactive)) { timeline in
            Canvas { context, size in
                Self.draw(in: &context, size: size, time: timeline.date.timeIntervalSinceReferenceDate)
            }
        }
        .ignoresSafeArea()
    }

    static func draw(in context: inout GraphicsContext, size: CGSize, time: TimeInterval) {
        let rect = CGRect(origin: .zero, size: size)
        let w = size.width, h = size.height
        context.fill(Path(rect), with: .linearGradient(
            Gradient(colors: [Theme.night, Theme.ink]), startPoint: .zero, endPoint: CGPoint(x: 0, y: h)))

        // Aurora: three soft lights drifting slowly.
        let t = time * 0.045
        let lights: [(Color, CGPoint, CGFloat)] = [
            (Theme.pink.opacity(0.22), CGPoint(x: w * (0.30 + 0.10 * sin(t)), y: h * (0.18 + 0.06 * cos(t * 1.3))), w * 0.55),
            (Theme.violet.opacity(0.24), CGPoint(x: w * (0.74 + 0.08 * cos(t * 0.8)), y: h * (0.12 + 0.05 * sin(t * 1.1))), w * 0.50),
            (Theme.orange.opacity(0.16), CGPoint(x: w * (0.52 + 0.12 * sin(t * 0.6 + 2)), y: h * 0.52), w * 0.42),
        ]
        for (color, center, radius) in lights {
            context.fill(Path(rect), with: .radialGradient(
                Gradient(colors: [color, color.opacity(0)]), center: center, startRadius: 0, endRadius: radius))
        }

        // A perspective floor under a glowing horizon.
        let horizon = h * 0.62
        let vanishing = CGPoint(x: w * 0.5, y: horizon)
        var floor = context
        floor.clip(to: Path(CGRect(x: 0, y: horizon, width: w, height: h - horizon)))
        let rows = 14
        let phase = (time * 0.06).truncatingRemainder(dividingBy: 1)
        for i in 0..<rows {
            let depth = (Double(i) + phase) / Double(rows)
            let y = horizon + (h - horizon) * depth * depth
            var line = Path()
            line.move(to: CGPoint(x: 0, y: y))
            line.addLine(to: CGPoint(x: w, y: y))
            floor.stroke(line, with: .color(Theme.pink.opacity(0.03 + 0.11 * depth)), lineWidth: 1)
        }
        for i in -12...12 {
            var line = Path()
            line.move(to: vanishing)
            line.addLine(to: CGPoint(x: w * 0.5 + CGFloat(i) * w * 0.16, y: h))
            floor.stroke(line, with: .linearGradient(
                Gradient(colors: [Theme.violet.opacity(0), Theme.magenta.opacity(0.14)]),
                startPoint: vanishing, endPoint: CGPoint(x: vanishing.x, y: h)), lineWidth: 1)
        }
        context.fill(Path(CGRect(x: 0, y: horizon - 40, width: w, height: 80)), with: .linearGradient(
            Gradient(colors: [Theme.orange.opacity(0), Theme.pink.opacity(0.14), Theme.violet.opacity(0)]),
            startPoint: CGPoint(x: 0, y: horizon - 40), endPoint: CGPoint(x: 0, y: horizon + 40)))
        var horizonLine = Path()
        horizonLine.move(to: CGPoint(x: 0, y: horizon))
        horizonLine.addLine(to: CGPoint(x: w, y: horizon))
        context.stroke(horizonLine, with: .linearGradient(
            Gradient(colors: [Theme.orange.opacity(0), Theme.orange.opacity(0.5), Theme.pink.opacity(0.55), Theme.violet.opacity(0.5), Theme.violet.opacity(0)]),
            startPoint: CGPoint(x: 0, y: horizon), endPoint: CGPoint(x: w, y: horizon)), lineWidth: 1)

        // Vignette.
        context.fill(Path(rect), with: .radialGradient(
            Gradient(colors: [.clear, Theme.ink.opacity(0.65)]), center: CGPoint(x: w / 2, y: h * 0.45),
            startRadius: min(w, h) * 0.35, endRadius: max(w, h) * 0.85))
    }
}

// MARK: - Surfaces

struct GlassModifier: ViewModifier {
    var radius: CGFloat = 18
    var highlighted = false

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
        content
            .background(shape.fill(.ultraThinMaterial).opacity(0.55))
            .background(shape.fill(Color.white.opacity(highlighted ? 0.07 : 0.035)))
            .overlay(shape.strokeBorder(
                highlighted
                    ? AnyShapeStyle(Theme.accent)
                    : AnyShapeStyle(LinearGradient(colors: [Color.white.opacity(0.16), Color.white.opacity(0.04)],
                                                   startPoint: .top, endPoint: .bottom)),
                lineWidth: highlighted ? 1.5 : 1))
            .clipShape(shape)
            .shadow(color: highlighted ? Theme.glow.opacity(0.28) : .black.opacity(0.25), radius: highlighted ? 18 : 10, y: 6)
    }
}

extension View {
    func glass(radius: CGFloat = 18, highlighted: Bool = false) -> some View {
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

/// A round badge with a symbol, lit with the accent or a status colour.
struct SymbolBadge: View {
    let symbol: String
    var color: Color?
    var size: CGFloat = 36

    var body: some View {
        ZStack {
            Circle().fill(color.map { AnyShapeStyle($0.opacity(0.16)) } ?? AnyShapeStyle(Theme.accent.opacity(0.18)))
            Circle().strokeBorder(color.map { AnyShapeStyle($0.opacity(0.35)) } ?? AnyShapeStyle(Theme.accent.opacity(0.5)), lineWidth: 1)
            Image(systemName: symbol)
                .font(.system(size: size * 0.42, weight: .semibold))
                .foregroundStyle(color.map { AnyShapeStyle($0) } ?? AnyShapeStyle(Theme.accent))
        }
        .frame(width: size, height: size)
    }
}
