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
        WindowGroup("Anathema") {
            RootView(model: AppContext.model)
                .background(WindowGuard())
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 880, height: 640)
        .windowResizability(.contentMinSize)
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

    @MainActor func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        if AppContext.model.isWriting, !confirmCloseDuringWrite() { return .terminateCancel }
        AppContext.model.cancelBuild()
        return .terminateNow
    }
}

/// The write cannot be cancelled, so closing or quitting asks first.
@MainActor func confirmCloseDuringWrite() -> Bool {
    let alert = NSAlert()
    alert.messageText = "The stick is still being written"
    alert.informativeText = "\(Texts.writeCannotCancel) If you close now, the stick will be left half written and will not boot. Keep the window open until it is done."
    alert.alertStyle = .critical
    alert.addButton(withTitle: "Keep writing")
    alert.addButton(withTitle: "Close anyway")
    return alert.runModal() == .alertSecondButtonReturn
}

/// Puts a delegate in front of the window's own one, only to veto the close button during a write.
struct WindowGuard: NSViewRepresentable {
    func makeNSView(context: Context) -> NSView {
        let v = NSView()
        DispatchQueue.main.async {
            guard let window = v.window, !(window.delegate is CloseGuard) else { return }
            let g = CloseGuard(original: window.delegate)
            context.coordinator.keep = g
            window.delegate = g
        }
        return v
    }

    func updateNSView(_ nsView: NSView, context: Context) {}
    func makeCoordinator() -> Coordinator { Coordinator() }
    final class Coordinator { var keep: CloseGuard? }
}

final class CloseGuard: NSObject, NSWindowDelegate {
    let original: NSWindowDelegate?
    init(original: NSWindowDelegate?) { self.original = original }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        let writing = MainActor.assumeIsolated { AppContext.model.isWriting }
        if writing, !MainActor.assumeIsolated({ confirmCloseDuringWrite() }) { return false }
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
