import Foundation
import Testing
@testable import LauncherCore

/// A line as victory's tracing writes it to the log, colours included.
private func traced(_ time: String, _ message: String, _ fields: String) -> String {
    "\u{1B}[2m2026-11-29T\(time)Z\u{1B}[0m \u{1B}[32m INFO\u{1B}[0m \u{1B}[2mvictory_gpu::native::glue\u{1B}[0m\u{1B}[2m:\u{1B}[0m \(message) " +
        fields.split(separator: " ").map { field in
            let (k, v) = (field.split(separator: "=")[0], field.split(separator: "=")[1])
            return "\u{1B}[3m\(k)\u{1B}[0m\u{1B}[2m=\u{1B}[0m\(v)"
        }.joined(separator: " ")
}

@Suite struct RunStatus {
    @Test func goesFromLoadingToTheWorldOnceMeshesAreDrawn() {
        var log = RunLog()
        log.start()
        log.feedScript("Running /Games/x/game_scarlett_master.exe (console=series-s)")
        log.feedScript("Log: runs/20261129-110006-XeOIJH/victory.log")
        #expect(log.phase == .loading)
        #expect(log.logPath == "runs/20261129-110006-XeOIJH/victory.log")

        log.feedGame(traced("10:00:08.100000", "frame presented (since the last line: draws and dispatches, and those run on the host)", "frame=1 draws=0"))
        #expect(log.phase == .loading)
        #expect(log.frame == 1)
        log.feedGame(traced("10:00:12.000000", "native draws so far", "frame=64 mesh_drawn=0 metal_mb=508"))
        log.feedGame(traced("10:00:14.000000", "native draws so far", "frame=128 mesh_drawn=0 metal_mb=600"))
        #expect(log.phase == .loading)
        #expect(log.fps == 32)
        log.feedGame(traced("10:01:54.000000", "native draws so far", "frame=2560 mesh_drawn=3 metal_mb=5120"))
        #expect(log.phase == .inWorld)
        #expect(log.metalMB == 5120)
        // A window with no mesh does not take it back to loading.
        log.feedGame(traced("10:02:26.000000", "native draws so far", "frame=2624 mesh_drawn=0 metal_mb=5100"))
        #expect(log.phase == .inWorld)
        #expect(log.fps == 2)
        #expect(log.details == "frame 2624 · 2.0 fps · Metal 5.0 GB")
    }

    @Test func waitsForTheLockUntilRunNativeStarts() {
        var log = RunLog()
        log.start()
        log.feedScript(Jobs.marker + "waiting for lock /tmp/game.lock")
        #expect(log.phase == .waitingForLock)
        log.feedScript("Running /Games/x/game_scarlett_master.exe (console=series-s)")
        #expect(log.phase == .loading)
    }

    @Test func endsStoppedOrWithItsCode() {
        var log = RunLog()
        log.start()
        log.stopping()
        #expect(log.phase == .stopping)
        log.finished(130)
        #expect(log.phase.label == "Stopped")
        #expect(!log.phase.isActive)
        log.finished(139)
        #expect(log.phase.label == "Exited with code 139")
    }

    @Test func notesAnOutOfMemoryError() {
        var log = RunLog()
        log.start()
        log.feedGame("2026-11-29T10:00:00Z ERROR command buffer failed: Insufficient Memory (kIOGPUCommandBufferCallbackErrorOutOfMemory)")
        #expect(log.outOfMemory)
    }

    @Test func readsTimestampsToTheMicrosecond() {
        #expect(RunLog.timestamp("2026-11-29T10:00:12.5Z x") == ((29 * 24 + 10) * 60 + 0) * 60 + 12.5)
        #expect(RunLog.timestamp("Running x") == nil)
    }
}

@Suite struct WarmUpProgress {
    @Test func followsTheTwoSteps() {
        var p = TaskProgress()
        p.feed(Jobs.marker + "step 1/2: cargo build --release -p victory --target aarch64-apple-darwin")
        #expect(p.step == 1 && p.stepCount == 2 && p.fraction == nil)
        p.feed("   Compiling victory-gpu v0.1.0 (/x/crates/victory-gpu)")
        #expect(p.detail == "Compiling victory-gpu")
        p.feed(Jobs.marker + "step 2/2: victory translate --cache")
        #expect(p.step == 2)
        p.feed("150 of 600 containers, 12 s")
        #expect(p.fraction == 0.25)
        p.feed("containers   600 in 40.0 s: 590 already cached, 10 translated, 0 refused, 0 damaged")
        #expect(p.fraction == 1)
    }
}

