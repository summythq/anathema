import AppKit
import SwiftUI
import AnathemaKit
import AnathemaUI

/// Whether a message may come up now. Read without any permission: window sizes and owners, never titles or contents.
struct ScreenState: Equatable {
    struct Window: Equatable {
        var frame: CGRect
        var layer: Int
        var alpha: Double = 1
        /// Dock, wallpaper, Notification Center and the like: they keep windows as large as the screen all the time.
        var system = false
    }

    /// The Dock and the Finder are up. Before that the user still sees the login.
    var desktop: Bool
    /// macOS itself says that a program has the screen to itself (`currentSystemPresentationOptions`).
    var presenting: Bool
    var windows: [Window]
    var screens: [CGRect]

    /// A film, a game or a presentation covers a whole screen, menu bar included. A zoomed window leaves the menu bar free.
    var covered: Bool {
        presenting || windows.contains { w in
            !w.system && w.layer >= 0 && w.alpha > 0 && screens.contains { w.frame.contains($0) }
        }
    }

    @MainActor static func read() -> ScreenState {
        let options = NSApplication.shared.currentSystemPresentationOptions
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
        let me = getpid()
        var system: [pid_t: Bool] = [:]
        let windows = list.compactMap { w -> Window? in
            guard let pid = w[kCGWindowOwnerPID as String] as? pid_t, pid != me, let b = w[kCGWindowBounds as String] as? NSDictionary,
                  let frame = CGRect(dictionaryRepresentation: b) else { return nil }
            let known = system[pid] ?? {
                guard let app = NSRunningApplication(processIdentifier: pid), let path = app.bundleURL?.path else { return true }
                return path.hasPrefix("/System/Library/")
            }()
            system[pid] = known
            return Window(frame: frame, layer: w[kCGWindowLayer as String] as? Int ?? 0, alpha: w[kCGWindowAlpha as String] as? Double ?? 1, system: known)
        }
        var ids = [CGDirectDisplayID](repeating: 0, count: 16), n: UInt32 = 0
        CGGetActiveDisplayList(16, &ids, &n)
        func up(_ id: String) -> Bool { NSRunningApplication.runningApplications(withBundleIdentifier: id).contains { $0.isFinishedLaunching } }
        return ScreenState(desktop: up("com.apple.dock") && up("com.apple.finder"),
                           presenting: !options.isDisjoint(with: [.fullScreen, .hideMenuBar, .autoHideMenuBar, .disableProcessSwitching]),
                           windows: windows, screens: ids.prefix(Int(n)).map(CGDisplayBounds))
    }

    /// Waits for the desktop, then a little longer, so the message is not the first thing after the login.
    /// False: no desktop in ten minutes, or the screen belongs to a program. The next day is early enough then.
    @MainActor static func quiet(read: @MainActor () -> ScreenState = ScreenState.read,
                                 sleep: (TimeInterval) async -> Void = { try? await Task.sleep(for: .seconds($0)) }) async -> Bool {
        var waited = 0.0
        if !read().desktop {
            while !read().desktop {
                guard waited < 600 else { return false }
                await sleep(5); waited += 5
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

    init(versions: [String]) {
        title = versions.count == 1 ? "Anathema \(versions[0]) is ready." : "New versions of Anathema are ready."
    }
}

struct NoticeView: View {
    static let width: CGFloat = 360
    var text: NoticeText
    var open: () -> Void
    var later: () -> Void

    var body: some View {
        WindowPanel(title: "Anathema") {
            VStack(alignment: .leading, spacing: 8) {
                Text(text.title).sysText(17, bold: true).fixedSize(horizontal: false, vertical: true).accessibilityAddTraits(.isHeader)
                Text(text.line).voice(18, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 12) {
                    Spacer(minLength: 0)
                    SysButton(title: "Later", action: later)
                    SysButton(title: "Show update", kind: .primary, action: open)
                }
                .padding(.top, 6)
            }
            .padding(.horizontal, 18).padding(.vertical, 14)
        }
        .frame(width: Self.width)
        .padding(.trailing, Theme.drop).padding(.bottom, Theme.drop)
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
        // one look in both modes, as in the app: paper and ink are fixed colours
        appearance = NSAppearance(named: .aqua)
        isOpaque = false; backgroundColor = .clear; hasShadow = false
        level = .floating
        hidesOnDeactivate = false; isReleasedWhenClosed = false; animationBehavior = .none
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

/// How the Updates screen is asked for: by an argument, or by a message when the app runs already.
enum ShowUpdates {
    static let argument = "--updates"
    private static let name = Notification.Name("net.summyt.anathema.show-updates")
    private static let app = URL(fileURLWithPath: "/Applications/Anathema.app")

    /// The app's side.
    @MainActor static func listen() {
        DistributedNotificationCenter.default().addObserver(forName: name, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated {
                AppContext.model.section = .updates
                NSApplication.shared.activate(ignoringOtherApps: true)
                Task { await AppContext.model.checkForUpdates(manual: false) }
            }
        }
    }

    /// The daily check's side. `check` runs are the same program, so they are told apart by their activation policy.
    @MainActor static func open(updates: Bool) async {
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: Bundle.main.bundleIdentifier ?? "net.summyt.anathema")
        if let running = others.first(where: { $0.processIdentifier != getpid() && $0.activationPolicy == .regular }) {
            running.activate(options: [.activateAllWindows])
            if updates { DistributedNotificationCenter.default().postNotificationName(name, object: nil, userInfo: nil, deliverImmediately: true) }
            return
        }
        let config = NSWorkspace.OpenConfiguration()
        // this program is the app as well: without this macOS would only bring the message to the front again
        config.createsNewApplicationInstance = true
        config.arguments = updates ? [argument] : []
        _ = try? await NSWorkspace.shared.openApplication(at: app, configuration: config)
    }
}

/// `Anathema --check-updates`: no Dock icon and no menu bar, and it ends as soon as there is nothing to say.
@MainActor
final class CheckProgram: NSObject, NSApplicationDelegate {
    private let check: (@escaping ([String]) async -> Bool) -> DailyCheck
    private var panel: NoticePanel?

    init(check: @escaping (@escaping ([String]) async -> Bool) -> DailyCheck) { self.check = check }

    func applicationDidFinishLaunching(_ notification: Notification) {
        Task {
            await check { [self] versions in await show(versions) }.run()
            if panel == nil { exit(0) }
        }
    }

    func show(_ versions: [String]) async -> Bool {
        guard await ScreenState.quiet() else { return false }
        let text = NoticeText(versions: versions)
        let p = NoticePanel(NoticeView(text: text, open: { Task { await self.finish(updates: true) } }, later: { exit(0) }))
        p.put()
        panel = p
        NSAccessibility.post(element: NSApplication.shared, notification: .announcementRequested,
                             userInfo: [.announcement: "\(text.title) \(text.line)", .priority: NSAccessibilityPriorityLevel.high.rawValue])
        return p.isVisible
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

    static func run(_ program: CheckProgram) {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        app.delegate = program
        app.run()
    }
}
