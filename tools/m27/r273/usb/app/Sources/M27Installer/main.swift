// M27Installer: "Install macOS 27 (anathema beta)". SwiftUI in an AppKit window.
// Runs as root inside the console user's GUI session (started by the m27.installer LaunchDaemon).
// Lists candidate internal disks, asks the user to type the disk id, then runs
//   /bin/sh /usr/local/m27/install-to-disk.sh diskN
// and shows its output live.
// --dry-run (or M27_DRYRUN=1): never touches a disk; the script is run with --dry-run (prints only),
//   the root disk is listed (flagged) instead of excluded, Restart does nothing.
// --snapshots DIR: draws the screens from made-up disks into PNGs and exits; it reads and runs nothing.
// SAFETY GATE (Gate, runs first, no flag or env var overrides it): only on the real anathema 27.3 stick.
import AppKit
import SwiftUI
import AnathemaUI
import M27InstallerKit

let arguments = CommandLine.arguments

AppFonts.register()

MainActor.assumeIsolated {
    let app = NSApplication.shared
    // Light only, so text fields, scrollbars, sheets and alerts stay light in Dark Mode (DESIGN.md 9.5).
    app.appearance = NSAppearance(named: .aqua)
    if let i = arguments.firstIndex(of: "--snapshots"), i + 1 < arguments.count {
        exit(Snapshots.renderAll(to: arguments[i + 1]) ? 0 : 1)
    }
    let dry = arguments.dropFirst().contains("--dry-run") || ProcessInfo.processInfo.environment["M27_DRYRUN"]?.first == "1"
    let delegate = AppDelegate(dry: dry)
    app.delegate = delegate
    withExtendedLifetime(delegate) { app.run() }
}

@MainActor final class AppDelegate: NSObject, NSApplicationDelegate {
    private let dry: Bool
    private var model: Model!
    private var window: NSWindow!

    init(dry: Bool) { self.dry = dry }

    // macOS 14+ activation is cooperative: a launchctl-started app is not brought forward by
    // activateIgnoringOtherApps, so its windows can open behind everything. Float them instead.
    private func front(_ w: NSWindow) {
        NSApp.activate()
        w.level = .floating
        w.orderFrontRegardless()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        // SAFETY GATE: must stay before any disk is listed or any window is built
        if let why = Gate.failure(System.gateFacts()) {
            NSApp.setActivationPolicy(.regular)
            NSApp.activate(ignoringOtherApps: true)
            let a = NSAlert()
            a.alertStyle = .informational
            a.messageText = "This installer only runs from the anathema 27.3 USB stick."
            a.informativeText = "\(why) Nothing was changed."
            a.addButton(withTitle: "Quit")
            a.layout()
            front(a.window)
            a.runModal()
            exit(2)
        }
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        buildMenu()

        model = Model(dry: dry, diskutil: System.diskutil)
        // no close button: leaving is Quit
        window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 982, height: 704),
                          styleMask: [.titled, .miniaturizable, .resizable, .fullSizeContentView],
                          backing: .buffered, defer: false)
        window.title = dry ? "Install macOS 27 (anathema beta) [DRY RUN]" : "Install macOS 27 (anathema beta)"
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.contentMinSize = NSSize(width: 760, height: 560)
        let host = NSHostingView(rootView: RootView(model: model))
        host.sizingOptions = []
        window.contentView = host
        if let area = NSScreen.main?.visibleFrame {
            window.setContentSize(NSSize(width: max(760, min(982, area.width - 24)), height: max(560, min(704, area.height - 24))))
        }
        model.announce = { [weak window] s in
            guard let window else { return }
            NSAccessibility.post(element: window, notification: .announcementRequested, userInfo: [
                .announcement: s, .priority: NSAccessibilityPriorityLevel.high.rawValue])
        }
        window.center()
        window.makeKeyAndOrderFront(nil)
        front(window)
    }

    // Quit and Copy only: without a menu their keyboard shortcuts do nothing
    private func buildMenu() {
        let bar = NSMenu(), app = NSMenu(), edit = NSMenu(title: "Edit")
        app.addItem(withTitle: "Quit", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        edit.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        for m in [app, edit] {
            let i = NSMenuItem()
            i.submenu = m
            bar.addItem(i)
        }
        NSApp.mainMenu = bar
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { !(model?.installing ?? false) }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        model?.installing == true ? .terminateCancel : .terminateNow
    }
}
