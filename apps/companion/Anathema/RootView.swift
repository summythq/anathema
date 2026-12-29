import SwiftUI

/// Every place in the window. The ones with a parent open from it, as About opens from General.
enum Page: Hashable, Identifiable {
    case yourPC, part(String), performance
    case general, updates, startup, menuBar
    case drivers, cards, usbInstaller, help, question(String)

    var id: Self { self }

    var title: String {
        switch self {
        case .yourPC: "Your PC"
        case .part(let name): name
        case .performance: "Performance"
        case .general: "General"
        case .updates: "Software Update"
        case .startup: "Startup Disk"
        case .menuBar: "Menu Bar"
        case .drivers: "Drivers"
        case .cards: "Finish Setting Up"
        case .usbInstaller: "USB Installer"
        case .help: "Help"
        case .question(let title): title
        }
    }

    /// The row in the sidebar that is lit while this page is open.
    var row: Page {
        switch self {
        case .updates, .startup, .menuBar: .general
        case .question: .help
        default: self
        }
    }

    /// The things a person can do or see there. Search finds these by name and says where they are.
    var things: [String] {
        switch self {
        case .yourPC: ["What works on this PC", "Copy details about this PC"]
        case .part("Graphics"), .part("Graphics 2"): ["Slow animations and games"]
        case .part("Wi-Fi"): ["Wireless internet"]
        case .part("Ethernet"): ["Internet with a cable"]
        case .part("Sound"): ["Speakers and headphones"]
        case .part("USB"): ["Keyboard, mouse and drives"]
        case .performance: ["Processor", "Memory", "Graphics", "Temperature", "Performance log"]
        case .updates: ["Update macOS", "Update the boot loader", "Update the start menu", "Update drivers", "Update this app", "Automatic updates", "Early updates", "Go back to how it was", "Save how your Mac is now"]
        case .startup: ["Which system starts", "Restart into another system"]
        case .menuBar: ["Show Anathema in the menu bar", "Open at login"]
        case .cards: ["Add files for Wi-Fi, Bluetooth and graphics"]
        case .drivers: ["Add a driver", "Remove a driver", "What comes with Anathema"]
        case .usbInstaller: ["Install Anathema on another PC", "Make a USB drive"]
        case .help: ["Report a problem", "Ask the community"]
        case .part, .general, .question: []
        }
    }

    /// Where it is, for search: "General → Software Update". A page found by its own name only says what it is in.
    func path(to thing: String) -> String? {
        if thing != title { return row == self ? title : "\(row.title) → \(title)" }
        return row == self ? nil : row.title
    }

    func icon(_ model: PCModel) -> (symbol: String, color: Color) {
        switch self {
        case .part(let name): (model.part(name)?.symbol ?? "cpu", model.part(name)?.color ?? .gray)
        case .yourPC: ("desktopcomputer", .gray)
        case .performance: ("gauge.with.needle.fill", .green)
        case .general: ("gear", .gray)
        case .updates: ("gear.badge", .gray)
        case .startup: ("internaldrive.fill", .gray)
        case .menuBar: ("menubar.rectangle", .gray)
        case .cards: ("arrow.down.circle.fill", .blue)
        case .drivers: ("puzzlepiece.extension.fill", .purple)
        case .usbInstaller: ("externaldrive.badge.plus", .green)
        case .help: ("questionmark", .blue)
        case .question(let title):
            model.questions.first { $0.title == title }.map { ($0.symbol, $0.color) } ?? ("questionmark", .blue)
        }
    }
}

struct Found: Identifiable {
    var id: String { "\(page) \(thing)" }
    let thing: String
    let page: Page
}

extension PCModel {
    /// The sidebar, group by group. The first group is what's really in this PC.
    var sidebar: [[Page]] {
        [parts.filter { $0.name != "Processor" }.map { .part($0.name) } + [.performance],
         [.general] + (can(.driversPage) ? [.drivers] : []) + [.usbInstaller],
         [.help]]
    }
}

struct RootView: View {
    @Environment(PCModel.self) private var model
    @State private var search = ""

