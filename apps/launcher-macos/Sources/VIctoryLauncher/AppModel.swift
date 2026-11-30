import AppKit
import LauncherCore
import SwiftUI

/// The launcher's state: settings, checks, the game run and the build or warm-up task.
@MainActor
final class AppModel: ObservableObject {
    @Published var settings: LauncherSettings {
        didSet {
            guard settings != oldValue else { return }
            settings.save()
            if settings.gameFolder != oldValue.gameFolder { readGameVersion() }
            checkArm64()
            if settings.repositoryFolder != oldValue.repositoryFolder {
                locateRepository()
                refreshChecks()
            }
        }
    }

    let mac = MacInfo.current()
    @Published private(set) var repository: URL?
    @Published private(set) var gameVersion: String?
    @Published private(set) var checks: [Check] = Check.Kind.allCases.map(Check.pending)
    @Published private(set) var run = RunLog()
    @Published private(set) var task: TaskState?
    @Published var shownLog: LogKind = .game
    @Published private(set) var arm64Status = "No library chosen."
    @Published private(set) var arm64Valid = false
    private var arm64Generation = 0

    var engine: Engine { Arm64.engine(libraryValid: arm64Valid) }
    /// View state lives here: SwiftUI's @State is a macro whose plugin ships with Xcode only,
    /// and this app builds with the Command Line Tools.
    @Published var page: Page = .play
    @Published var consoleExpanded = false

    enum Page: String, CaseIterable, Identifiable {
        case play = "Play"
        case system = "System"
        case controls = "Controls"
        case advanced = "Advanced"
        case settings = "Settings"
        var id: String { rawValue }
        var symbol: String {
            switch self {
            case .play: "gamecontroller.fill"
            case .system: "checkmark.shield.fill"
            case .controls: "keyboard.fill"
            case .advanced: "slider.horizontal.3"
            case .settings: "gearshape.fill"
            }
        }
    }

    let gameLog = LogBuffer()
    let taskLog = LogBuffer()

    enum LogKind: String, CaseIterable, Identifiable {
        case game = "Game"
        case task = "Build & Warm-up"
        var id: String { rawValue }
    }

    enum TaskKind {
        case build, prewarm
        var title: String { self == .build ? "Building victory" : "Warming up shaders" }
    }

    struct TaskState {
        var kind: TaskKind
        var progress = TaskProgress()
        var exitCode: Int32?
        var running: Bool { exitCode == nil }
    }

    private var runJob: Job?
    /// The run is led by /usr/bin/lockf.
    private var runHoldsLock = false
    /// The busy marker the run's shell creates, or empty.
    private var runBusyMarker = ""
    private var taskJob: Job?
    private var tailer: FileTailer?
    private var tailTimer: Timer?
    private var escalation: [DispatchWorkItem] = []
    private var checkGeneration = 0
    private var onRunEnd: (() -> Void)?

