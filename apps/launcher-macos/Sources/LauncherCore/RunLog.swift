import Foundation

/// Where a run is, from the launcher script's output and the game's log.
public enum RunPhase: Equatable, Sendable {
    case idle
    case waitingForLock
    case loading
    case inWorld
    case stopping
    case finished(Int32)

    public var label: String {
        switch self {
        case .idle: "Ready"
        case .waitingForLock: "Waiting for the lock"
        case .loading: "Loading"
        case .inWorld: "In the world"
        case .stopping: "Stopping…"
        case .finished(0): "Exited"
        case .finished(130), .finished(143): "Stopped"
        case .finished(let code): "Exited with code \(code)"
        }
    }

    public var isActive: Bool {
        switch self {
        case .waitingForLock, .loading, .inWorld, .stopping: true
        case .idle, .finished: false
        }
    }
}

/// Reads a run: the lines of the launcher script (lock, "Log: <path>") and of the game's log
/// (`runs/<date>/victory.log`, which run-native.sh writes; the script's stdout does not carry it).
public struct RunLog: Equatable, Sendable {
    public private(set) var phase: RunPhase = .idle
    /// The game's log, relative to the port's folder as run-native.sh prints it.
    public private(set) var logPath: String?
    /// The frames presented so far.
    public private(set) var frame: Int?
    /// Frames per second over the last 64-frame window ("native draws so far" lines).
    public private(set) var fps: Double?
    /// Memory Metal holds, from the same lines.
    public private(set) var metalMB: Int?
    public private(set) var outOfMemory = false

    private var lastWindow: (time: Double, frame: Int)?

    public init() {}

    /// The run starts (before any output).
    public mutating func start() {
        self = RunLog()
        phase = .loading
    }

    public mutating func stopping() {
        if phase.isActive { phase = .stopping }
    }

    public mutating func finished(_ code: Int32) {
        phase = .finished(code)
    }

    /// A line of the launcher script's own output.
    public mutating func feedScript(_ raw: String) {
        let line = Self.stripANSI(raw)
        if line.hasPrefix(Jobs.marker), line.contains("waiting for lock") {
            if phase == .loading { phase = .waitingForLock }
        } else if line.hasPrefix("Running ") {
            if phase == .waitingForLock { phase = .loading }
        } else if line.hasPrefix("Log: ") {
            logPath = String(line.dropFirst(5)).trimmingCharacters(in: .whitespaces)
            if phase == .waitingForLock { phase = .loading }
        }
    }

    /// A line of the game's log.
    public mutating func feedGame(_ raw: String) {
        let line = Self.stripANSI(raw)
        if line.contains("OutOfMemory") { outOfMemory = true }
        let presented = line.contains("frame presented")
        let window = line.contains("native draws so far")
        guard presented || window, let f = Self.field("frame", in: line) else { return }
        frame = max(frame ?? 0, f)
        if window {
            if let mb = Self.field("metal_mb", in: line) { metalMB = mb }
            if let time = Self.timestamp(line) {
                if let last = lastWindow, f > last.frame, time > last.time {
                    fps = Double(f - last.frame) / (time - last.time)
                }
                lastWindow = (time, f)
            }
            // Meshes drawn: the world's geometry. Menus and loading screens draw none.
            if let drawn = Self.field("mesh_drawn", in: line), drawn > 0, phase == .loading {
                phase = .inWorld
            }
        }
    }

    /// The details line under the status: frame, rate, memory.
    public var details: String {
        var parts: [String] = []
        let posix = Locale(identifier: "en_US_POSIX")
        if let frame { parts.append("frame \(frame)") }
        if let fps { parts.append(String(format: "%.1f fps", locale: posix, fps)) }
        if let metalMB { parts.append(String(format: "Metal %.1f GB", locale: posix, Double(metalMB) / 1024)) }
        if outOfMemory { parts.append("GPU out of memory reported") }
        return parts.joined(separator: " · ")
    }

    public static func == (a: RunLog, b: RunLog) -> Bool {
        a.phase == b.phase && a.logPath == b.logPath && a.frame == b.frame && a.fps == b.fps
            && a.metalMB == b.metalMB && a.outOfMemory == b.outOfMemory
    }

    // MARK: - Parsing

