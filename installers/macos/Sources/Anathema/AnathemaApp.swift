import AppKit
import SwiftUI
import AnathemaKit
import AnathemaUI

@MainActor
enum AppContext {
    static var model: InstallerModel!
}

struct AnathemaApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var delegate

    var body: some Scene {
        WindowGroup("Anathema USB Installer") {
            RootView(model: AppContext.model)
                .preferredColorScheme(.light)
                .background(WindowGuard(model: AppContext.model))
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 982, height: 704)
        .windowResizability(.contentMinSize)
        .commands {
            // One window only, and no Settings item.
            CommandGroup(replacing: .newItem) {}
            CommandGroup(after: .appInfo) {
                Button(Texts.checkForUpdates) { Task { await AppContext.model.checkForUpdateNow() } }
                // Never over another question.
                Button(Texts.licenses) { if AppContext.model.dialog == nil { AppContext.model.dialog = .licenses } }
            }
            CommandGroup(replacing: .help) {
                Button(Texts.faqMenu) { AppContext.model.openFAQ() }
                Button("Installation Guide") { AppContext.model.openInstallGuide() }
            }
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

    @MainActor func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        let model = AppContext.model!
        // The write cannot be cancelled, and a build is only stopped on purpose.
        if model.isWriting { model.dialog = .keepWriting; return .terminateCancel }
        if model.buildState == .running, !model.mayQuit { model.dialog = .stopBuilding; return .terminateCancel }
        model.cancelBuild()
        return .terminateNow
    }
}

/// AppKit only where SwiftUI cannot: a delegate in front of the window's own one, to veto the close button while a
/// write or a build runs, the close button state, and the first window size clamped to the screen.
struct WindowGuard: NSViewRepresentable {
    var model: InstallerModel

    func makeNSView(context: Context) -> NSView {
        let v = NSView()
        DispatchQueue.main.async {
            guard let window = v.window, !(window.delegate is CloseGuard) else { return }
            let g = CloseGuard(original: window.delegate)
            context.coordinator.keep = g
            window.delegate = g
            window.title = "Anathema USB Installer"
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
        nsView.window?.standardWindowButton(.closeButton)?.isEnabled = !model.isWriting
    }

    func makeCoordinator() -> Coordinator { Coordinator() }
    final class Coordinator { var keep: CloseGuard? }
}

final class CloseGuard: NSObject, NSWindowDelegate {
    let original: NSWindowDelegate?
    init(original: NSWindowDelegate?) { self.original = original }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        let model = MainActor.assumeIsolated { AppContext.model! }
        if MainActor.assumeIsolated({ model.isWriting }) { MainActor.assumeIsolated { model.dialog = .keepWriting }; return false }
        if MainActor.assumeIsolated({ model.buildState == .running && !model.mayQuit }) {
            MainActor.assumeIsolated { model.dialog = .stopBuilding }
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
