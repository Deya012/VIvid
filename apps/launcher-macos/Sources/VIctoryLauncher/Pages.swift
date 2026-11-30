import LauncherCore
import SwiftUI

/// The layout every page but Play shares: a header, then scrolling content.
private struct PageScaffold<Content: View, Accessory: View>: View {
    let title: String
    let subtitle: String
    @ViewBuilder var accessory: Accessory
    @ViewBuilder var content: Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                HStack(alignment: .bottom) {
                    PageHeader(title: title, subtitle: subtitle)
                    Spacer()
                    accessory
                }
                content
            }
            .padding(.horizontal, 40)
            .padding(.top, 52)
            .padding(.bottom, 28)
            .frame(maxWidth: 1040, alignment: .leading)
        }
        .scrollIndicators(.never)
    }
}

// MARK: - System

struct SystemPage: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        PageScaffold(title: "System", subtitle: "What the port needs on this Mac.") {
            Button { model.refreshChecks() } label: { Label("Check Again", systemImage: "arrow.clockwise") }
                .buttonStyle(GlassButtonStyle())
        } content: {
            Summary()
            LazyVGrid(columns: [GridItem(.flexible(), spacing: 14), GridItem(.flexible(), spacing: 14)], spacing: 14) {
                ForEach(model.checks) { CheckCard(check: $0) }
            }
        }
    }

    private struct Summary: View {
        @EnvironmentObject private var model: AppModel

        var body: some View {
            let pending = model.checks.contains { $0.status == .checking }
            let problems = model.checks.filter { $0.status == .missing || $0.status == .warning }
            HStack(spacing: 14) {
                if pending {
                    ProgressView().controlSize(.small)
                    Text("Checking…").font(.system(size: 14, weight: .semibold))
                } else if problems.isEmpty {
                    SymbolBadge(symbol: "checkmark", color: Theme.green, size: 32)
                    Text("Ready to play").font(.system(size: 15, weight: .bold))
                } else {
                    SymbolBadge(symbol: "exclamationmark", color: Theme.amber, size: 32)
                    Text(problems.count == 1 ? "1 item needs attention" : "\(problems.count) items need attention")
                        .font(.system(size: 15, weight: .bold))
                }
                Spacer()
                Text("\(model.mac.chip) · \(model.mac.ramGB) GB · macOS \(model.mac.macOS)")
                    .font(.system(size: 12))
                    .foregroundStyle(Theme.muted)
            }
            .padding(16)
            .glass()
        }
    }
}

private struct CheckCard: View {
    @EnvironmentObject private var model: AppModel
    let check: Check

    private var symbol: String {
        switch check.id {
        case .mac: "laptopcomputer"
        case .rosetta: "arrow.triangle.2.circlepath"
        case .shaderConverter: "cube.transparent"
        case .rust: "hammer"
        case .victory: "shippingbox"
        }
    }

    private var color: Color? {
        switch check.status {
        case .checking: Theme.faint
        case .ok: nil
        case .warning: Theme.amber
        case .missing: Theme.red
        }
    }

