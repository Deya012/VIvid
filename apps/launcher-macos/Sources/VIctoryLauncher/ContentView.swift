import LauncherArt
import LauncherCore
import SwiftUI

struct ContentView: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        ZStack {
            Backdrop(paused: model.run.phase.isActive || model.task?.running == true)
            HStack(spacing: 0) {
                NavRail()
                VStack(spacing: 0) {
                    Group {
                        switch model.page {
                        case .play: PlayPage()
                        case .system: SystemPage()
                        case .controls: ControlsPage()
                        case .advanced: AdvancedPage()
                        case .settings: SettingsPage()
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    ActionBar()
                }
            }
        }
        .foregroundStyle(Theme.text)
        .preferredColorScheme(.dark)
        .frame(minWidth: 1000, minHeight: 680)
    }
}

enum AppIcon {
    static let image: Image = LauncherIcon.image(pixels: 256).map { Image(decorative: $0, scale: 2) } ?? Image(systemName: "app")
}

// MARK: - Navigation rail

private struct NavRail: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        VStack(spacing: 6) {
            AppIcon.image
                .resizable()
                .frame(width: 40, height: 40)
                .shadow(color: Theme.glow.opacity(0.4), radius: 12)
                .padding(.top, 44)
                .padding(.bottom, 18)
            ForEach(AppModel.Page.allCases) { page in
                RailItem(page: page, selected: model.page == page, badge: badge(for: page))
            }
            Spacer()
        }
        .frame(width: 84)
        .background(Color.black.opacity(0.28))
        .overlay(alignment: .trailing) { Rectangle().fill(Theme.hairline).frame(width: 1) }
        .ignoresSafeArea()
    }

    private func badge(for page: AppModel.Page) -> Color? {
        guard page == .system else { return nil }
        if model.checks.contains(where: { $0.status == .missing }) { return Theme.red }
        if model.checks.contains(where: { $0.status == .warning }) { return Theme.amber }
        return nil
    }
}

private struct RailItem: View {
    @EnvironmentObject private var model: AppModel
    let page: AppModel.Page
    let selected: Bool
    let badge: Color?

    var body: some View {
        Button { model.page = page } label: {
            VStack(spacing: 5) {
                Image(systemName: page.symbol)
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(selected ? AnyShapeStyle(Theme.accent) : AnyShapeStyle(Theme.muted))
                    .overlay(alignment: .topTrailing) {
                        if let badge {
                            Circle().fill(badge).frame(width: 7, height: 7).offset(x: 5, y: -3)
                        }
                    }
                Text(page.rawValue)
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(selected ? Theme.text : Theme.faint)
            }
            .frame(width: 66, height: 56)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Color.white.opacity(selected ? 0.08 : 0)))
            .overlay(alignment: .leading) {
                if selected {
                    Capsule().fill(Theme.accent).frame(width: 3, height: 24).offset(x: -9)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(page.rawValue)
    }
}

// MARK: - Action bar

private struct ActionBar: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        HStack(spacing: 14) {
            StatusBlock()
            Spacer(minLength: 16)
            Button { model.prewarm() } label: { Label("Warm Up Shaders", systemImage: "flame") }
                .buttonStyle(GlassButtonStyle())
                .disabled(model.taskBlocker != nil)
                .help("Builds victory for this Mac's processor, then translates the shaders earlier runs kept into the cache the game reads. Uses every core: not during a game.")
            Button { model.openLogsFolder() } label: { Label("Logs", systemImage: "folder") }
                .buttonStyle(GlassButtonStyle())
                .disabled(model.repository == nil)
                .help("Show this run's log, or the runs folder")
            if model.run.phase.isActive {
                Button { model.stop() } label: { Label("STOP", systemImage: "stop.fill").frame(minWidth: 120) }
                    .buttonStyle(GlowButtonStyle(danger: true))
                    .disabled(model.run.phase == .stopping)
                    .keyboardShortcut(".", modifiers: .command)
            } else {
                Button { model.play() } label: { Label("PLAY", systemImage: "play.fill").frame(minWidth: 120) }
                    .buttonStyle(GlowButtonStyle())
                    .disabled(!model.canPlay)
                    .keyboardShortcut(.defaultAction)
                    .help(model.playBlockers.joined(separator: "\n"))
            }
        }
        .padding(.horizontal, 28)
        .frame(height: 88)
        .background(Color.black.opacity(0.30))
        .background(.ultraThinMaterial.opacity(0.5))
        .overlay(alignment: .top) { Rectangle().fill(Theme.hairline).frame(height: 1) }
    }
}