@Suite struct Folders {
    private func temporaryFolder() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("launcher-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    @Test func findsTheExecutableInAnyCaseAndResolvesAPickedFile() throws {
        let folder = try temporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        #expect(GameFolder.resolve(picked: folder) == nil)
        let exe = folder.appendingPathComponent("Game_Scarlett_Master.EXE")
        try Data().write(to: exe)
        #expect(GameFolder.resolve(picked: folder)?.path == folder.standardizedFileURL.path)
        #expect(GameFolder.resolve(picked: exe)?.path == folder.standardizedFileURL.path)
    }

    @Test func readsTheVersionFromTheConfig() throws {
        let folder = try temporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        #expect(GameFolder.version(in: folder) == nil)
        let config = """
            <?xml version="1.0" encoding="utf-8"?>
            <Game configVersion="1">
              <Identity Name="Example.Title" Publisher="CN=Example" Version="1.0.2.1" />
            </Game>
            """
        try Data(config.utf8).write(to: folder.appendingPathComponent("MicrosoftGame.Config"))
        #expect(GameFolder.version(in: folder) == "1.0.2.1")
        #expect(GameFolder.version(fromConfig: #"<Identity Version="2.0.0.0" Name="a"/>"#) == "2.0.0.0")
        #expect(GameFolder.version(fromConfig: #"<Game configVersion="1"><Identity Name="a"/></Game>"#) == nil)
    }

    @Test func findsThePortFromInsideIt() throws {
        let repo = try temporaryFolder()
        defer { try? FileManager.default.removeItem(at: repo) }
        let tools = repo.appendingPathComponent("tools/macos")
        try FileManager.default.createDirectory(at: tools, withIntermediateDirectories: true)
        try Data("#!/bin/bash\n".utf8).write(to: tools.appendingPathComponent("run-native.sh"))
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: tools.appendingPathComponent("run-native.sh").path)
        try Data().write(to: tools.appendingPathComponent("native-binary.sh"))
        let app = repo.appendingPathComponent("apps/launcher-macos/build/VIctory Launcher.app")
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        #expect(PortRepository.find(from: app)?.path == repo.standardizedFileURL.path)
        #expect(PortRepository.locate(saved: nil, bundled: "/nowhere", bundleURL: app)?.path == repo.standardizedFileURL.path)
        #expect(PortRepository.locate(saved: nil, bundled: nil, bundleURL: URL(fileURLWithPath: "/")) == nil)
    }
}

@Suite struct PlayCommand {
    let repo = URL(fileURLWithPath: "/Ports/Native Victory")
    let game = URL(fileURLWithPath: "/Games/My Dump")

    @Test func runsRunNativeInSeriesSModeWithThePresetVariables() {
        let env = EnvironmentBuilder.build(preset: .normal, gameVersion: "1.0.2.1")
        let spec = Jobs.play(repository: repo, gameFolder: game, environment: env, lockFile: "", base: ["PATH": "/usr/bin", "HOME": "/Users/x"])
        #expect(spec.executable == "/bin/bash")
        #expect(Array(spec.arguments[3...6]) == [repo.path, game.path, "", ""])
        #expect(spec.arguments.last == Jobs.runWrapper)
        #expect(!spec.holdsLock)
        #expect(spec.arguments[1].contains("exec /bin/bash -c \"$5\" victory-run \"$4\" tools/macos/run-native.sh --console series-s \"$2\""))
        #expect(spec.environment["VICTORY_TEXTURE_MAX_SIDE"] == "1024")
        #expect(spec.environment["PATH"] == "/usr/bin")
        #expect(spec.display.hasSuffix("tools/macos/run-native.sh --console series-s '/Games/My Dump'"))
        #expect(spec.display.contains("VICTORY_OUTPUT=1280x720"))
    }