    var body: some View {
        HStack(alignment: .top, spacing: 14) {
            SymbolBadge(symbol: symbol, color: color, size: 40)
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text(check.title).font(.system(size: 14, weight: .bold))
                    Spacer()
                    status
                }
                Text(check.detail)
                    .font(.system(size: 11.5))
                    .foregroundStyle(Theme.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                if !check.fixes.isEmpty {
                    HStack(spacing: 8) {
                        ForEach(Array(check.fixes.enumerated()), id: \.offset) { _, fix in fixButton(fix) }
                    }
                    .padding(.top, 2)
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, minHeight: 96, alignment: .topLeading)
        .glass()
    }

    @ViewBuilder private var status: some View {
        switch check.status {
        case .checking: ProgressView().controlSize(.mini)
        case .ok: Chip(text: "OK", color: Theme.green, icon: "checkmark")
        case .warning: Chip(text: "Warning", color: Theme.amber)
        case .missing: Chip(text: "Missing", color: Theme.red)
        }
    }

    @ViewBuilder private func fixButton(_ fix: Check.Fix) -> some View {
        switch fix {
        case .openURL(let url, let label):
            Button { model.open(url) } label: { Label(label, systemImage: "arrow.up.right") }
                .buttonStyle(GlassButtonStyle(compact: true))
        case .copyCommand(let command, let label):
            Button { model.copy(command) } label: { Label(label, systemImage: "doc.on.doc") }
                .buttonStyle(GlassButtonStyle(compact: true))
                .help(command)
        case .build:
            if check.status == .ok {
                Button { model.build() } label: { Label("Rebuild", systemImage: "hammer") }
                    .buttonStyle(GlassButtonStyle(compact: true))
                    .disabled(model.taskBlocker != nil)
                    .help("Runs tools/macos/native-setup.sh")
            } else {
                Button { model.build() } label: { Label("Build victory", systemImage: "hammer.fill") }
                    .buttonStyle(GlowButtonStyle(height: 26))
                    .disabled(model.taskBlocker != nil)
                    .help("Runs tools/macos/native-setup.sh: the pinned Rust toolchain, then victory in release (a few minutes the first time).")
            }
        case .chooseRepository:
            Button { model.chooseRepository() } label: { Label("Choose Checkout", systemImage: "folder") }
                .buttonStyle(GlassButtonStyle(compact: true))
        }
    }
}

// MARK: - Controls

struct ControlsPage: View {
    var body: some View {
        PageScaffold(title: "Controls", subtitle: "Click the game window first, then play with the keyboard or a controller.") {
            EmptyView()
        } content: {
            HStack(alignment: .top, spacing: 14) {
                Cluster(title: "Move", top: "W", row: ["A", "S", "D"])
                Cluster(title: "Camera", top: "I", row: ["J", "K", "L"])
                Cluster(title: "D-pad", top: "↑", row: ["←", "↓", "→"])
            }
            HStack(alignment: .top, spacing: 14) {
                VStack(alignment: .leading, spacing: 14) {
                    Eyebrow("Buttons")
                    ButtonRow(keys: ["Return", "Space"], pad: "A", action: "Confirm")
                    ButtonRow(keys: ["Esc"], pad: "B", action: "Back")
                    ButtonRow(keys: ["Tab"], pad: "☰", action: "Menu")
                }
                .padding(20)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .glass()
                VStack(alignment: .leading, spacing: 14) {
                    Eyebrow("Controllers")
                    HStack(spacing: 14) {
                        SymbolBadge(symbol: "gamecontroller.fill", size: 48)
                        Text("Xbox, DualShock 4 and DualSense controllers work too.")
                            .font(.system(size: 13))
                            .foregroundStyle(Theme.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(20)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .glass()
            }
            .fixedSize(horizontal: false, vertical: true)
        }
    }

    private struct Cluster: View {
        let title: String
        let top: String
        let row: [String]

        var body: some View {
            VStack(spacing: 14) {
                Eyebrow(title).frame(maxWidth: .infinity, alignment: .leading)
                VStack(spacing: 6) {
                    KeyCap(text: top)
                    HStack(spacing: 6) { ForEach(row, id: \.self) { KeyCap(text: $0) } }
                }
                .padding(.vertical, 6)
            }
            .padding(20)
            .frame(maxWidth: .infinity)
            .glass()
        }
    }

    private struct ButtonRow: View {
        let keys: [String]
        let pad: String
        let action: String

        var body: some View {
            HStack(spacing: 10) {
                HStack(spacing: 6) {
                    ForEach(Array(keys.enumerated()), id: \.offset) { i, key in
                        if i > 0 { Text("or").font(.system(size: 11)).foregroundStyle(Theme.faint) }
                        KeyCap(text: key)
                    }
                }
                Image(systemName: "arrow.right").font(.system(size: 11, weight: .bold)).foregroundStyle(Theme.faint)
                Text(pad)
                    .font(.system(size: 13, weight: .heavy))
                    .frame(width: 30, height: 30)
                    .background(Circle().fill(Theme.accent.opacity(0.22)))
                    .overlay(Circle().strokeBorder(Theme.accent, lineWidth: 1.2))
                Text(action).font(.system(size: 13, weight: .medium)).foregroundStyle(Theme.muted)
            }
        }
    }
}

struct KeyCap: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.system(size: text.count > 1 && text.unicodeScalars.first!.isASCII ? 12 : 15, weight: .semibold))
            .frame(minWidth: 44)
            .padding(.horizontal, text.count > 1 && text.unicodeScalars.first!.isASCII ? 10 : 0)
            .frame(height: 44)
            .background(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(LinearGradient(colors: [Color.white.opacity(0.16), Color.white.opacity(0.06)], startPoint: .top, endPoint: .bottom))
            )
            .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Color.white.opacity(0.18), lineWidth: 1))
            .background(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(Color.black.opacity(0.55))
                    .offset(y: 3)
            )
    }
}