    init() {
        settings = LauncherSettings.load()
        locateRepository()
        readGameVersion()
        refreshChecks()
        // Back from Terminal (a build, an install): check again, quietly.
        activation = NotificationCenter.default.addObserver(
            forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.refreshChecks(quietly: true) }
        }
    }

    private var activation: NSObjectProtocol?

    // MARK: - Derived

    var gameFolder: URL? {
        settings.gameFolder.map { URL(fileURLWithPath: $0) }.flatMap(GameFolder.resolve(picked:))
    }

    var preset: Preset { settings.preset.effective(ramGB: mac.ramGB) }

    /// The run's variables, whatever runs the title's code.
    private var baseEnvironment: LaunchEnvironment {
        EnvironmentBuilder.build(preset: preset, overrides: settings.overrides, gameVersion: gameVersion)
    }

    var environment: LaunchEnvironment {
        let folder = URL(fileURLWithPath: settings.arm64Folder)
        guard engine == .arm64, let manifest = Arm64.manifest(in: folder) else { return baseEnvironment }
        return Arm64.environment(baseEnvironment, folder: folder, manifest: manifest)
    }

    var playCommand: String? {
        guard let repository, let gameFolder else { return nil }
        return Jobs.play(repository: repository, gameFolder: gameFolder, environment: environment,
                         lockFile: settings.lockFile, busyMarker: settings.busyMarker).display
    }

    /// Why Play is unavailable, or empty.
    var playBlockers: [String] {
        var reasons: [String] = []
        if gameFolder == nil { reasons.append("Choose the game folder.") }
        if repository == nil { reasons.append("Choose the port checkout in Settings.") }
        for check in checks where check.blocksPlay && !(engine == .arm64 && (check.id == .rosetta || check.id == .victory)) {
            reasons.append(check.status == .checking ? "Checking \(check.title)…" : "\(check.title) is missing: see System.")
        }
        if task?.running == true { reasons.append("Wait for \(task!.kind.title.lowercased()) to finish.") }
        return reasons
    }

    var canPlay: Bool { playBlockers.isEmpty && !run.phase.isActive }

    // MARK: - Folders

    private func locateRepository() {
        repository = PortRepository.locate(
            saved: settings.repositoryFolder,
            bundled: Bundle.main.object(forInfoDictionaryKey: "VictoryRepositoryPath") as? String,
            bundleURL: Bundle.main.bundleURL
        )
    }

    private func readGameVersion() {
        gameVersion = gameFolder.flatMap(GameFolder.version(in:))
    }

    func chooseGameFolder() {
        let panel = NSOpenPanel()
        panel.title = "Choose the Game Folder"
        panel.message = "Select the folder that contains \(GameFolder.executableName)."
        panel.prompt = "Choose"
        panel.canChooseDirectories = true
        panel.canChooseFiles = true
        panel.allowsMultipleSelection = false
        if let current = gameFolder { panel.directoryURL = current }
        guard panel.runModal() == .OK, let url = panel.url else { return }
        guard let folder = GameFolder.resolve(picked: url) else {
            alert("No game in this folder", "“\(url.lastPathComponent)” does not contain \(GameFolder.executableName).")
            return
        }
        settings.gameFolder = folder.path
    }

    func chooseRepository() {
        let panel = NSOpenPanel()
        panel.title = "Choose the Port Checkout"
        panel.message = "Select the Native-Victory-macOS folder (it contains tools/macos/run-native.sh)."
        panel.prompt = "Choose"
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        if let repository { panel.directoryURL = repository }
        guard panel.runModal() == .OK, let url = panel.url else { return }
        guard let found = PortRepository.find(from: url) else {
            alert("Not a checkout of the port", "“\(url.lastPathComponent)” has no \(PortRepository.runScript).")
            return
        }
        settings.repositoryFolder = found.path
    }

    func chooseArm64Folder() {
        let panel = NSOpenPanel()
        panel.title = "Choose the Recompiled Title's Folder"
        panel.prompt = "Choose"
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        settings.arm64Folder = url.path
    }

    /// Checks the recompiled title in the background (it hashes the game's executable).
    private func checkArm64() {
        arm64Generation += 1
        let generation = arm64Generation
        arm64Valid = false
        guard !settings.arm64Folder.isEmpty, let gameFolder, let repository else {
            arm64Status = "No library chosen."
            return
        }
        arm64Status = "Checking…"
        let folder = URL(fileURLWithPath: settings.arm64Folder), version = gameVersion, environment = baseEnvironment
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let problem = Arm64.problem(folder: folder, gameFolder: gameFolder, gameVersion: version,
                                        repository: repository, environment: environment)
            DispatchQueue.main.async { [weak self] in
                guard let self, generation == self.arm64Generation else { return }
                self.arm64Valid = problem == nil
                self.arm64Status = problem ?? (Arm64.confirmed ? "Library valid: runs use arm64." : "Library valid. Not published yet: runs still use Rosetta.")
            }
        }
    }

    func chooseBusyMarker() {
        let panel = NSSavePanel()
        panel.title = "Choose a Busy Marker"
        panel.message = "This file will exist while the game runs."
        panel.prompt = "Choose"
        panel.nameFieldStringValue = "game-running"
        panel.canCreateDirectories = true
        guard panel.runModal() == .OK, let url = panel.url else { return }
        settings.busyMarker = url.path
    }

    func chooseLockFile() {
        let panel = NSOpenPanel()
        panel.title = "Choose a Lock File"
        panel.message = "The game starts once it holds this file with lockf."
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        settings.lockFile = url.path
    }

    func openLogsFolder() {
        guard let repository else { return }
        if let path = run.logPath {
            let log = path.hasPrefix("/") ? URL(fileURLWithPath: path) : repository.appendingPathComponent(path)
            if FileManager.default.fileExists(atPath: log.path) {
                NSWorkspace.shared.activateFileViewerSelecting([log])
                return
            }
        }
        let runs = repository.appendingPathComponent("runs", isDirectory: true)
        try? FileManager.default.createDirectory(at: runs, withIntermediateDirectories: true)
        NSWorkspace.shared.open(runs)
    }

    func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    func open(_ link: String) {
        if let url = URL(string: link) { NSWorkspace.shared.open(url) }
    }

    private func alert(_ title: String, _ text: String) {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = text
        alert.runModal()
    }

    // MARK: - Checks

    /// Runs every check again; `quietly` keeps the current results on screen until new ones arrive.
    func refreshChecks(quietly: Bool = false) {
        checkArm64()
        checkGeneration += 1
        let generation = checkGeneration
        if !quietly { checks = Check.Kind.allCases.map(Check.pending) }
        let mac = mac, repository = repository
        let probes: [@Sendable () -> Check] = [
            { Checks.mac(mac) },
            { Checks.rosetta() },
            { Checks.shaderConverter() },
            { Checks.rust() },
            { Checks.victory(repository: repository).0 },
        ]
        for probe in probes {
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                let result = probe()
                DispatchQueue.main.async { [weak self] in
                    guard let self, generation == self.checkGeneration,
                          let i = self.checks.firstIndex(where: { $0.id == result.id }) else { return }
                    self.checks[i] = result
                }
            }
        }
    }

    // MARK: - Game run

    func play() {
        guard canPlay, let repository, let gameFolder else { return }
        // The library was valid when last checked: it must still be, or the run would be another's.
        if engine == .arm64, let problem = Arm64.problem(
            folder: URL(fileURLWithPath: settings.arm64Folder), gameFolder: gameFolder, gameVersion: gameVersion,
            repository: repository, environment: baseEnvironment
        ) {
            gameLog.append("arm64: \(problem) Press Play again to run with Rosetta.")
            consoleExpanded = true
            checkArm64()
            return
        }
        let spec = Jobs.play(repository: repository, gameFolder: gameFolder, environment: environment,
                             lockFile: settings.lockFile, busyMarker: settings.busyMarker)
        let job = spec.makeJob()
        job.onLine = { [weak self] line in self?.scriptLine(line) }
        job.onExit = { [weak self] code in self?.runEnded(code) }
        gameLog.clear()
        gameLog.append("$ " + spec.display)
        run.start()
        shownLog = .game
        consoleExpanded = true
        page = .play
        do {
            try job.start()
            runJob = job
            runHoldsLock = spec.holdsLock
            runBusyMarker = settings.busyMarker.trimmingCharacters(in: .whitespaces)
        } catch {
            gameLog.append("Could not start: \(error.localizedDescription)")
            run.finished(127)
        }
    }

    /// Stops the run the way Ctrl-C does in Terminal (run-native.sh's trap stops the game and its
    /// children), then harder if it is still there after 10 and 20 seconds. lockf and the shell
    /// that removes the busy marker are spared: they exit by themselves once the game is gone,
    /// so the lock is freed and the marker removed only then.
    func stop() {
        guard let job = runJob, run.phase.isActive else { return }
        let waiting = run.phase == .waitingForLock
        run.stopping()
        if waiting {
            // Nothing runs yet: end lockf's wait.
            job.terminate()
        }
        var spared: Set<pid_t> = [job.pid]
        if runHoldsLock { spared.formUnion(job.children(of: job.pid)) }
        if !waiting { job.signal(SIGINT, sparing: spared) }
        let marker = runBusyMarker
        let steps: [(TimeInterval, () -> Void)] = [
            (10, { job.signal(SIGTERM, sparing: spared) }),
            (20, { job.signal(SIGKILL, sparing: spared) }),
            // Last resort, should the spared shells hang: the lock is still held, so the marker
            // is ours to remove.
            (30, {
                if !marker.isEmpty { try? FileManager.default.removeItem(atPath: marker) }
                job.kill()
            }),
        ]
        escalation = steps.map { delay, action in
            let item = DispatchWorkItem(block: action)
            DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: item)
            return item
        }
    }

    /// Stops a run before the app quits; `done` runs once it is gone (at once if none).
    func stopForQuit(_ done: @escaping () -> Void) {
        taskJob?.interrupt()
        guard run.phase.isActive else { return done() }
        onRunEnd = done
        stop()
    }

    private func scriptLine(_ line: String) {
        run.feedScript(line)
        gameLog.append(line)
        if tailer == nil, let path = run.logPath, let repository {
            let url = path.hasPrefix("/") ? URL(fileURLWithPath: path) : repository.appendingPathComponent(path)
            tailer = FileTailer(url: url)
            tailTimer = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated { self?.pollGameLog() }
            }
        }
    }

    private func pollGameLog() {
        guard let tailer else { return }
        for line in tailer.poll() {
            run.feedGame(line)
            gameLog.append(line)
        }
    }

    private func runEnded(_ code: Int32) {
        pollGameLog()
        tailTimer?.invalidate()
        tailTimer = nil
        tailer = nil
        escalation.forEach { $0.cancel() }
        escalation = []
        runJob = nil
        run.finished(code)
        onRunEnd?()
        onRunEnd = nil
    }

    // MARK: - Build and warm-up

    func build() { startTask(.build) }
    func prewarm() { startTask(.prewarm) }

    var taskBlocker: String? {
        if repository == nil { return "Choose the port checkout in Settings." }
        if run.phase.isActive { return "Stop the game first." }
        if task?.running == true { return "\(task!.kind.title) is running." }
        return nil
    }

    private func startTask(_ kind: TaskKind) {
        guard taskBlocker == nil, let repository else { return }
        let spec = kind == .build ? Jobs.build(repository: repository) : Jobs.prewarm(repository: repository)
        let job = spec.makeJob()
        job.onLine = { [weak self] line in
            guard let self else { return }
            self.task?.progress.feed(line)
            self.taskLog.append(line)
        }
        job.onExit = { [weak self] code in
            guard let self else { return }
            self.task?.exitCode = code
            self.taskJob = nil
            if kind == .build { self.refreshChecks() }
        }
        taskLog.clear()
        taskLog.append("$ " + spec.display)
        task = TaskState(kind: kind)
        shownLog = .task
        consoleExpanded = true
        page = .play
        do {
            try job.start()
            taskJob = job
        } catch {
            taskLog.append("Could not start: \(error.localizedDescription)")
            task?.exitCode = 127
        }
    }

    func cancelTask() {
        guard let job = taskJob else { return }
        job.interrupt()
        DispatchQueue.main.asyncAfter(deadline: .now() + 5) { job.terminate() }
    }
}

/// The last lines of a log, published a few times a second at most.
@MainActor
final class LogBuffer: ObservableObject {
    @Published private(set) var version = 0
    private(set) var lines: [String] = []
    private let limit = 2000
    private var scheduled = false

    var text: String { lines.joined(separator: "\n") }

    func append(_ raw: String) {
        var line = RunLog.stripANSI(raw)
        if line.count > 500 { line = String(line.prefix(500)) + " …" }
        lines.append(line)
        if lines.count > limit + 500 { lines.removeFirst(lines.count - limit) }
        publishSoon()
    }

    func clear() {
        lines.removeAll()
        publishSoon()
    }

    private func publishSoon() {
        guard !scheduled else { return }
        scheduled = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { [weak self] in
            guard let self else { return }
            self.scheduled = false
            self.version += 1
        }
    }
}