    @Test func waitsForTheLockWhenOneIsSet() {
        let env = EnvironmentBuilder.build(preset: .normal, gameVersion: "1.0.2.1")
        let spec = Jobs.play(repository: repo, gameFolder: game, environment: env, lockFile: " /Volumes/T7/x/game.lock ", base: [:])
        #expect(spec.arguments[5] == "/Volumes/T7/x/game.lock")
        #expect(spec.holdsLock)
        #expect(spec.arguments[1].contains("exec /usr/bin/lockf -k \"$3\" /bin/bash -c \"$5\" victory-run \"$4\" tools/macos/run-native.sh"))
        #expect(spec.display.contains("/usr/bin/lockf -k /Volumes/T7/x/game.lock tools/macos/run-native.sh"))
    }

    @Test func marksTheMacBusyInsideTheLock() {
        let env = EnvironmentBuilder.build(preset: .normal, gameVersion: "1.0.2.1")
        let spec = Jobs.play(repository: repo, gameFolder: game, environment: env, lockFile: "/x/game.lock",
                             busyMarker: " /x/mesure-en-cours ", base: [:])
        #expect(spec.arguments[6] == "/x/mesure-en-cours")
        #expect(spec.display.contains("/usr/bin/lockf -k /x/game.lock /bin/bash -c "))
        #expect(spec.display.contains("victory-run /x/mesure-en-cours tools/macos/run-native.sh"))
    }

    @Test func childrenGetNoInheritedVictoryVariablesAndFindRustup() {
        let env = Shell.childEnvironment(["PATH": "/usr/bin:/bin", "HOME": "/Users/x", "VICTORY_OUTPUT": "3840x2160"])
        #expect(env["VICTORY_OUTPUT"] == nil)
        #expect(env["PATH"]?.hasPrefix("/Users/x/.cargo/bin:/usr/bin:/bin") == true)
    }

    @Test func everyScriptIsValidBash() {
        let env = EnvironmentBuilder.build(preset: .normal, gameVersion: "1.0.2.1")
        let specs = [
            Jobs.play(repository: repo, gameFolder: game, environment: env, lockFile: "", base: [:]),
            Jobs.play(repository: repo, gameFolder: game, environment: env, lockFile: "/tmp/x.lock", base: [:]),
            Jobs.build(repository: repo, base: [:]),
            Jobs.prewarm(repository: repo, base: [:]),
        ]
        for script in specs.map({ $0.arguments[1] }) + [Jobs.runWrapper] {
            let check = Shell.run(["/bin/bash", "-n", "-c", script], environment: [:], timeout: 10)
            #expect(check.ok, "\(check.stderr)")
        }
    }

    @Test func quotesForTheShell() {
        #expect(Shell.quote("/a/b-c") == "/a/b-c")
        #expect(Shell.quote("it's here") == #"'it'\''s here'"#)
    }
}

@Suite(.serialized) struct ProcessGroups {
    /// Like run-native.sh: a background child, and a trap that stops it on Ctrl-C.
    private let script = """
        sleep 30 &
        child=$!
        trap 'kill $child; wait $child; echo stopped; exit 130' INT TERM
        echo "child $child"
        wait $child
        """

    @MainActor
    private func waitUntil(_ condition: () -> Bool) async throws {
        for _ in 0..<200 where !condition() {
            try await Task.sleep(nanoseconds: 25_000_000)
        }
    }

    @Test @MainActor func interruptStopsTheGroupAsCtrlCWould() async throws {
        let job = Job(executable: "/bin/bash", arguments: ["-c", script], environment: Shell.childEnvironment())
        var lines: [String] = []
        var code: Int32?
        job.onLine = { lines.append($0) }
        job.onExit = { code = $0 }
        try job.start()
        try await waitUntil { lines.contains { $0.hasPrefix("child ") } }
        let child = try #require(lines.first { $0.hasPrefix("child ") }.flatMap { Int32($0.dropFirst(6)) })
        #expect(getpgid(child) == job.pid)
        job.interrupt()
        try await waitUntil { code != nil }
        #expect(code == 130)
        #expect(lines.contains("stopped"))
        #expect(kill(child, 0) == -1)
    }