// MARK: - Advanced

struct AdvancedPage: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        PageScaffold(title: "Advanced", subtitle: "Override the \(model.preset.title) preset. Changes apply on the next launch.") {
            Button { model.settings.overrides = Overrides() } label: { Label("Reset to Preset", systemImage: "arrow.uturn.backward") }
                .buttonStyle(GlassButtonStyle())
                .disabled(model.settings.overrides.isEmpty || model.run.phase.isActive)
        } content: {
            OverridesCard()
            EnvironmentCard()
        }
    }
}

private struct OverridesCard: View {
    @EnvironmentObject private var model: AppModel

    private var presetValues: [String: String?] {
        Dictionary(uniqueKeysWithValues: EnvironmentBuilder.presetValues(model.preset).map { ($0.0, $0.1) })
    }

    private func presetLabel(_ key: String, _ format: (String?) -> String) -> String {
        "Preset (" + format(presetValues[key] ?? nil) + ")"
    }

    static func percent(_ scale: String) -> String {
        guard let value = Double(scale) else { return scale }
        return "\(Int((value * 100).rounded()))%"
    }

    var body: some View {
        let overrides = $model.settings.overrides
        VStack(alignment: .leading, spacing: 16) {
            Eyebrow("Overrides")
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 18, verticalSpacing: 14) {
                row("Output resolution", "VICTORY_OUTPUT") {
                    Picker("", selection: overrides.output) {
                        Text(presetLabel("VICTORY_OUTPUT") { $0 ?? "1920x1080" }).tag(Setting<String>.preset)
                        Divider()
                        Text("1280x720").tag(Setting<String>.value("1280x720"))
                        Text("1664x936").tag(Setting<String>.value("1664x936"))
                        Text("1920x1080 (title default)").tag(Setting<String>.unset)
                        Text("2560x1440 (untested)").tag(Setting<String>.value("2560x1440"))
                        Text("3840x2160 (untested)").tag(Setting<String>.value("3840x2160"))
                    }
                }
                row("Texture size cap", "VICTORY_TEXTURE_MAX_SIDE") {
                    Picker("", selection: overrides.textureMaxSide) {
                        Text(presetLabel("VICTORY_TEXTURE_MAX_SIDE") { $0 ?? "none" }).tag(Setting<Int>.preset)
                        Divider()
                        ForEach(EnvironmentBuilder.textureSides, id: \.self) { Text("\($0)").tag(Setting<Int>.value($0)) }
                        Text("No cap").tag(Setting<Int>.unset)
                    }
                }
                row("Render scale", "VICTORY_RENDER_SCALE") {
                    Picker("", selection: overrides.renderScale) {
                        Text(presetLabel("VICTORY_RENDER_SCALE") { $0.map(Self.percent) ?? "title default" }).tag(Setting<Double>.preset)
                        Divider()
                        ForEach([0.5, 0.6, 0.75, 0.9, 1.0], id: \.self) { scale in
                            Text(Self.percent(EnvironmentBuilder.formatScale(scale))).tag(Setting<Double>.value(scale))
                        }
                        Text("Title default (2/3)").tag(Setting<Double>.unset)
                    }
                }
                row("Ambient light", "VICTORY_AMBIENT") {
                    Picker("", selection: overrides.ambient) {
                        Text("Off (preset)").tag(Setting<Double>.preset)
                        Divider()
                        Text("0.15").tag(Setting<Double>.value(0.15))
                        Text("0.3").tag(Setting<Double>.value(0.3))
                        Text("0.5").tag(Setting<Double>.value(0.5))
                        Text("Host default").tag(Setting<Double>.unset)
                    }
                }
                row("Load watchdog hold", "VICTORY_HOLD_BYTE") {
                    Picker("", selection: overrides.holdByte) {
                        Text("Automatic (v\(EnvironmentBuilder.holdByteGameVersion) only)").tag(Setting<Bool>.preset)
                        Divider()
                        Text("Always").tag(Setting<Bool>.value(true))
                        Text("Never").tag(Setting<Bool>.value(false))
                    }
                }
                row("Full scenery", "VICTORY_POOL_WINDOWS_LOOK=1") {
                    HStack(spacing: 10) {
                        Toggle("", isOn: overrides.fullScenery)
                            .labelsHidden()
                            .toggleStyle(.switch)
                            .controlSize(.small)
                            .tint(Theme.pink)
                        Text("Experimental")
                            .font(.system(size: 11))
                            .foregroundStyle(Theme.muted)
                            .fixedSize()
                        Spacer(minLength: 0)
                    }
                }
            }
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .glass()
        .disabled(model.run.phase.isActive)
    }

