import AppKit
import SwiftUI
import AnathemaUI

/// Text to read and select, which may be megabytes long. A snapshot shows its beginning.
struct TextBox: View {
    var text: String
    var height: CGFloat
    @Environment(\.isSnapshot) private var snapshot

    var body: some View {
        Group {
            if snapshot {
                Text(String(text.prefix(4000))).font(.system(size: 11 * AppFonts.textScale, design: .monospaced)).foregroundStyle(Theme.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10)
                    .frame(maxHeight: height, alignment: .top)
            } else {
                PlainTextView(text: text)
            }
        }
        .frame(height: height, alignment: .top)
        .clipped()
        .background(Theme.white)
        .overlay(Rectangle().strokeBorder(Theme.rule, lineWidth: Theme.line))
    }
}

/// AppKit: a SwiftUI Text stalls on a long log, NSTextView only lays out what is on screen.
private struct PlainTextView: NSViewRepresentable {
    var text: String

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        if let view = scroll.documentView as? NSTextView {
            view.isEditable = false
            view.isRichText = false
            view.drawsBackground = false
            view.font = .monospacedSystemFont(ofSize: 11 * AppFonts.textScale, weight: .regular)
            view.textColor = .black
            view.textContainerInset = NSSize(width: 6, height: 8)
        }
        scroll.drawsBackground = false
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView, view.string != text else { return }
        view.string = text
        view.scrollToBeginningOfDocument(nil)
    }
}
