import AppKit
import SwiftUI
import AnathemaUI

@MainActor
enum AppContext {
    static var model: CompanionModel!
}

struct CompanionApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var delegate

    var body: some Scene {
        WindowGroup("Anathema") {
            RootView(model: AppContext.model)
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 880, height: 640)
        .windowResizability(.contentMinSize)
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}