    private func row<P: View>(_ title: String, _ variable: String, @ViewBuilder picker: () -> P) -> some View {
        GridRow {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.system(size: 13, weight: .semibold))
                Text(variable).font(.system(size: 10, design: .monospaced)).foregroundStyle(Theme.faint)
            }
            .gridColumnAlignment(.leading)
            picker()
                .labelsHidden()
                .frame(width: 260)
        }
    }
}

private struct EnvironmentCard: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        let env = model.environment
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 14) {
                Eyebrow("Environment")
                Legend(color: Theme.faint, text: "base")
                Legend(color: Theme.pink, text: "preset")
                Legend(color: Theme.amber, text: "override")
                if model.engine == .arm64 { Legend(color: Theme.green, text: "engine") }
                Spacer()
                Button { model.playCommand.map(model.copy) } label: { Label("Copy Command", systemImage: "terminal") }
                    .buttonStyle(GlassButtonStyle(compact: true))
                    .disabled(model.playCommand == nil)
                    .help("The same run as a Terminal command")
            }
            VStack(alignment: .leading, spacing: 5) {
                ForEach(env.entries) { entry in
                    HStack(spacing: 10) {
                        Circle().fill(Self.color(entry.source)).frame(width: 6, height: 6)
                        Text(entry.key).foregroundStyle(Theme.muted)
                        Text(entry.value).foregroundStyle(Theme.text)
                    }
                }
            }
            .font(.system(size: 11.5, design: .monospaced))
            .textSelection(.enabled)
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Color.black.opacity(0.3)))
            ForEach(env.notes, id: \.self) { note in
                Label(note, systemImage: "info.circle").font(.system(size: 11.5)).foregroundStyle(Theme.amber)
            }
        }
        .padding(20)
        .glass()
    }

    static func color(_ source: EnvEntry.Source) -> Color {
        switch source {
        case .base: Theme.faint
        case .preset: Theme.pink
        case .override: Theme.amber
        case .engine: Theme.green
        }
    }

    private struct Legend: View {
        let color: Color
        let text: String

        var body: some View {
            HStack(spacing: 5) {
                Circle().fill(color).frame(width: 6, height: 6)
                Text(text).font(.system(size: 11)).foregroundStyle(Theme.muted)
            }
        }
    }
}

// MARK: - Settings