    public static func stripANSI(_ text: String) -> String {
        guard text.contains("\u{1B}") else { return text }
        return text.replacingOccurrences(of: "\u{1B}\\[[0-9;]*[A-Za-z]", with: "", options: .regularExpression)
    }

    /// `name=<integer>` in a tracing line.
    static func field(_ name: String, in line: String) -> Int? {
        guard let range = line.range(of: "\\b\(name)=[0-9]+", options: .regularExpression) else { return nil }
        return Int(line[range].dropFirst(name.count + 1))
    }

    /// The seconds of a line's leading `2026-11-29T10:00:12.846728Z`, within its day.
    static func timestamp(_ line: String) -> Double? {
        guard line.count > 20, line.hasPrefix("20") else { return nil }
        let chars = Array(line.prefix(32))
        guard chars.count >= 19, chars[10] == "T", chars[13] == ":", chars[16] == ":" else { return nil }
        func number(_ r: Range<Int>) -> Double? { Double(String(chars[r])) }
        guard let day = number(8..<10), let h = number(11..<13), let m = number(14..<16), let s = number(17..<19) else { return nil }
        var fraction = 0.0
        if chars.count > 20, chars[19] == "." {
            let digits = chars[20...].prefix { $0.isNumber }
            fraction = Double("0." + String(digits)) ?? 0
        }
        return ((day * 24 + h) * 60 + m) * 60 + s + fraction
    }
}

/// Progress of a build or warm-up, from its output.
public struct TaskProgress: Equatable, Sendable {
    /// 1 or 2 for the warm-up's two steps.
    public private(set) var step: Int?
    public private(set) var stepCount: Int?
    /// 0...1 when the step says how far it is.
    public private(set) var fraction: Double?
    public private(set) var detail: String = ""

    public init() {}

    public mutating func feed(_ raw: String) {
        let line = RunLog.stripANSI(raw).trimmingCharacters(in: .whitespaces)
        if line.hasPrefix(Jobs.marker), let range = line.range(of: #"step [0-9]+/[0-9]+"#, options: .regularExpression) {
            let numbers = line[range].dropFirst(5).split(separator: "/").compactMap { Int($0) }
            if numbers.count == 2 { (step, stepCount) = (numbers[0], numbers[1]) }
            fraction = nil
            detail = step == 1 ? "Building victory for this Mac's processor" : "Translating the shaders earlier runs kept"
        } else if line.hasPrefix("Compiling ") {
            let name = line.dropFirst(10).split(separator: " ").first.map(String.init) ?? ""
            detail = "Compiling \(name)"
        } else if line.hasPrefix("Finished ") {
            detail = "Build finished"
        } else if let range = line.range(of: #"^[0-9]+ of [0-9]+ containers"#, options: .regularExpression) {
            let numbers = line[range].split(separator: " ").compactMap { Int($0) }
            if numbers.count == 2, numbers[1] > 0 {
                fraction = Double(numbers[0]) / Double(numbers[1])
                detail = "\(numbers[0]) of \(numbers[1]) shader containers"
            }
        } else if line.hasPrefix("containers ") {
            fraction = 1
            detail = line.dropFirst(11).trimmingCharacters(in: .whitespaces)
        }
    }
}

/// Follows a file as it grows, a line at a time.
public final class FileTailer {
    public let url: URL
    private var handle: FileHandle?
    private var offset: UInt64 = 0
    private var partial = Data()

    public init(url: URL) {
        self.url = url
    }

    /// The complete lines written since the last call (none until the file exists).
    public func poll(maxBytes: Int = 4 << 20) -> [String] {
        if handle == nil {
            handle = try? FileHandle(forReadingFrom: url)
        }
        guard let handle else { return [] }
        do {
            try handle.seek(toOffset: offset)
            let data = try handle.read(upToCount: maxBytes) ?? Data()
            offset += UInt64(data.count)
            partial.append(data)
        } catch {
            return []
        }
        var lines: [String] = []
        while let newline = partial.firstIndex(of: UInt8(ascii: "\n")) {
            lines.append(String(decoding: partial[partial.startIndex..<newline], as: UTF8.self))
            partial.removeSubrange(partial.startIndex...newline)
        }
        return lines
    }

    deinit {
        try? handle?.close()
    }
}
