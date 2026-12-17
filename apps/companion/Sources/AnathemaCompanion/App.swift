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
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    /// Closing the window must not cut an update off halfway.
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        let model = AppContext.model
        return !(model?.install.busy == true || model?.appInstall.busy == true)
    }
}
