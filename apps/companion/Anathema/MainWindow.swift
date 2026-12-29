import AppKit
import SwiftUI

/// The window, and the Dock icon that goes with it. With the menu bar icon on, closing the window leaves the app
/// running with only that icon; anything that opens the app brings the window back.
@Observable
final class MainWindow {
    static let shared = MainWindow()

    /// "Show Anathema in the menu bar".
    static var iconOn: Bool { UserDefaults.standard.object(forKey: "showInMenuBar") as? Bool ?? true }

    /// False while it is closed. Its pages are then taken down, so that nothing of them goes on reading the PC.
    private(set) var shown = true
    @ObservationIgnored var startedByLogin = false
    /// Started by the login with the icon on: only the icon, no window.
    private(set) var startedQuietly = false
    @ObservationIgnored private var closeWhenThere = false
    @ObservationIgnored var open: OpenWindowAction?
    @ObservationIgnored private weak var window: NSWindow?

    /// The window the pages are in.
    func attach(_ window: NSWindow) {
        guard window !== self.window else { return }
        self.window = window
        let center = NotificationCenter.default
        center.addObserver(forName: NSWindow.willCloseNotification, object: window, queue: .main) { _ in
            MainActor.assumeIsolated { MainWindow.shared.closed() }
        }
        center.addObserver(forName: NSWindow.didBecomeKeyNotification, object: window, queue: .main) { _ in
            MainActor.assumeIsolated { MainWindow.shared.opened() }
        }
        if closeWhenThere { close(window) }
    }

    func startQuietly() {
        startedQuietly = true
        shown = false
        NSApp.setActivationPolicy(.accessory)
        if let window { close(window) } else { closeWhenThere = true }
    }

    private func close(_ window: NSWindow) {
        closeWhenThere = false
        window.alphaValue = 0
        // not while SwiftUI is still putting it on the screen
        DispatchQueue.main.async {
            window.close()
            window.alphaValue = 1
        }
    }

    /// Opens it, or brings it to the front. False before there is anything to open it with.
    @discardableResult func show() -> Bool {
        guard open != nil || window != nil else { return false }
        // at the login macOS may make no window at all, so this can be the first one: it stays
        closeWhenThere = false
        opened()
        open?(id: "main")
        window?.deminiaturize(nil)
        window?.makeKeyAndOrderFront(nil)
        NSApp.activate()
        return true
    }

    private func opened() {
        shown = true
        if NSApp.activationPolicy() != .regular { NSApp.setActivationPolicy(.regular) }
    }

    private func closed() {
        // with the switch off the app quits now, as before
        guard Self.iconOn else { return }
        shown = false
        NSApp.setActivationPolicy(.accessory)
    }

    /// Open at login goes with the icon. If it went away while there was no window, nothing of the app would be left
    /// to see or to quit.
    func iconSwitched(_ on: Bool) {
        if LoginItem.installed { LoginChoice().follow(icon: on) }
        if !on && !shown { NSApp.terminate(nil) }
    }
}

/// Hands over the window a view is in, once it is in one.
struct InWindow: NSViewRepresentable {
    let found: (NSWindow) -> Void

    func makeNSView(context: Context) -> Reader { Reader(found: found) }
    func updateNSView(_ view: Reader, context: Context) {}

    final class Reader: NSView {
        private let found: (NSWindow) -> Void
        init(found: @escaping (NSWindow) -> Void) { self.found = found; super.init(frame: .zero) }
        required init?(coder: NSCoder) { nil }
        override func viewDidMoveToWindow() { if let window { found(window) } }
    }
}
