import AppKit
import SwiftUI
import AnathemaKit
import AnathemaUI

@MainActor
enum AppContext {
    static var controller: FlashController!
}

struct AnathemaApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var delegate

    var body: some Scene {
        WindowGroup(Texts.windowTitle) {
            RootView(controller: AppContext.controller)
                .preferredColorScheme(.light)
                .background(WindowGuard(controller: AppContext.controller))
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 982, height: 704)
        .windowResizability(.contentMinSize)
        .commands {
            // One window only, and no Settings item.
            CommandGroup(replacing: .newItem) {}
            CommandGroup(after: .appInfo) {
                // Never over another question.
                Button(Texts.licenses) { if AppContext.controller.dialog == nil { AppContext.controller.dialog = .licenses } }
            }
            CommandGroup(replacing: .help) {
                Button(Texts.faqMenu) { NSWorkspace.shared.open(InstallerLinks.faq) }
                Button("Installation Guide") { NSWorkspace.shared.open(InstallerLinks.installGuide) }
            }
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

    @MainActor func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        let controller = AppContext.controller!
        // The write cannot be cancelled. Anything else is only a download, which resumes next time.
        if controller.writing { controller.dialog = .keepWriting; return .terminateCancel }
        controller.cancelFetch()
        controller.cancelCopy()
        return .terminateNow
    }
}

/// AppKit only where SwiftUI cannot: a delegate in front of the window's own one, to veto the close button while a
/// write runs, the close button state, and the first window size clamped to the screen.
struct WindowGuard: NSViewRepresentable {
    var controller: FlashController

    func makeNSView(context: Context) -> NSView {
        let v = NSView()
        DispatchQueue.main.async {
            guard let window = v.window, !(window.delegate is CloseGuard) else { return }
            let g = CloseGuard(original: window.delegate)
            context.coordinator.keep = g
            window.delegate = g
            window.title = Texts.windowTitle
            if let area = (window.screen ?? NSScreen.main)?.visibleFrame {
                var f = window.frame
                f.size.width = max(760, min(f.width, area.width - 24))
                f.size.height = max(560, min(f.height, area.height - 24))
                f.origin.y = min(f.origin.y, area.maxY - 12 - f.height)
                window.setFrame(f, display: true)
            }
        }
        return v
    }

    func updateNSView(_ nsView: NSView, context: Context) {
        // The close button is enabled except during a write.
        nsView.window?.standardWindowButton(.closeButton)?.isEnabled = !controller.writing
    }

    func makeCoordinator() -> Coordinator { Coordinator() }
    final class Coordinator { var keep: CloseGuard? }
}

final class CloseGuard: NSObject, NSWindowDelegate {
    let original: NSWindowDelegate?
    init(original: NSWindowDelegate?) { self.original = original }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        let controller = MainActor.assumeIsolated { AppContext.controller! }
        if MainActor.assumeIsolated({ controller.writing }) {
            MainActor.assumeIsolated { controller.dialog = .keepWriting }
            return false
        }
        return original?.windowShouldClose?(sender) ?? true
    }

    override func responds(to aSelector: Selector!) -> Bool {
        super.responds(to: aSelector) || (original?.responds(to: aSelector) ?? false)
    }

    override func forwardingTarget(for aSelector: Selector!) -> Any? {
        if let original, original.responds(to: aSelector) { return original }
        return super.forwardingTarget(for: aSelector)
    }
}