private struct StatusBlock: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        let run = model.run
        HStack(spacing: 14) {
            indicator.frame(width: 22, height: 22)
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(.system(size: 15, weight: .bold))
                if run.phase.isActive, run.frame != nil {
                    HStack(spacing: 6) {
                        if let frame = run.frame { Stat(label: "FRAME", value: "\(frame)") }
                        if let fps = run.fps { Stat(label: "FPS", value: String(format: "%.1f", fps)) }
                        if let mb = run.metalMB { Stat(label: "METAL", value: String(format: "%.1f GB", Double(mb) / 1024)) }
                        if run.outOfMemory { Chip(text: "GPU out of memory", color: Theme.red, icon: "exclamationmark.triangle.fill") }
                    }
                } else {
                    Text(detail)
                        .font(.system(size: 11.5))
                        .foregroundStyle(detailIsProblem ? Theme.amber : Theme.muted)
                        .lineLimit(1)
                        .onTapGesture { if blockedByChecks { model.page = .system } }
                }
            }
        }
    }

    @ViewBuilder private var indicator: some View {
        switch model.run.phase {
        case .waitingForLock, .loading, .stopping:
            ProgressView().controlSize(.small)
        case .inWorld:
            Circle().fill(Theme.green).frame(width: 12, height: 12).shadow(color: Theme.green, radius: 6)
        case .finished(let code) where ![0, 130, 143].contains(code):
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Theme.red)
        default:
            Circle()
                .fill(model.canPlay ? AnyShapeStyle(Theme.accent) : AnyShapeStyle(Color.white.opacity(0.25)))
                .frame(width: 12, height: 12)
                .shadow(color: model.canPlay ? Theme.glow.opacity(0.8) : .clear, radius: 6)
        }
    }

    private var detailIsProblem: Bool { !model.run.phase.isActive && !model.playBlockers.isEmpty }

    private var blockedByChecks: Bool { model.checks.contains { $0.blocksPlay } }

    private var title: String {
        guard model.run.phase == .idle else { return model.run.phase.label }
        return model.canPlay ? "Ready to play" : "Not ready yet"
    }

    private var detail: String {
        switch model.run.phase {
        case .waitingForLock:
            return "Another run holds \((model.settings.lockFile as NSString).lastPathComponent). Starts when it ends."
        case .loading, .inWorld, .stopping:
            return "Starting victory…"
        case .finished(let code) where ![0, 130, 143].contains(code):
            return "The console on Play has the last lines of the log."
        case .idle, .finished:
            if let blocker = model.playBlockers.first { return blocker }
            var parts = ["\(model.preset.title) preset", model.preset.settingsLine]
            if !model.settings.overrides.isEmpty { parts.append("overrides on") }
            if !model.settings.lockFile.isEmpty { parts.append("waits for \((model.settings.lockFile as NSString).lastPathComponent)") }
            return parts.joined(separator: " · ")
        }
    }
}

private struct Stat: View {
    let label: String
    let value: String

    var body: some View {
        HStack(spacing: 5) {
            Text(label).font(.system(size: 9, weight: .bold)).tracking(1).foregroundStyle(Theme.faint)
            Text(value).font(.system(size: 11.5, weight: .semibold).monospacedDigit())
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(Capsule().fill(Color.white.opacity(0.07)))
    }
}

// MARK: - Play

struct PlayPage: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 26) {
            HStack(alignment: .center, spacing: 28) {
                Hero()
                Spacer(minLength: 0)
                GameCard().frame(width: 360)
            }
            PresetPicker()
            Console()
        }
        .padding(.horizontal, 36)
        .padding(.top, 44)
        .padding(.bottom, 22)
    }
}

