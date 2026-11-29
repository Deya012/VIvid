import Foundation

/// A command for `Job`: always `/bin/bash -c <script> <name> <args...>`, so paths travel as
/// arguments and never inside the script's text.
public struct JobSpec: Equatable, Sendable {
    public var executable = "/bin/bash"
    public var arguments: [String]
    public var environment: [String: String]
    /// What a person would type in a terminal for the same thing (shown in "Advanced").
    public var display: String
    /// The job is led by /usr/bin/lockf (a game run behind a lock file).
    public var holdsLock = false

    public func makeJob() -> Job {
        Job(executable: executable, arguments: arguments, environment: environment)
    }
}

public enum Jobs {
    /// Lines the launcher's own scripts print start with this.
    public static let marker = "[launcher] "
    /// The console model every preset runs as: Series S's 7.6 GiB of title memory fits 16 GB.
    public static let console = "series-s"

    /// The shell around run-native.sh (inside the lock when there is one): it creates the busy
    /// marker, if any, and removes it once run-native.sh has exited. It shrugs off the signals of
    /// Stop, which are for the game, so it always outlives the game and cleans up after it.
    /// `$1` is the marker (or empty), the rest is the command.
    public static let runWrapper = """
        marker="$1"; shift
        if [ -n "$marker" ]; then
          touch "$marker"
          trap 'rm -f "$marker"' EXIT
        fi
        trap : INT TERM HUP
        "$@"
        """

    /// `tools/macos/run-native.sh --console series-s <game folder>` with `environment`, behind
    /// `/usr/bin/lockf -k <lockFile>` when one is set, with `busyMarker` present while it runs
    /// (inside the lock) when one is set.
    public static func play(
        repository: URL, gameFolder: URL, environment: LaunchEnvironment, lockFile: String,
        busyMarker: String = "", base: [String: String] = Shell.childEnvironment()
    ) -> JobSpec {
        let lock = lockFile.trimmingCharacters(in: .whitespaces)
        let busy = busyMarker.trimmingCharacters(in: .whitespaces)
        let script = """
            cd "$1" || exit 1
            if [ -n "$3" ]; then
              echo "\(marker)waiting for lock $3"
              exec /usr/bin/lockf -k "$3" /bin/bash -c "$5" victory-run "$4" tools/macos/run-native.sh --console \(console) "$2"
            fi
            exec /bin/bash -c "$5" victory-run "$4" tools/macos/run-native.sh --console \(console) "$2"
            """
        var env = base
        env.merge(environment.dictionary) { _, new in new }
        var run = "tools/macos/run-native.sh --console \(console) \(Shell.quote(gameFolder.path))"
        if !busy.isEmpty {
            run = "/bin/bash -c \(Shell.quote(runWrapper)) victory-run \(Shell.quote(busy)) " + run
        }
        let display = [
            "cd \(Shell.quote(repository.path)) &&",
            environment.entries.map { "\($0.key)=\(Shell.quote($0.value))" }.joined(separator: " "),
            lock.isEmpty ? run : "/usr/bin/lockf -k \(Shell.quote(lock)) \(run)",
        ].filter { !$0.isEmpty }.joined(separator: " ")
        return JobSpec(
            arguments: ["-c", script, "victory-launcher", repository.path, gameFolder.path, lock, busy, runWrapper],
            environment: env, display: display, holdsLock: !lock.isEmpty
        )
    }

    /// tools/macos/native-setup.sh: checks, the pinned toolchain, then `victory` in release.
    public static func build(repository: URL, base: [String: String] = Shell.childEnvironment()) -> JobSpec {
        JobSpec(arguments: ["-c", #"cd "$1" || exit 1; exec tools/macos/native-setup.sh"#, "victory-launcher", repository.path],
                environment: base, display: "tools/macos/native-setup.sh")
    }

    /// The shader warm-up: `victory` for the Mac's own processor, then `victory translate --cache`,
    /// which translates the shaders earlier runs kept into the cache the game reads.
    public static func prewarm(repository: URL, base: [String: String] = Shell.childEnvironment()) -> JobSpec {
        let script = """
            cd "$1" || exit 1
            source tools/macos/native-binary.sh
            find_rustup || { echo "rustup not found: install it from https://rustup.rs"; exit 1; }
            x86=$(native_binary) || exit 1
            target_dir=${x86%/x86_64-apple-darwin/release/victory}
            # The pinned toolchain's own bin first: a Homebrew rustc earlier on PATH breaks the build.
            sysroot=$(rustc --print sysroot) && export PATH="$sysroot/bin:$PATH"
            echo "\(marker)step 1/2: cargo build --release -p victory --target aarch64-apple-darwin"
            cargo build --release -p victory --target aarch64-apple-darwin || exit $?
            echo "\(marker)step 2/2: victory translate --cache"
            exec "$target_dir/aarch64-apple-darwin/release/victory" translate --cache
            """
        return JobSpec(arguments: ["-c", script, "victory-launcher", repository.path], environment: base,
                       display: "cargo build --release -p victory --target aarch64-apple-darwin && target/aarch64-apple-darwin/release/victory translate --cache")
    }
}
