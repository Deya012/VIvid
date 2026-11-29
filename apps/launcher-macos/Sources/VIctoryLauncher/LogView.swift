import AppKit
import SwiftUI

/// The log, or a hint while it is empty.
struct LogPanel: View {
    @ObservedObject var buffer: LogBuffer
    let placeholder: String

    var body: some View {
        if buffer.lines.isEmpty {
            VStack(spacing: 8) {
                Image(systemName: "text.alignleft").font(.system(size: 20)).foregroundStyle(Theme.faint)
                Text(placeholder).font(.system(size: 12)).foregroundStyle(Theme.faint)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            LogView(buffer: buffer)
        }
    }
}

/// A read-only, selectable log that follows its end unless scrolled up.
struct LogView: NSViewRepresentable {
    @ObservedObject var buffer: LogBuffer

    final class Coordinator {
        var version = -1
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.borderType = .noBorder
        scroll.drawsBackground = false
        if let text = scroll.documentView as? NSTextView {
            text.isEditable = false
            text.isSelectable = true
            text.isRichText = false
            text.drawsBackground = false
            text.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
            text.textColor = .secondaryLabelColor
            text.textContainerInset = NSSize(width: 8, height: 8)
            text.isAutomaticSpellingCorrectionEnabled = false
        }
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard context.coordinator.version != buffer.version,
              let text = scroll.documentView as? NSTextView else { return }
        context.coordinator.version = buffer.version
        let visible = scroll.contentView.bounds
        let atEnd = visible.maxY >= text.bounds.maxY - 24
        text.string = buffer.text
        if atEnd { text.scrollToEndOfDocument(nil) }
    }
}
