import LauncherArt
import LauncherCore
import SwiftUI

struct ContentView: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        ZStack {
            Backdrop(paused: model.run.phase.isActive || model.task?.running == true, dimmed: model.page != .play)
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

// MARK: - Navigation rail

private struct NavRail: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        VStack(spacing: 4) {
            LogoTile(size: 44)
                .padding(.top, 46)
                .padding(.bottom, 22)
            ForEach(AppModel.Page.allCases) { page in
                RailItem(page: page, selected: model.page == page, badge: badge(for: page))
            }
            Spacer()
        }
        .frame(width: 88)
        .background(Theme.hex(0x0B0714))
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
            VStack(spacing: 6) {
                Glyph(symbol: page.symbol, box: 19)
                    .foregroundStyle(selected ? Theme.text : Theme.muted)
                    .overlay(alignment: .topTrailing) {
                        if let badge { Circle().fill(badge).frame(width: 7, height: 7).offset(x: 5, y: -3) }
                    }
                Text(page.rawValue)
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(selected ? Theme.text : Theme.muted)
            }
            .frame(width: 72, height: 58)
            .background(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(selected ? AnyShapeStyle(Theme.accent.opacity(0.85)) : AnyShapeStyle(Color.clear))
            )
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
        VStack(alignment: .leading, spacing: 0) {
            Hero(compact: model.consoleExpanded)
            Spacer(minLength: 20)
            GameRow().padding(.bottom, 14)
            PresetPicker().padding(.bottom, 14)
            Console()
        }
        .padding(.horizontal, 40)
        .padding(.top, 52)
        .padding(.bottom, 20)
    }
}

private struct Hero: View {
    /// The console is open: less room for the scene.
    var compact: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline, spacing: compact ? 0 : 1) {
                Text("VI").foregroundStyle(Theme.logo)
                Text("ctory").foregroundStyle(.white)
            }
            .font(.system(size: compact ? 60 : 84, weight: .black))
            .tracking(compact ? -1 : -1.5)
            .fixedSize()
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("VIctory")
            Text("Native macOS port for Apple Silicon")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(Color.white.opacity(0.82))
                .padding(.leading, 4)
        }
    }
}

private struct GameRow: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        HStack(spacing: 14) {
            SymbolBadge(symbol: model.gameFolder == nil ? "folder.badge.plus" : "internaldrive.fill", size: 40)
            if let folder = model.gameFolder {
                VStack(alignment: .leading, spacing: 2) {
                    Text(folder.lastPathComponent).font(.system(size: 14, weight: .bold)).lineLimit(1).truncationMode(.middle)
                    Text(folder.deletingLastPathComponent().path)
                        .font(.system(size: 11.5)).foregroundStyle(Theme.muted).lineLimit(1).truncationMode(.middle)
                }
                .help(folder.path)
                Spacer(minLength: 12)
                HStack(spacing: 6) {
                    if let version = model.gameVersion {
                        Chip(text: "v\(version)", color: Theme.green, icon: "checkmark")
                    } else {
                        Chip(text: "Version unknown", color: Theme.amber)
                    }
                    Chip(text: "Series S mode")
                    Chip(text: model.engine.label, color: model.engine == .arm64 ? Theme.green : Theme.amber)
                }
                .fixedSize()
                Button("Change") { model.chooseGameFolder() }
                    .buttonStyle(GlassButtonStyle(compact: true))
                    .disabled(model.run.phase.isActive)
            } else {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Add your game").font(.system(size: 14, weight: .bold))
                    Text("The folder of your own dump with \(GameFolder.executableName).").font(.system(size: 11.5)).foregroundStyle(Theme.muted)
                }
                Spacer(minLength: 12)
                Button { model.chooseGameFolder() } label: { Text("Choose Folder") }
                    .buttonStyle(GlowButtonStyle(height: 34))
            }
        }
        .padding(14)
        .glass(highlighted: model.gameFolder == nil)
    }
}

private struct PresetPicker: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 12) {
                ForEach(Preset.allCases) { PresetCard(preset: $0) }
            }
            if !model.consoleExpanded || !model.settings.overrides.isEmpty { HStack(spacing: 10) {
                Text(model.preset.summary)
                    .font(.system(size: 12))
                    .foregroundStyle(Color.white.opacity(0.78))
                    .lineLimit(1)
                    .minimumScaleFactor(0.85)
                Spacer(minLength: 0)
                if !model.settings.overrides.isEmpty {
                    Button { model.page = .advanced } label: {
                        Chip(text: "Overrides on", color: Theme.amber, icon: "slider.horizontal.3")
                    }
                    .buttonStyle(.plain)
                }
            } }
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

    var body: some View {
        let selected = model.preset == preset
        let reason = preset.unavailableReason(ramGB: model.mac.ramGB)
        Button { model.settings.preset = preset } label: {
            HStack(spacing: 12) {
                SymbolBadge(symbol: reason == nil ? symbol : "lock.fill", color: reason == nil ? nil : Theme.muted, size: 40)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 8) {
                        Text(preset.title).font(.system(size: 15, weight: .bold))
                        if Arm64.confirmed, !Arm64.supports(preset) {
                            Chip(text: "Rosetta only", color: Theme.amber)
                        } else if reason == nil, preset == .normal {
                            Chip(text: "Validated", color: Theme.green)
                        }
                    }
                    Text(reason == nil ? preset.settingsLine : "Needs \(Preset.qualityMinimumRAMGB) GB of memory")
                        .font(.system(size: 11.5))
                        .foregroundStyle(Theme.muted)
                        .lineLimit(1)
                        .minimumScaleFactor(0.8)
                }
                Spacer(minLength: 0)
            }
            .opacity(reason == nil ? 1 : 0.55)
            .padding(14)
            .frame(maxWidth: .infinity, minHeight: 70, alignment: .leading)
            .glass(highlighted: selected)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .allowsHitTesting(reason == nil)
        .accessibilityHint(reason ?? "")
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
                if model.consoleExpanded {
                    Picker("", selection: $model.shownLog) {
                        ForEach(AppModel.LogKind.allCases) { Text($0.rawValue).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .fixedSize()
                    .controlSize(.small)
                }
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
        .frame(height: model.consoleExpanded ? 220 : 44, alignment: .top)
        .glass()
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
