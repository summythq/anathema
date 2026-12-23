import SwiftUI

/// One page of the app: a sidebar row and what it shows.
///
/// To add a page, give it its own file with `extension Pane { static let yours = Pane(...) }` and add `.yours` to
/// `Pane.all`. The sidebar, the window title, the keyboard shortcut and the snapshots follow from that list.
/// Run `python3 generate-xcodeproj.py` for the new file.
struct Pane: Identifiable, Hashable, Sendable {
    /// Also the name of its snapshot.
    let id: String
    /// The sidebar row and the window's title bar.
    let title: String
    /// The line above the window.
    let statement: String
    let view: @MainActor @Sendable () -> AnyView

    init(id: String, title: String, statement: String, view: @escaping @MainActor @Sendable () -> some View) {
        self.id = id; self.title = title; self.statement = statement
        self.view = { AnyView(view()) }
    }

    static func == (a: Pane, b: Pane) -> Bool { a.id == b.id }
    func hash(into hasher: inout Hasher) { hasher.combine(id) }
}

extension Pane {
    /// Every page, in the sidebar's order.
    static let all: [Pane] = [.thisMac, .works, .problems, .updates, .report, .macIdentity, .links]

    static let thisMac = Pane(id: "this-mac", title: "This Mac", statement: "What this PC runs.") { ThisMacView() }
    static let works = Pane(id: "what-works", title: "What works", statement: "What works here.") { WorksView() }
    static let updates = Pane(id: "updates", title: "Updates", statement: "Staying current.") { UpdatesView() }
    static let report = Pane(id: "report", title: "Report", statement: "Tell us.") { ReportView() }
    static let links = Pane(id: "links", title: "Links", statement: "Find us.") { LinksView() }
}
