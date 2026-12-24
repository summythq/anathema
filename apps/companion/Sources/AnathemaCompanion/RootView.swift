import SwiftUI
import AnathemaKit
import AnathemaUI

struct RootView: View {
    @Environment(CompanionModel.self) private var model
    @Environment(\.isSnapshot) private var snapshot
    /// Off for snapshots: nothing should run behind the renderer.
    var autoload = true

    var body: some View {
        @Bindable var model = model
        ZStack {
            Theme.desk.ignoresSafeArea()
            if snapshot {
                // ImageRenderer cannot draw a split view, so snapshots lay out the same two columns by hand.
                HStack(alignment: .top, spacing: 0) {
                    Sidebar().frame(width: 190)
                    Detail()
                }
            } else {
                NavigationSplitView {
                    Sidebar()
                        .navigationSplitViewColumnWidth(190)
                        .toolbar(removing: .sidebarToggle)
                } detail: {
                    Detail()
                }
                .navigationSplitViewStyle(.balanced)
            }
        }
        .overlay(alignment: .bottomLeading) {
            Text("App version \(model.appVersion)").font(AppFonts.sys(12)).foregroundStyle(Theme.ink3)
                .padding(.leading, 26).padding(.bottom, 6)
                .accessibilityLabel("App version \(model.appVersion)")
        }
        .frame(minWidth: 900, minHeight: 640)
        .sheet(item: $model.attachLogs) { _ in AttachLogsView().frame(minWidth: 560, minHeight: 420) }
        .task {
            guard autoload else { return }
            await model.launch()
        }
    }
}

/// The four sections. Plain buttons inside the split view's sidebar column rather than a List: the kit's
/// square markers and fonts replace the List's own selection highlight, which cannot be restyled.
struct Sidebar: View {
    @Environment(CompanionModel.self) private var model
    @Environment(\.isSnapshot) private var snapshot

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                PixelMark(size: 26)
                Text("Anathema").sysText(17, bold: true).lineLimit(1).fixedSize()
            }
            .padding(.bottom, 18)
            ForEach(Pane.allCases) { pane in
                let selected = pane == model.section
                Button { model.section = pane } label: {
                    HStack(spacing: 10) {
                        if selected {
                            Rectangle().fill(Theme.ink).frame(width: 12, height: 12)
                        } else {
                            Rectangle().strokeBorder(Theme.ink2, lineWidth: 2).frame(width: 12, height: 12)
                        }
                        Text(pane.title).font(AppFonts.sys(14, bold: selected)).foregroundStyle(selected ? Theme.ink : Theme.ink2)
                            .lineLimit(1).fixedSize()
                        if new(pane) {
                            Text("New").font(AppFonts.sys(12, bold: true)).foregroundStyle(Theme.paper)
                                .padding(.horizontal, 4).padding(.vertical, 1).background(Theme.ink).fixedSize()
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.vertical, 6)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .keyboardShortcut(KeyEquivalent(Character(String(pane.rawValue + 1))), modifiers: .command)
                .accessibilityLabel(new(pane) ? "\(pane.title), something new" : pane.title)
                .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
            }
            Spacer()
        }
        .padding(.top, snapshot ? 40 : 12).padding(.leading, 26).padding(.trailing, 14).padding(.bottom, 22)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Theme.desk)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Sections")
    }
}

extension Sidebar {
    private func new(_ pane: Pane) -> Bool { pane == .updates && model.somethingNew }
}

/// The statement above the window and the window itself.
struct Detail: View {
    @Environment(CompanionModel.self) private var model
    @Environment(\.isSnapshot) private var snapshot

    var body: some View {
        VStack(alignment: .trailing, spacing: 14) {
            Text(model.section.statement)
                .voice(48).lineLimit(1).minimumScaleFactor(0.6)
                .padding(.trailing, 4)
                .accessibilityHidden(true)
            WindowPanel(title: model.section.title) {
                SectionBody()
                    .padding(.horizontal, 22).padding(.top, 18).padding(.bottom, 14)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            }
            .padding(.trailing, Theme.drop).padding(.bottom, Theme.drop)
        }
        .padding(.top, snapshot ? 40 : 12).padding(.trailing, 26).padding(.bottom, 22)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Theme.desk)
    }
}

struct SectionBody: View {
    @Environment(CompanionModel.self) private var model

    var body: some View {
        switch model.section {
        case .thisMac: ThisMacView()
        case .updates: UpdatesView()
        case .report: ReportView()
        case .links: LinksView()
        }
    }
}