    @Test @MainActor func aLockfLedRunKeepsItsLockUntilTheGameIsGone() async throws {
        let lock = FileManager.default.temporaryDirectory.appendingPathComponent("launcher-\(UUID().uuidString).lock")
        defer { try? FileManager.default.removeItem(at: lock) }
        let job = Job(executable: "/usr/bin/lockf", arguments: ["-k", lock.path, "/bin/bash", "-c", script],
                      environment: Shell.childEnvironment())
        var lines: [String] = []
        var code: Int32?
        job.onLine = { lines.append($0) }
        job.onExit = { code = $0 }
        try job.start()
        try await waitUntil { lines.contains { $0.hasPrefix("child ") } }
        job.signal(SIGINT, sparing: [job.pid])
        try await waitUntil { code != nil }
        // lockf outlived the trap and returned its status: SIGINT would have killed it (2).
        #expect(code == 130)
        #expect(lines.contains("stopped"))
    }

    /// A run as the launcher makes it: lockf, the marker shell, then a stand-in for run-native.sh.
    @MainActor
    private func markedRun(_ game: String) throws -> (Job, URL, URL) {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("launcher-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let (lock, marker) = (folder.appendingPathComponent("game.lock"), folder.appendingPathComponent("mesure-en-cours"))
        let job = Job(executable: "/usr/bin/lockf",
                      arguments: ["-k", lock.path, "/bin/bash", "-c", Jobs.runWrapper, "victory-run", marker.path, "/bin/bash", "-c", game],
                      environment: Shell.childEnvironment())
        return (job, marker, folder)
    }

    @Test @MainActor func theBusyMarkerLastsExactlyAsLongAsTheGame() async throws {
        let (job, marker, folder) = try markedRun(script)
        defer { try? FileManager.default.removeItem(at: folder) }
        var lines: [String] = []
        var code: Int32?
        job.onLine = { lines.append($0) }
        job.onExit = { code = $0 }
        try job.start()
        try await waitUntil { lines.contains { $0.hasPrefix("child ") } }
        #expect(FileManager.default.fileExists(atPath: marker.path))
        // Stop: lockf and the marker shell are spared, everything else gets Ctrl-C.
        job.signal(SIGINT, sparing: Set([job.pid] + job.children(of: job.pid)))
        try await waitUntil { code != nil }
        #expect(code == 130)
        #expect(lines.contains("stopped"))
        #expect(!FileManager.default.fileExists(atPath: marker.path))
    }

    @Test @MainActor func theBusyMarkerGoesEvenWhenTheGameHasToBeKilled() async throws {
        let (job, marker, folder) = try markedRun("trap '' INT TERM; echo started; sleep 30")
        defer { try? FileManager.default.removeItem(at: folder) }
        var lines: [String] = []
        var code: Int32?
        job.onLine = { lines.append($0) }
        job.onExit = { code = $0 }
        try job.start()
        try await waitUntil { lines.contains("started") }
        let spared = Set([job.pid] + job.children(of: job.pid))
        job.signal(SIGINT, sparing: spared)
        job.signal(SIGTERM, sparing: spared)
        try await Task.sleep(nanoseconds: 300_000_000)
        #expect(code == nil, "a game that ignores INT and TERM still runs")
        #expect(FileManager.default.fileExists(atPath: marker.path))
        job.signal(SIGKILL, sparing: spared)
        try await waitUntil { code != nil }
        #expect(code == 128 + SIGKILL)
        #expect(!FileManager.default.fileExists(atPath: marker.path))
    }

    @Test @MainActor func streamsLinesAndReportsTheExitCode() async throws {
        let job = Job(executable: "/bin/bash", arguments: ["-c", "echo one; printf 'two\\rthree\\n'; echo four >&2; exit 3"], environment: [:])
        var lines: [String] = []
        var code: Int32?
        job.onLine = { lines.append($0) }
        job.onExit = { code = $0 }
        try job.start()
        try await waitUntil { code != nil }
        #expect(code == 3)
        #expect(lines == ["one", "three", "four"])
    }

    @Test func tailsAGrowingFile() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("tail-\(UUID().uuidString).log")
        defer { try? FileManager.default.removeItem(at: url) }
        let tailer = FileTailer(url: url)
        #expect(tailer.poll().isEmpty)
        try Data("a\nb".utf8).write(to: url)
        #expect(tailer.poll() == ["a"])
        let handle = try FileHandle(forWritingTo: url)
        try handle.seekToEnd()
        try handle.write(contentsOf: Data("c\nd\n".utf8))
        try handle.close()
        #expect(tailer.poll() == ["bc", "d"])
    }
}
