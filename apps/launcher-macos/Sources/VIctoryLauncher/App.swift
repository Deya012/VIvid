import AppKit
import LauncherCore
import SwiftUI

@main
struct VIctoryLauncherApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        Window("VIctory Launcher", id: "main") {
            ContentView()
                .environmentObject(delegate.model)
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1180, height: 780)
        .commands {
            CommandGroup(replacing: .newItem) {}
            CommandMenu("Game") {
                GameCommands(model: delegate.model)
            }
        }
    }
}

private struct GameCommands: View {
    @ObservedObject var model: AppModel

    var body: some View {
        Button("Play") { model.play() }
            .keyboardShortcut("r")
            .disabled(!model.canPlay)
        Button("Stop") { model.stop() }
            .keyboardShortcut(".")
            .disabled(!model.run.phase.isActive)
        Divider()
        Button("Choose Game Folder…") { model.chooseGameFolder() }
            .keyboardShortcut("o")
        Button("Open Logs Folder") { model.openLogsFolder() }
            .keyboardShortcut("l", modifiers: [.command, .shift])
        Divider()
        Button("Build victory") { model.build() }
            .disabled(model.taskBlocker != nil)
        Button("Warm Up Shaders") { model.prewarm() }
            .disabled(model.taskBlocker != nil)
        Button("Check Again") { model.refreshChecks() }
            .keyboardShortcut("k", modifiers: [.command, .shift])
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    @MainActor lazy var model = AppModel()

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

    /// A game still running is stopped first, as Ctrl-C would, so it does not outlive the launcher.
    @MainActor
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard model.run.phase.isActive else {
            model.stopForQuit {}
            return .terminateNow
        }
        model.stopForQuit { sender.reply(toApplicationShouldTerminate: true) }
        return .terminateLater
    }
}
