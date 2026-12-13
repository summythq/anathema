import SwiftUI
import AnathemaKit
import AnathemaUI

struct RootView: View {
    @ObservedObject var model: CompanionModel
    /// Off for snapshots: nothing should run behind the renderer.
    var autoload = true

    var body: some View {
        ZStack {
            Theme.desk.ignoresSafeArea()
            HStack(alignment: .top, spacing: 26) {
                Sidebar(model: model).frame(width: 150)
                VStack(alignment: .trailing, spacing: 14) {
                    Text(model.section.statement)
                        .voice(48).lineLimit(1).minimumScaleFactor(0.6)
                        .padding(.trailing, 4)
                        .accessibilityHidden(true)
                    WindowPanel(title: model.section.title) {
                        SectionBody(model: model)
                            .padding(.horizontal, 22).padding(.top, 18).padding(.bottom, 14)
                            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    }
                    .padding(.trailing, Theme.drop).padding(.bottom, Theme.drop)
                }
            }
            .padding(.top, 40).padding(.leading, 26).padding(.trailing, 26).padding(.bottom, 22)
        }
        .overlay(alignment: .bottomLeading) {
            Text("Anathema \(model.appVersion)").font(AppFonts.sys(12)).foregroundColor(Theme.ink3)
                .padding(.leading, 26).padding(.bottom, 6)
                .accessibilityLabel("Anathema version \(model.appVersion)")
        }
        .frame(minWidth: 760, minHeight: 560)
        .sheet(isPresented: $model.showAttachLogs) { AttachLogsView(model: model).frame(minWidth: 560, minHeight: 420) }
        .task {
            guard autoload else { return }
            await model.launch()
        }
    }
}

/// The four sections. Unlike the installer's steps, these are real buttons.
struct Sidebar: View {
    @ObservedObject var model: CompanionModel

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                PixelMark(size: 26)
                Text("Anathema").sysText(17, bold: true)
            }
            .padding(.bottom, 18)
            ForEach(Pane.allCases) { s in
                Button { model.section = s } label: {
                    HStack(spacing: 10) {
                        if s == model.section {
                            Rectangle().fill(Theme.ink).frame(width: 12, height: 12)
                        } else {
                            Rectangle().strokeBorder(Theme.ink2, lineWidth: 2).frame(width: 12, height: 12)
                        }
                        Text(s.title).font(AppFonts.sys(14, bold: s == model.section)).foregroundColor(s == model.section ? Theme.ink : Theme.ink2)
                        Spacer(minLength: 0)
                    }
                    .padding(.vertical, 6)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .keyboardShortcut(KeyEquivalent(Character(String(s.rawValue + 1))), modifiers: .command)
                .accessibilityLabel(s.title)
                .accessibilityAddTraits(s == model.section ? [.isButton, .isSelected] : .isButton)
            }
            Spacer()
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Sections")
    }
}

struct SectionBody: View {
    @ObservedObject var model: CompanionModel

    var body: some View {
        switch model.section {
        case .thisMac: ThisMacView(model: model)
        case .updates: UpdatesView(model: model)
        case .report: ReportView(model: model)
        case .links: LinksView(model: model)
        }
    }
}
