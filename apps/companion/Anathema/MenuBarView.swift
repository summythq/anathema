import Metal
import SwiftUI

/// The icon in the menu bar, with a number next to it if a person wants one.
struct MenuBarLabel: View {
    /// The mark, and a narrow symbol: every point counts on a small screen.
    static let symbol = "slash.circle"
    /// What the window does as it opens, for a start that has none: the update check, and telling the update helper
    /// that the app started.
    var load: () async -> Void = {}
    @AppStorage("menuBarNumber") private var shows = MenuBarNumber.Shows.nothing
    @State private var number = MenuBarNumber()
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        HStack {
            Image(systemName: Self.symbol)
            if !number.text.isEmpty { Text(number.text) }
        }
        .accessibilityLabel("Anathema \(number.text)")
        .task(id: shows) { await number.run(shows) }
        .task(id: MainWindow.shared.startedQuietly) { if MainWindow.shared.startedQuietly { await load() } }
        // there while the window isn't, so that opening the app again can open one
        .onAppear { MainWindow.shared.open = openWindow }
    }
}

/// What opens from it: how the PC is doing, and the things people do often, without opening the window.
struct MenuBarView: View {
    @Environment(PCModel.self) private var model
    @Environment(PerformanceLog.self) private var log
    @Environment(\.openWindow) private var openWindow
    @Environment(\.dismiss) private var dismiss
    @AppStorage("menuLoad") private var showLoad = true
    @AppStorage("menuRestart") private var showRestart = true
    @AppStorage("menuSaves") private var showSaves = true
    @State private var live = LiveLoad()
    @State private var done: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Image(model.kind.smallPicture).resizable().scaledToFit().frame(width: 40, height: 34).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(model.name).font(.headline)
                    Text(model.headline).font(.subheadline).foregroundStyle(.secondary)
                }
                Spacer()
                if model.broken != nil && model.can(.fix) { FixButton { model.situation = .fine }.buttonStyle(.borderedProminent) }
            }

            if showLoad {
                VStack(spacing: 8) {
                    bar("Processor", live.now?.processor, .blue)
                    bar("Memory", live.now.map { Double($0.memoryUsed) / Double(LoadReader.memoryTotal) }, .green)
                    if let graphics = live.now?.graphics { bar("Graphics", graphics, .purple) }
                }
                .padding(10)
                .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 10, style: .continuous))
                .task { await live.run() }
            }

            VStack(spacing: 0) {
                if !model.updates.isEmpty && model.can(.update) {
                    action(model.updates.count == 1 ? "Install 1 Update…" : "Install \(model.updates.count) Updates…", "arrow.down.circle") { open(.updates) }
                }
                if let driver = model.driverOnTrial, driver.state == .trying { action("Keep “\(driver.file.name)”?", "puzzlepiece.extension") { open(.drivers) } }
                if log.on { action("My PC Just Got Slow", "gauge.with.needle", said: "Marked in the log") { log.mark() } }
                if showSaves && model.can(.goBack) {
                    action("Save How My Mac Is Now", "square.and.arrow.down", said: "Saved") { model.saveNow() }
                    if !model.saves.isEmpty { action("Go Back to a Save…", "arrow.uturn.backward") { open(.updates) } }
                }
                if showRestart && model.can(.restartInto) {
                    ForEach(model.otherSystems, id: \.self) { system in
                        action("Restart into \(system)…", "power") { open(model.page); model.restartInto = system }
                    }
                }
            }

            Divider()
            HStack {
                Button("Open Anathema") { open(model.page) }.buttonStyle(.borderedProminent)
                Spacer()
                Button("Menu Bar Settings", systemImage: "gearshape") { open(.menuBar) }.labelStyle(.iconOnly)
                Button("Quit Anathema", systemImage: "xmark.circle") { log.write(); NSApp.terminate(nil) }.labelStyle(.iconOnly)
                    .help("Quit Anathema\(log.on ? ". The performance log stops until you open it again." : "")")
            }
        }
        .padding(14)
        .frame(width: 290)
        .modifier(SolidPanel(on: Self.plain))
    }

    private static let plain = MTLCreateSystemDefaultDevice() == nil

    private func bar(_ title: String, _ part: Double?, _ color: Color) -> some View {
        VStack(spacing: 3) {
            HStack { Text(title); Spacer(); Text(part.map { "\(Int(($0 * 100).rounded()))%" } ?? "…").monospacedDigit().foregroundStyle(.secondary) }
                .font(.subheadline)
            ProgressView(value: part ?? 0).tint(color).accessibilityHidden(true)
        }
    }

    /// `said` shows for a moment instead of the title, for things that happen without a window.
    private func action(_ title: String, _ symbol: String, said: String? = nil, _ act: @escaping () -> Void) -> some View {
        Button {
            act()
            guard let said else { return }
            done = title
            AccessibilityNotification.Announcement(said).post()
            Task { try? await Task.sleep(for: .seconds(2)); done = nil }
        } label: {
            Label(done == title ? said ?? title : title, systemImage: done == title ? "checkmark" : symbol)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .buttonStyle(MenuRow())
    }

    private func open(_ page: Page) {
        model.go(page)
        MainWindow.shared.open = openWindow
        MainWindow.shared.show()
        dismiss()
    }
}

/// Lights up under the pointer, as rows in Apple's own menu bar panels do.
private struct MenuRow: ButtonStyle {
    @State private var over = false
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, 8).padding(.vertical, 6)
            .background(over ? AnyShapeStyle(.quaternary) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 7, style: .continuous))
            .contentShape(.rect)
            .opacity(configuration.isPressed ? 0.6 : 1)
            .onHover { over = $0 }
    }
}

/// Without graphics acceleration macOS draws neither the see-through panel's text nor its see-through colours, so
/// there the panel is solid and writes in plain ones. With acceleration this changes nothing.
private struct SolidPanel: ViewModifier {
    let on: Bool
    @Environment(\.colorScheme) private var scheme

    func body(content: Content) -> some View {
        if on {
            content
                .foregroundStyle(scheme == .dark ? Color(white: 0.92) : Color(white: 0.11))
                .background(Color(nsColor: .windowBackgroundColor))
        } else {
            content
        }
    }
}
