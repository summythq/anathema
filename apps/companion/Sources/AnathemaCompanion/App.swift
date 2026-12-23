import AppKit
import SwiftUI
import AnathemaUI

@MainActor
enum AppContext {
    static var model: CompanionModel!
}

struct CompanionApp: App {
    /// AppKit: SwiftUI has no way to quit the app when its last window closes.
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @State private var model = AppContext.model!

    var body: some Scene {
        WindowGroup("Anathema") {
            RootView()
                .environment(model)
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 900, height: 680)
        .windowResizability(.contentMinSize)
        .commands {
            CommandGroup(before: .toolbar) {
                Button("Make Text Bigger") { model.changeTextSize(1) }.keyboardShortcut("+", modifiers: .command)
                Button("Make Text Smaller") { model.changeTextSize(-1) }.keyboardShortcut("-", modifiers: .command)
                Button("Actual Text Size") { model.textSize = 1 }.keyboardShortcut("0", modifiers: .command)
                Divider()
            }
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    /// Sheets, pop ups and scroll bars stay light too.
    func applicationWillFinishLaunching(_ notification: Notification) {
        NSApp.appearance = NSAppearance(named: .aqua)
    }

    /// Closing the window must not cut an update off halfway.
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        let model = AppContext.model
        return model?.busy != true
    }
}
