import Foundation

/// Short commands for the checks: run, wait, keep the output.
public enum Shell {
    public struct Output: Sendable {
        public var status: Int32
        public var stdout: String
        public var stderr: String
        public var ok: Bool { status == 0 }
    }

    /// The environment children get: the app's own (minus any `VICTORY_*`), with the places
    /// rustup and Homebrew install to on PATH (an app opened from the Finder has a bare PATH).
    public static func childEnvironment(
        _ base: [String: String] = ProcessInfo.processInfo.environment
    ) -> [String: String] {
        var env = base.filter { !$0.key.hasPrefix("VICTORY_") }
        let home = env["HOME"] ?? NSHomeDirectory()
        let cargoBin = (env["CARGO_HOME"].map { $0 + "/bin" }) ?? home + "/.cargo/bin"
        var path = (env["PATH"] ?? "").split(separator: ":").map(String.init)
        // rustup's proxies first: a Homebrew rustc earlier on PATH has no x86_64 std.
        if !path.contains(cargoBin) { path.insert(cargoBin, at: 0) }
        for dir in ["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"] where !path.contains(dir) {
            path.append(dir)
        }
        env["PATH"] = path.joined(separator: ":")
        return env
    }

    /// Runs `argv` and waits, up to `timeout` seconds (then it is killed and the status is -1).
    public static func run(
        _ argv: [String], in directory: URL? = nil, environment: [String: String]? = nil, timeout: TimeInterval = 60
    ) -> Output {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: argv[0])
        process.arguments = Array(argv.dropFirst())
        process.environment = environment ?? childEnvironment()
        if let directory { process.currentDirectoryURL = directory }
        let out = Pipe(), err = Pipe()
        process.standardOutput = out
        process.standardError = err
        process.standardInput = FileHandle.nullDevice
        do { try process.run() } catch {
            return Output(status: -1, stdout: "", stderr: "\(error.localizedDescription)")
        }
        // Read while it runs: a full pipe would block the child.
        var outData = Data(), errData = Data()
        let group = DispatchGroup()
        group.enter()
        DispatchQueue.global().async { outData = out.fileHandleForReading.readDataToEndOfFile(); group.leave() }
        group.enter()
        DispatchQueue.global().async { errData = err.fileHandleForReading.readDataToEndOfFile(); group.leave() }
        let deadline = Date().addingTimeInterval(timeout)
        while process.isRunning && Date() < deadline { usleep(20_000) }
        var timedOut = false
        if process.isRunning {
            process.terminate()
            timedOut = true
        }
        process.waitUntilExit()
        group.wait()
        return Output(
            status: timedOut ? -1 : process.terminationStatus,
            stdout: String(decoding: outData, as: UTF8.self),
            stderr: String(decoding: errData, as: UTF8.self)
        )
    }

    /// `value` quoted for a POSIX shell.
    public static func quote(_ value: String) -> String {
        if !value.isEmpty, value.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || "-_./:=+,@%".contains($0)) }) { return value }
        return "'" + value.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }
}