    var body: some View {
        @Bindable var model = model
        NavigationSplitView {
            Sidebar(search: search)
                .toolbar(removing: .sidebarToggle)
                .searchable(text: $search, placement: .sidebar, prompt: "Search")
                .navigationSplitViewColumnWidth(min: Look.sidebar, ideal: Look.sidebar, max: Look.sidebar)
        } detail: {
            content
                .formStyle(.grouped)
                .id(model.page)
                .navigationTitle(model.page.title)
                .toolbar {
                    ToolbarItemGroup(placement: .navigation) {
                        Button("Back", systemImage: "chevron.left") { model.stepBack() }.disabled(model.before.isEmpty)
                        Button("Forward", systemImage: "chevron.right") { model.stepForward() }.disabled(model.after.isEmpty)
                    }
                }
        }
        .frame(width: Look.window)
        .frame(minHeight: Look.shortest, maxHeight: .infinity)
        .alert("“\(model.notAdded?.file ?? "")” wasn't added", isPresented: Binding { model.notAdded != nil } set: { if !$0 { model.notAdded = nil } }) {
            Button("OK") {}
        } message: {
            Text("\(model.notAdded?.why ?? "") Nothing was changed.")
        }
        .alert("Restart into \(model.restartInto ?? "")?", isPresented: Binding { model.restartInto != nil } set: { if !$0 { model.restartInto = nil } }) {
            Button("Restart") { if let system = model.restartInto { model.restart(into: system) } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Save your work first. Next time, this PC starts the way it usually does.")
        }
        .alert("That didn't work", isPresented: Binding { model.facts.startProblem != nil } set: { if !$0 { model.facts.startProblem = nil } }) {
            Button("OK") {}
        } message: {
            Text(model.facts.startProblem ?? "")
        }
    }

    @ViewBuilder private var content: some View {
        switch model.page {
        case .yourPC: YourPCPage()
        case .part(let name): if let part = model.part(name) { PartPage(part: part) }
        case .performance: PerformancePage()
        case .general: GeneralPage()
        case .updates: UpdatesPage()
        case .startup: StartupPage()
        case .menuBar: MenuBarPage()
        case .drivers: DriversPage()
        case .cards: CardsPage()
        case .usbInstaller: USBInstallerPage()
        case .help: HelpPage()
        case .question(let title): QuestionPage(title: title)
        }
    }
}

private struct Sidebar: View {
    @Environment(PCModel.self) private var model
    let search: String

    private var found: [Found] { model.found(search) }

    var body: some View {
        List(selection: Binding<Page?> { model.page.row } set: { if let page = $0 { model.go(page) } }) {
            if search.isEmpty {
                Section {
                    you.tag(Page.yourPC)
                    status
                    ForEach(model.notices) { notice in
                        Button { model.go(notice.page) } label: {
                            HStack {
                                Text(notice.title)
                                Spacer()
                                Text("\(notice.count)").font(.caption2.weight(.medium)).monospacedDigit().foregroundStyle(.white)
                                    .frame(width: 18, height: 18).background(.red, in: .circle)
                                    .accessibilityLabel("Needs you")
                            }
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .padding(.vertical, 4)
                    }
                }
                ForEach(model.sidebar, id: \.self) { group in
                    Section { ForEach(group) { row($0) } }
                }
            } else if found.isEmpty {
                Text("No Results").foregroundStyle(.secondary).frame(maxWidth: .infinity)
            } else {
                ForEach(found) { result($0) }
            }
        }
    }

    private var you: some View {
        HStack(spacing: 8) {
            Image(model.kind.smallPicture).resizable().scaledToFit().frame(width: 36, height: 31).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(model.shortName).fontWeight(.semibold).lineLimit(1)
                if !model.underName.isEmpty { Text(model.underName).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
            }
        }
        .padding(.vertical, 3)
    }

    @ViewBuilder private var status: some View {
        if model.situation == .loading {
            HStack { Text(model.headline); Spacer(); ProgressView().controlSize(.small) }.foregroundStyle(.secondary).selectionDisabled()
        } else if model.situation == .offline {
            HStack { Text(model.headline); Spacer(); Image(systemName: "wifi.slash") }.foregroundStyle(.secondary).selectionDisabled()
        }
    }

    private func result(_ found: Found) -> some View {
        let icon = found.page.icon(model)
        return Button { model.go(found.page) } label: {
            HStack(alignment: .top, spacing: 7) {
                Tile(symbol: icon.symbol, color: icon.color)
                VStack(alignment: .leading, spacing: 1) {
                    Text(found.thing)
                    if let path = found.page.path(to: found.thing) { Text(path).font(.subheadline).foregroundStyle(.secondary) }
                }
                Spacer(minLength: 0)
            }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .padding(.vertical, 2)
    }

    private func row(_ page: Page) -> some View {
        let icon = page.icon(model)
        return HStack(spacing: 7) {
            Tile(symbol: icon.symbol, color: icon.color)
            Text(page.title).lineLimit(1)
            Spacer(minLength: 0)
        }
        .contentShape(.rect)
        .tag(page)
        // a click on the lit row leads back to its first page, as in System Settings
        .simultaneousGesture(TapGesture().onEnded { model.go(page) })
    }
}

#if DEBUG
#Preview { RootView().environment(PCModel.preview).environment(PerformanceLog()) }
#endif
