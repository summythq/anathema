import AnathemaEngine
import SwiftUI

/// Whether a message may come up now. Read without any permission: window sizes and owners, never titles or contents.
struct ScreenState: Equatable {
    struct Window: Equatable {
        var frame: CGRect
        var layer: Int
        var alpha: Double = 1
        /// Dock, wallpaper, Notification Center and the like: they keep windows as large as the screen all the time.
        var system = false
    }

    /// The Dock and the Finder are up. Before that the person still sees the login.
    var desktop: Bool
    /// macOS itself says that a program has the screen to itself.
    var presenting: Bool
    var windows: [Window]
    var screens: [CGRect]

    /// A film, a game or a presentation covers a whole screen, menu bar included. A zoomed window leaves the menu bar free.
    var covered: Bool {
        presenting || windows.contains { window in
            !window.system && window.layer >= 0 && window.alpha > 0 && screens.contains { window.frame.contains($0) }
        }
    }

    static func read() -> ScreenState {
        let options = NSApplication.shared.currentSystemPresentationOptions
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
        var system: [pid_t: Bool] = [:]
        let windows = list.compactMap { entry -> Window? in
            guard let pid = entry[kCGWindowOwnerPID as String] as? pid_t, pid != getpid(), let bounds = entry[kCGWindowBounds as String] as? NSDictionary,
                  let frame = CGRect(dictionaryRepresentation: bounds) else { return nil }
            let known = system[pid] ?? {
                guard let path = NSRunningApplication(processIdentifier: pid)?.bundleURL?.path else { return true }
                return path.hasPrefix("/System/Library/")
            }()
            system[pid] = known
            return Window(frame: frame, layer: entry[kCGWindowLayer as String] as? Int ?? 0, alpha: entry[kCGWindowAlpha as String] as? Double ?? 1, system: known)
        }
        var ids = [CGDirectDisplayID](repeating: 0, count: 16), count: UInt32 = 0
        CGGetActiveDisplayList(16, &ids, &count)
        func up(_ id: String) -> Bool { NSRunningApplication.runningApplications(withBundleIdentifier: id).contains { $0.isFinishedLaunching } }
        return ScreenState(desktop: up("com.apple.dock") && up("com.apple.finder"),
                           presenting: !options.isDisjoint(with: [.fullScreen, .hideMenuBar, .autoHideMenuBar, .disableProcessSwitching]),
                           windows: windows, screens: ids.prefix(Int(count)).map(CGDisplayBounds))
    }

    /// Waits for the desktop, then a little longer, so the message is not the first thing after the login.
    /// False: no desktop in ten minutes, or the screen belongs to a program. The next day is early enough then.
    static func quiet(read: @MainActor () -> ScreenState = ScreenState.read,
                      sleep: (Double) async -> Void = { try? await Task.sleep(for: .seconds($0)) }) async -> Bool {
        var waited = 0.0
        if !read().desktop {
            while !read().desktop {
                guard waited < 600 else { return false }
                await sleep(5)
                waited += 5
            }
            await sleep(20)
        }
        return !read().covered
    }
}

/// What the message says.
struct NoticeText: Equatable {
    var title: String
    var line = "Nothing is installed until you say so."
    var button = "Show Update"

    init(versions: [String]) {
        title = versions.count == 1 ? "Anathema \(versions[0]) is ready." : "New versions of Anathema are ready."
    }

    init(cards: [String]) {
        title = "Finish setting up your \(CardSetup.names(cards))"
        line = "Files from the maker still have to be added. You can do that now."
        button = "Open Anathema"
    }
}

struct NoticeView: View {
    var text: NoticeText
    var open: () -> Void
    var later: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 40, height: 40).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(text.title).font(.headline).accessibilityAddTraits(.isHeader)
                    Text(text.line).font(.subheadline).foregroundStyle(.secondary)
                }
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
            HStack {
                Spacer()
                Button("Later", action: later)
                // the panel never becomes the key window, and a prominent button would look switched off there
                Button(text.button, action: open)
            }
        }
        .padding(14)
        .frame(width: 340)
        .background(Color(nsColor: .windowBackgroundColor), in: .rect(cornerRadius: 16, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(.separator) }
    }
}