private struct Hero: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("LAUNCHER")
                .font(.system(size: 12, weight: .heavy))
                .tracking(5)
                .foregroundStyle(Theme.accent)
            (Text("VI").foregroundStyle(Theme.logo)
                + Text("ctory").foregroundStyle(LinearGradient(colors: [.white, .white.opacity(0.8)], startPoint: .top, endPoint: .bottom)))
                .font(.system(size: 56, weight: .black))
                .tracking(-1.5)
                .shadow(color: Theme.pink.opacity(0.35), radius: 24, y: 8)
            Text("Native macOS port for Apple Silicon")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(Theme.muted)
        }
    }
}

private struct GameCard: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        Group {
            if let folder = model.gameFolder {
                HStack(spacing: 14) {
                    SymbolBadge(symbol: "externaldrive.fill", size: 44)
                    VStack(alignment: .leading, spacing: 4) {
                        Eyebrow("Game folder")
                        Text(folder.lastPathComponent)
                            .font(.system(size: 14, weight: .bold))
                            .lineLimit(1)
                            .truncationMode(.middle)
                        HStack(spacing: 6) {
                            if let version = model.gameVersion {
                                Chip(text: "v\(version)", color: Theme.pink)
                            } else {
                                Chip(text: "Version unknown", color: Theme.amber)
                            }
                            Chip(text: "Series S mode")
                        }
                    }
                    Spacer(minLength: 0)
                    Button("Change") { model.chooseGameFolder() }
                        .buttonStyle(GlassButtonStyle(compact: true))
                        .disabled(model.run.phase.isActive)
                }
                .help(folder.path)
            } else {
                VStack(alignment: .leading, spacing: 12) {
                    HStack(spacing: 12) {
                        SymbolBadge(symbol: "folder.badge.plus", size: 44)
                        VStack(alignment: .leading, spacing: 3) {
                            Text("Add your game").font(.system(size: 15, weight: .bold))
                            Text("The folder of your own dump with \(GameFolder.executableName).")
                                .font(.system(size: 11.5))
                                .foregroundStyle(Theme.muted)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    Button { model.chooseGameFolder() } label: { Label("Choose Folder", systemImage: "folder") }
                        .buttonStyle(GlowButtonStyle(height: 34))
                }
            }
        }
        .padding(16)
        .glass(highlighted: model.gameFolder == nil)
    }
}

private struct PresetPicker: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                Eyebrow("Preset")
                Spacer()
                if !model.settings.overrides.isEmpty {
                    Button { model.page = .advanced } label: {
                        Chip(text: "Advanced overrides on", color: Theme.amber, icon: "slider.horizontal.3")
                    }
                    .buttonStyle(.plain)
                }
            }
            HStack(spacing: 14) {
                ForEach(Preset.allCases) { PresetCard(preset: $0) }
            }
            Text(model.preset.summary)
                .font(.system(size: 12))
                .foregroundStyle(Theme.muted)
        }
        .disabled(model.run.phase.isActive)
    }
}

private struct PresetCard: View {
    @EnvironmentObject private var model: AppModel
    let preset: Preset

    private var symbol: String {
        switch preset {
        case .performance: "bolt.fill"
        case .normal: "gauge.with.dots.needle.50percent"
        case .quality: "sparkles"
        }
    }

    private var detailLevel: Int {
        switch preset {
        case .performance: 1
        case .normal: 2
        case .quality: 3
        }
    }

