import AnathemaEngine
import SwiftUI

@main
enum Start {
    static func main() {
        // the update helper runs this on a new copy, as root and with no screen, before it puts it in place
        if CommandLine.arguments.contains("--self-check") { exit(Handover.selfCheck() ? 0 : 1) }
        // the old copy runs this when the app was updated while the person logs out
        if CommandLine.arguments.contains(Handover.confirmArgument) {
            Handover.confirmLaunch(version: RealSource.appVersion)
            exit(0)
        }
        // launchd runs this at login and every two hours. Mostly there is nothing to do, and then it ends before the screen knows of it.
        // A card's missing files are looked for every time, without the network and whatever is set for updates
        if CommandLine.arguments.contains(DailyCheck.argument) {
            // launchd starts this at the login too. Once it touched the screen, macOS would take it for the running app and
            // not start the one that opens at login. So it waits, without touching it, until that one is there
            Thread.sleep(forTimeInterval: CheckJob.settle)
            guard DriverService().isThere || UpdateNotes(.standard).wantsLook(at: .now) else { exit(0) }
            CheckProgram.run()
        }
        AnathemaApp.main()
    }
}

/// Closing the window must not cut an update off halfway.
final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        Installing.quitAsked()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        MainWindow.shared.startedByLogin = LoginItem.startedByLogin(CommandLine.arguments, NSAppleEventManager.shared().currentAppleEvent)
        if MainWindow.iconOn && MainWindow.shared.startedByLogin { MainWindow.shared.startQuietly() }
        if LoginItem.installed {
            LoginItem().refreshAgent()
            LoginChoice().follow(icon: MainWindow.iconOn)
        }
    }

    /// With the menu bar icon on, the app stays for it.
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { !MainWindow.iconOn }

    /// The app was opened while it was running: from the Dock, Finder or Spotlight.
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool { !MainWindow.shared.show() }
}

struct AnathemaApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @State private var model: PCModel
    @State private var log = PerformanceLog()
    #if DEBUG
    /// The made up PC the Demo menu switches to.
    @State private var demo: PCModel
    /// On at first, so that every page is there to look at. The Demo menu switches to the real PC, and it stays so.
    @AppStorage("madeUp") private var madeUp = true
    private let real: PCModel
    #endif
    @AppStorage("showInMenuBar") private var showInMenuBar = true

    init() {
        let real = PCModel(source: RealSource())
        if CommandLine.arguments.contains(ShowUpdates.argument) { real.go(.updates) }
        #if DEBUG
        let demo = Demo()
        self.real = real
        _demo = State(initialValue: demo)
        _model = State(initialValue: UserDefaults.standard.object(forKey: "madeUp") as? Bool ?? true ? demo : real)
        #else
        _model = State(initialValue: real)
        #endif
    }

    var body: some Scene {
        Window("Anathema", id: "main") {
            MainContent().environment(model).environment(log)
                .task(id: ObjectIdentifier(model)) { await model.load() }
                .onOpenURL { if $0.isFileURL { model.look(at: $0) } }
                .modifier(ShowsUpdates(model: model))
            #if DEBUG
                .task { await Snapshots.take() }
            #endif
        }
        .defaultSize(width: Look.window, height: Look.height(screen: NSScreen.main?.visibleFrame.height))
        .windowResizability(.contentSize)
        .commands {
            CommandGroup(replacing: .appSettings) {
                if model.can(.checkForUpdates) {
                    Button("Check for Updates…") { model.go(.updates); model.checkAgain() }
                }
                Button("Settings…") { model.go(.general) }.keyboardShortcut(",")
            }
            CommandGroup(replacing: .sidebar) {
                ForEach(model.sidebar.flatMap(\.self)) { page in
                    Button(page.title) { model.go(page) }
                }
                Divider()
                Button("Back") { model.stepBack() }.keyboardShortcut("[").disabled(model.before.isEmpty)
                Button("Forward") { model.stepForward() }.keyboardShortcut("]").disabled(model.after.isEmpty)
                Divider()
            }
            CommandGroup(replacing: .help) {
                Button("Anathema Help") { model.go(.help) }.keyboardShortcut("?")
            }
            #if DEBUG
            // Only for the demo: every screen in every situation, on a made up PC
            CommandMenu("Demo") {
                Toggle("Show a Made Up PC", isOn: $madeUp)
                    .onChange(of: madeUp) {
                        model = madeUp ? demo : real
                    }
                Divider()
                Group {
                    Picker("Show It When", selection: Bindable(model).situation) {
                        ForEach(PCModel.Situation.allCases) { Text($0.rawValue).tag($0) }
                    }
                    .pickerStyle(.inline)
                    Picker("This PC Is", selection: $demo.kind) {
                        ForEach(PCKind.allCases) { Text($0.rawValue).tag($0) }
                    }
                    .pickerStyle(.inline)
                    Picker("Also on This PC", selection: $demo.otherSystems) {
                        Text("Windows").tag(["Windows"])
                        Text("Linux").tag(["Linux"])
                        Text("Windows and Linux").tag(["Windows", "Linux"])
                        Text("Only macOS").tag([String]())
                    }
                    .pickerStyle(.inline)
                    Button("Unplug the USB Drives") { demo.usbDrives = [] }
                    Menu("Open a Driver File") {
                        ForEach(DemoSource.driverFiles, id: \.fileName) { file in Button(file.name) { demo.look(at: URL(filePath: "/tmp/\(file.fileName)")) } }
                    }
                    Button("Start Badly with the New Driver") { demo.driverStartedBadly() }
                }
                .disabled(!madeUp)
            }
            #endif
        }

        MenuBarExtra(isInserted: Binding { showInMenuBar } set: { showInMenuBar = $0; MainWindow.shared.iconSwitched($0) }) {
            MenuBarView().environment(model).environment(log)
        } label: { MenuBarLabel(load: { [model] in await model.load() }).modifier(ShowsUpdates(model: model)) }
        .menuBarExtraStyle(.window)
    }
}

/// The pages, only while the window is open.
private struct MainContent: View {
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        ZStack {
            if MainWindow.shared.shown { RootView() }
        }
        .frame(width: Look.window)
        .frame(minHeight: Look.shortest, maxHeight: .infinity)
        .background(InWindow { MainWindow.shared.attach($0) })
        .onAppear { MainWindow.shared.open = openWindow }
    }
}