/// AppKit: SwiftUI has no window that comes up without taking the keyboard from the program in front.
final class NoticePanel: NSPanel {
    /// The buttons work with the first click although the panel never becomes the key window.
    private final class FirstClick<V: View>: NSHostingView<V> {
        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    }

    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }

    init(_ view: NoticeView) {
        super.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        let host = FirstClick(rootView: view)
        contentView = host
        setContentSize(host.fittingSize)
        title = "Anathema"
        isOpaque = false
        backgroundColor = .clear
        hasShadow = true
        level = .floating
        hidesOnDeactivate = false
        isReleasedWhenClosed = false
        animationBehavior = .none
        // on every desktop, but never over a program in full screen
        collectionBehavior = [.canJoinAllSpaces, .fullScreenNone, .ignoresCycle]
        setAccessibilitySubrole(.systemDialog)
        setAccessibilityLabel("\(view.text.title) \(view.text.line)")
    }

    /// Top right, below the menu bar, on the screen that has it.
    static func origin(size: CGSize, visible: CGRect) -> CGPoint { CGPoint(x: visible.maxX - size.width - 12, y: visible.maxY - size.height - 12) }

    func put() {
        guard let screen = NSScreen.screens.first else { return }
        setFrameOrigin(Self.origin(size: frame.size, visible: screen.visibleFrame))
        orderFrontRegardless()
    }
}

/// How the daily check has the app show the Updates page: with an argument, or with a message when the app runs already.
enum ShowUpdates {
    static let argument = "--updates"
    static let name = Notification.Name("net.summyt.anathema.show-updates")

    /// The check is the same program as the app, and one check runs at a time, so any other one of its name is the app:
    /// with a Dock icon, or without one while only its menu bar icon is there.
    static func open(updates: Bool) async {
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: Bundle.main.bundleIdentifier ?? "net.summyt.anathema")
        if let running = others.first(where: { $0.processIdentifier != getpid() }) {
            running.activate(options: [.activateAllWindows])
            // also without a page to show: an app without its window opens it for this
            DistributedNotificationCenter.default().postNotificationName(name, object: updates ? argument : nil, userInfo: nil, deliverImmediately: true)
            return
        }
        let how = NSWorkspace.OpenConfiguration()
        // without this macOS would only bring the message to the front again
        how.createsNewApplicationInstance = true
        how.arguments = updates ? [argument] : []
        _ = try? await NSWorkspace.shared.openApplication(at: URL(filePath: Installing.app), configuration: how)
    }
}

/// The app's side. On the window and on the menu bar icon, because each can be there without the other.
struct ShowsUpdates: ViewModifier {
    let model: PCModel
    @Environment(\.openWindow) private var openWindow

    func body(content: Content) -> some View {
        content.onReceive(DistributedNotificationCenter.default().publisher(for: ShowUpdates.name)) { message in
            MainWindow.shared.open = openWindow
            MainWindow.shared.show()
            // the window and the icon both hear it
            guard message.object as? String == ShowUpdates.argument, model.page != .updates || !model.facts.checking else { return }
            model.go(.updates)
            if model.can(.checkForUpdates), model.updateStep == .waiting { model.checkAgain() }
        }
    }
}

/// `Anathema --check-updates`, which also says when a card lacks its maker's files: no Dock icon and no menu bar, and it ends as soon as there is nothing to say.
final class CheckProgram: NSObject, NSApplicationDelegate {
    private var panel: NoticePanel?

    func applicationDidFinishLaunching(_ notification: Notification) {
        Task {
            let cards = CardNotice(.standard)
            if let parts = cards.due(await CardProgram().needs(), online: CardNotice.online), await show(NoticeText(cards: parts), updates: false) {
                cards.told(parts)
                return
            }
            let updates = PCUpdates(defaults: .standard)
            await DailyCheck(defaults: .standard, ask: { await updates.check(app: RealSource.appVersion, system: PCUpdates.installedSystem) },
                             show: { await self.show(NoticeText(versions: $0), updates: true) }).run()
            if panel == nil { exit(0) }
        }
    }

    private func show(_ text: NoticeText, updates: Bool) async -> Bool {
        guard await ScreenState.quiet() else { return false }
        let panel = NoticePanel(NoticeView(text: text, open: { Task { await self.finish(updates: updates) } }, later: { exit(0) }))
        panel.put()
        self.panel = panel
        AccessibilityNotification.Announcement("\(text.title) \(text.line)").post()
        return panel.isVisible
    }

    private func finish(updates: Bool) async {
        panel?.orderOut(nil)
        await ShowUpdates.open(updates: updates)
        exit(0)
    }

    /// Someone opens Anathema while the message is up, and macOS takes this process for the running app.
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        Task { await finish(updates: false) }
        return false
    }

    /// Without this macOS takes the process for a second Anathema until `setActivationPolicy` runs. If the app is open then, the Dock
    /// gives it an icon of its own and keeps that among the recent apps. The app's Info.plist can't say it, as the app wants its icon.
    static func stayOutOfTheDock(_ info: CFDictionary? = CFBundleGetInfoDictionary(CFBundleGetMainBundle())) {
        (info as NSDictionary? as? NSMutableDictionary)?["LSUIElement"] = true
    }

    static func run() -> Never {
        stayOutOfTheDock()
        let app = NSApplication.shared, program = CheckProgram()
        app.setActivationPolicy(.accessory)
        app.delegate = program
        withExtendedLifetime(program) { app.run() }
        exit(0)
    }
}
