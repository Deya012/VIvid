import Foundation

/// A long command (the game, a build, the warm-up) in its own process group, with its output
/// streamed line by line. Stopping signals the whole group, as Ctrl-C does in a terminal.
public final class Job: @unchecked Sendable {
    public let executable: String
    public let arguments: [String]
    public let environment: [String: String]

    /// Each line of stdout and stderr, on the main queue.
    public var onLine: ((String) -> Void)?
    /// The exit status (128 + n for a signal), on the main queue, once the output is drained.
    public var onExit: ((Int32) -> Void)?

    public private(set) var pid: pid_t = 0
    private let lock = NSLock()
    private var exited = false
    private var reader: FileHandle?
    private var pending = Data()
    private let outputDone = DispatchGroup()

    public init(executable: String, arguments: [String], environment: [String: String]) {
        self.executable = executable
        self.arguments = arguments
        self.environment = environment
    }

    public var isRunning: Bool {
        lock.lock()
        defer { lock.unlock() }
        return pid > 0 && !exited
    }

    public func start() throws {
        var fds: [Int32] = [0, 0]
        guard pipe(&fds) == 0 else { throw POSIXError(.EMFILE) }
        let (readEnd, writeEnd) = (fds[0], fds[1])

        var actions: posix_spawn_file_actions_t?
        posix_spawn_file_actions_init(&actions)
        defer { posix_spawn_file_actions_destroy(&actions) }
        posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0)
        posix_spawn_file_actions_adddup2(&actions, writeEnd, 1)
        posix_spawn_file_actions_adddup2(&actions, writeEnd, 2)

        var attributes: posix_spawnattr_t?
        posix_spawnattr_init(&attributes)
        defer { posix_spawnattr_destroy(&attributes) }
        // Its own process group (to signal it whole), default signal handlers, nothing blocked,
        // and none of the app's other descriptors.
        let flags = POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_CLOEXEC_DEFAULT
        posix_spawnattr_setflags(&attributes, Int16(flags))
        posix_spawnattr_setpgroup(&attributes, 0)
        var defaults = sigset_t()
        sigemptyset(&defaults)
        for signal in [SIGINT, SIGTERM, SIGQUIT, SIGHUP, SIGPIPE, SIGCHLD] { sigaddset(&defaults, signal) }
        posix_spawnattr_setsigdefault(&attributes, &defaults)
        var none = sigset_t()
        sigemptyset(&none)
        posix_spawnattr_setsigmask(&attributes, &none)

        let argv = ([executable] + arguments).map { strdup($0) } + [nil]
        let envp = environment.map { strdup("\($0.key)=\($0.value)") } + [nil]
        defer {
            argv.forEach { free($0) }
            envp.forEach { free($0) }
        }
        var child: pid_t = 0
        let status = posix_spawn(&child, executable, &actions, &attributes, argv, envp)
        close(writeEnd)
        guard status == 0 else {
            close(readEnd)
            throw POSIXError(POSIXErrorCode(rawValue: status) ?? .EPERM)
        }
        lock.lock()
        pid = child
        lock.unlock()

        let handle = FileHandle(fileDescriptor: readEnd, closeOnDealloc: true)
        reader = handle
        outputDone.enter()
        handle.readabilityHandler = { [weak self] h in
            let data = h.availableData
            guard let self else { return }
            if data.isEmpty {
                h.readabilityHandler = nil
                self.flush(final: true)
                self.outputDone.leave()
            } else {
                self.pending.append(data)
                self.flush(final: false)
            }
        }

        DispatchQueue.global(qos: .utility).async { [self] in
            var raw: Int32 = 0
            while waitpid(child, &raw, 0) == -1 && errno == EINTR {}
            // Wait for the last lines (children of the group may still hold the pipe a moment).
            _ = outputDone.wait(timeout: .now() + 3)
            let code: Int32 = (raw & 0x7f) == 0 ? (raw >> 8) & 0xff : 128 + (raw & 0x7f)
            lock.lock()
            exited = true
            lock.unlock()
            DispatchQueue.main.async { self.onExit?(code) }
        }
    }

    /// Ctrl-C: SIGINT to the whole group (run-native.sh's trap then stops the game and its children).
    public func interrupt() { signalGroup(SIGINT) }
    public func terminate() { signalGroup(SIGTERM) }

    /// `signal` for every process of the group but `sparing`. A game run spares `/usr/bin/lockf`,
    /// which dies on SIGINT and would let go of its lock while the game is still stopping, and
    /// the shell that removes the busy marker after the game: both exit once the game is gone.
    public func signal(_ signal: Int32, sparing: Set<pid_t>) {
        lock.lock()
        let (group, done) = (pid, exited)
        lock.unlock()
        guard group > 0, !done else { return }
        for member in Self.pids(["/usr/bin/pgrep", "-g", String(group)]) where !sparing.contains(member) {
            Darwin.kill(member, signal)
        }
    }

    /// The direct children of `parent`.
    public func children(of parent: pid_t) -> [pid_t] {
        Self.pids(["/usr/bin/pgrep", "-P", String(parent)])
    }

    private static func pids(_ argv: [String]) -> [pid_t] {
        Shell.run(argv, environment: [:], timeout: 5).stdout
            .split(whereSeparator: \.isNewline).compactMap { pid_t($0) }
    }
    public func kill() { signalGroup(SIGKILL) }

    private func signalGroup(_ signal: Int32) {
        lock.lock()
        let (group, done) = (pid, exited)
        lock.unlock()
        guard group > 0, !done else { return }
        killpg(group, signal)
    }

    /// Hands complete lines to `onLine` (called on the reader's queue).
    private func flush(final: Bool) {
        var lines: [String] = []
        while let newline = pending.firstIndex(of: UInt8(ascii: "\n")) {
            lines.append(String(decoding: pending[pending.startIndex..<newline], as: UTF8.self))
            pending.removeSubrange(pending.startIndex...newline)
        }
        if final, !pending.isEmpty {
            lines.append(String(decoding: pending, as: UTF8.self))
            pending.removeAll()
        }
        guard !lines.isEmpty else { return }
        // Progress lines rewritten with "\r" show their last state.
        let cleaned = lines.map { line in
            line.split(separator: "\r", omittingEmptySubsequences: true).last.map(String.init) ?? ""
        }
        DispatchQueue.main.async { [weak self] in
            guard let handler = self?.onLine else { return }
            cleaned.forEach(handler)
        }
    }
}