    var body: some View {
        let selected = model.preset == preset
        let reason = preset.unavailableReason(ramGB: model.mac.ramGB)
        Button { withAnimation(.easeOut(duration: 0.15)) { model.settings.preset = preset } } label: {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    SymbolBadge(symbol: symbol, color: reason != nil ? Theme.faint : nil, size: 34)
                    Spacer()
                    if reason != nil {
                        Image(systemName: "lock.fill").foregroundStyle(Theme.faint)
                    } else if selected {
                        Image(systemName: "checkmark.circle.fill")
                            .font(.system(size: 17))
                            .foregroundStyle(Theme.accent)
                    }
                }
                VStack(alignment: .leading, spacing: 3) {
                    Text(preset.title).font(.system(size: 17, weight: .bold))
                    Text(preset.settingsLine)
                        .font(.system(size: 11))
                        .foregroundStyle(Theme.muted)
                        .lineLimit(1)
                        .minimumScaleFactor(0.8)
                }
                HStack(spacing: 8) {
                    Text("DETAIL").font(.system(size: 9, weight: .bold)).tracking(1).foregroundStyle(Theme.faint)
                    HStack(spacing: 3) {
                        ForEach(1...3, id: \.self) { i in
                            Capsule()
                                .fill(i <= detailLevel ? AnyShapeStyle(Theme.accent) : AnyShapeStyle(Color.white.opacity(0.12)))
                                .frame(width: 22, height: 4)
                        }
                    }
                    Spacer()
                    if reason != nil {
                        Chip(text: "Needs \(Preset.qualityMinimumRAMGB) GB", color: Theme.amber)
                    } else if preset == .normal {
                        Chip(text: "Validated", color: Theme.green, icon: "checkmark")
                    }
                }
                .frame(height: 20)
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .glass(radius: 16, highlighted: selected)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(reason != nil)
        .opacity(reason != nil ? 0.55 : 1)
        .help(reason ?? preset.summary)
    }
}

private struct Console: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Button { withAnimation(.easeOut(duration: 0.2)) { model.consoleExpanded.toggle() } } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 10, weight: .bold))
                            .rotationEffect(.degrees(model.consoleExpanded ? 90 : 0))
                        Text("Console").font(.system(size: 12.5, weight: .bold))
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                Picker("", selection: $model.shownLog) {
                    ForEach(AppModel.LogKind.allCases) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()
                .controlSize(.small)
                Spacer()
                if let task = model.task { TaskStatus(task: task) }
            }
            .padding(.horizontal, 16)
            .frame(height: 44)
            if model.consoleExpanded {
                Rectangle().fill(Theme.hairline).frame(height: 1)
                LogPanel(
                    buffer: model.shownLog == .game ? model.gameLog : model.taskLog,
                    placeholder: model.shownLog == .game
                        ? "The game's log streams here once you press Play."
                        : "Build and warm-up output streams here."
                )
                .id(model.shownLog)
                .background(Color.black.opacity(0.25))
            }
        }
        .frame(maxHeight: model.consoleExpanded ? .infinity : 44, alignment: .top)
        .glass(radius: 16)
    }
}

private struct TaskStatus: View {
    @EnvironmentObject private var model: AppModel
    let task: AppModel.TaskState

    var body: some View {
        HStack(spacing: 10) {
            if task.running {
                VStack(alignment: .trailing, spacing: 2) {
                    Text(task.kind.title + (task.progress.step.map { " · step \($0) of \(task.progress.stepCount ?? 2)" } ?? ""))
                        .font(.system(size: 11, weight: .semibold))
                    if !task.progress.detail.isEmpty {
                        Text(task.progress.detail).font(.system(size: 10)).foregroundStyle(Theme.muted).lineLimit(1)
                    }
                }
                if let fraction = task.progress.fraction {
                    ProgressView(value: fraction).frame(width: 110).tint(Theme.pink)
                } else {
                    ProgressView().controlSize(.small)
                }
                Button("Cancel") { model.cancelTask() }
                    .buttonStyle(GlassButtonStyle(compact: true))
            } else if task.exitCode == 0 {
                Chip(text: task.kind.title + ": done", color: Theme.green, icon: "checkmark")
            } else {
                Chip(text: task.kind.title + ": failed (exit \(task.exitCode ?? -1))", color: Theme.red, icon: "xmark")
            }
        }
    }
}