struct SettingsPage: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        PageScaffold(title: "Settings", subtitle: "Where the port lives and how runs share this Mac.") {
            EmptyView()
        } content: {
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 14) {
                    SymbolBadge(symbol: "folder.fill", size: 40)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Port checkout").font(.system(size: 14, weight: .bold))
                        if let repository = model.repository {
                            Text(repository.path)
                                .font(.system(size: 11.5, design: .monospaced))
                                .foregroundStyle(Theme.muted)
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .textSelection(.enabled)
                        } else {
                            Text("Not found: choose the folder that contains tools/macos/run-native.sh.")
                                .font(.system(size: 11.5))
                                .foregroundStyle(Theme.amber)
                        }
                    }
                    Spacer()
                    Button("Change") { model.chooseRepository() }
                        .buttonStyle(GlassButtonStyle(compact: true))
                        .disabled(model.run.phase.isActive || model.task?.running == true)
                }
            }
            .padding(20)
            .glass()

            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 14) {
                    SymbolBadge(symbol: "lock.fill", size: 40)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Wait for a lock file").font(.system(size: 14, weight: .bold))
                        Text("When set, the game starts only once /usr/bin/lockf -k holds this file, so runs started by other tools on this Mac go one at a time. Leave empty to start at once.")
                            .font(.system(size: 11.5))
                            .foregroundStyle(Theme.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                HStack(spacing: 10) {
                    TextField("No lock file", text: $model.settings.lockFile)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: 12, design: .monospaced))
                    Button("Choose") { model.chooseLockFile() }
                        .buttonStyle(GlassButtonStyle(compact: true))
                    Button("Clear") { model.settings.lockFile = "" }
                        .buttonStyle(GlassButtonStyle(compact: true))
                        .disabled(model.settings.lockFile.isEmpty)
                }
                .padding(.leading, 54)
                .disabled(model.run.phase.isActive)
            }
            .padding(20)
            .glass()

            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 14) {
                    SymbolBadge(symbol: "pause.circle.fill", size: 40)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Mark the Mac busy while playing").font(.system(size: 14, weight: .bold))
                        Text("When set, this file exists while the game runs: created once the lock is held, removed when the game has exited, on Stop too. Build queues that watch it can pause meanwhile. Leave empty for none.")
                            .font(.system(size: 11.5))
                            .foregroundStyle(Theme.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                HStack(spacing: 10) {
                    TextField("No marker", text: $model.settings.busyMarker)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: 12, design: .monospaced))
                    Button("Choose") { model.chooseBusyMarker() }
                        .buttonStyle(GlassButtonStyle(compact: true))
                    Button("Clear") { model.settings.busyMarker = "" }
                        .buttonStyle(GlassButtonStyle(compact: true))
                        .disabled(model.settings.busyMarker.isEmpty)
                }
                .padding(.leading, 54)
                .disabled(model.run.phase.isActive)
            }
            .padding(20)
            .glass()

            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 14) {
                    SymbolBadge(symbol: "cpu", color: Theme.faint, size: 40)
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 8) {
                            Text("arm64, the main path").font(.system(size: 14, weight: .bold))
                            Chip(text: "Not published yet", color: Theme.amber)
                        }
                        Text("Chosen automatically when its library is valid for the current output. Until it is published, runs use Rosetta, which is no longer maintained.")
                            .font(.system(size: 11.5))
                            .foregroundStyle(Theme.muted)
                            .fixedSize(horizontal: false, vertical: true)
                        Text(model.arm64Status)
                            .font(.system(size: 11.5))
                            .foregroundStyle(Theme.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer()
                    Chip(text: "Now: " + model.engine.label, color: model.engine == .arm64 ? Theme.green : Theme.amber)
                }
                HStack(spacing: 10) {
                    TextField("No recompiled title", text: $model.settings.arm64Folder)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: 12, design: .monospaced))
                    Button("Choose") { model.chooseArm64Folder() }
                        .buttonStyle(GlassButtonStyle(compact: true))
                    Button("Clear") { model.settings.arm64Folder = "" }
                        .buttonStyle(GlassButtonStyle(compact: true))
                        .disabled(model.settings.arm64Folder.isEmpty)
                }
                .padding(.leading, 54)
                .disabled(model.run.phase.isActive)
            }
            .padding(20)
            .glass()

            HStack(spacing: 14) {
                LogoTile(size: 40)
                VStack(alignment: .leading, spacing: 4) {
                    Text("VIctory Launcher \(Self.version)").font(.system(size: 14, weight: .bold))
                    Text("Unofficial. Needs your own copy of the game. GPL-3.0-or-later.")
                        .font(.system(size: 11.5))
                        .foregroundStyle(Theme.muted)
                }
            }
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
            .glass()
        }
    }

    static var version: String {
        let info = Bundle.main.infoDictionary ?? [:]
        let short = info["CFBundleShortVersionString"] as? String ?? "dev"
        let commit = info["VictoryCommit"] as? String
        return commit.map { "\(short) (\($0))" } ?? short
    }
}
