import AppKit
import SwiftUI
import AnathemaKit
import AnathemaUI

extension AppDialog: Identifiable { var id: Self { self } }

/// The content of every modal dialog (DESIGN.md 5.13 and 9.4), shown in a system sheet.
struct DialogHost: View {
    var model: InstallerModel
    var dialog: AppDialog

    var body: some View {
        DialogContent(model: model, dialog: dialog)
            .padding(32)
            .background(Theme.desk)
    }
}

struct DialogContent: View {
    var model: InstallerModel
    var dialog: AppDialog

    var body: some View {
        switch dialog {
        case .limitations:
            DialogPanel(title: Texts.limitationsTitle) {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(limits, id: \.self) { item in
                        HStack(alignment: .firstTextBaseline, spacing: 0) {
                            Rectangle().fill(Theme.ink).frame(width: 7, height: 7).offset(y: -4).frame(width: 22, alignment: .leading)
                            Text(item).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
                Notice(Texts.limitationsWarning)
            } buttons: {
                SysButton(title: Texts.close, kind: .primary, returnKey: true) { model.dialog = nil }
            }
        case .addHardware:
            DialogPanel(title: Texts.addMyHardware) {
                Text(Texts.addHardwareBody).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                Text(Texts.addHardwareNote).voice(.small, color: Theme.muted).fixedSize(horizontal: false, vertical: true)
            } buttons: {
                SysButton(title: Texts.cancel, escapeKey: true) { model.dialog = nil }
                SysButton(title: Texts.openDraft, kind: .primary, returnKey: true) { model.dialog = nil; model.openAddHardware() }
            }
        case .stopBuilding:
            DialogPanel(title: Texts.stopBuildingTitle) {
                Text(Texts.stopBuildingBody).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            } buttons: {
                SysButton(title: Texts.stopBuild) { model.stopBuildAndQuit() }
                SysButton(title: Texts.keepBuilding, kind: .primary, returnKey: true) { model.dialog = nil }
            }
        case .keepWriting:
            DialogPanel(title: Texts.keepWritingTitle) {
                Text(Texts.keepWritingBody).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            } buttons: {
                SysButton(title: Texts.keepWriting, kind: .primary, returnKey: true) { model.dialog = nil }
            }
        case .licenses:
            DialogPanel(title: Texts.licenses, width: 700) {
                Text(Texts.licensesLead).voice(.body, color: Theme.ink2)
                LicensesBox(text: Licenses.text(resources: Bundle.main.resourceURL))
            } buttons: {
                SysButton(title: Texts.close, kind: .primary, escapeKey: true) { model.dialog = nil }
            }
        case .latestVersion:
            DialogPanel(title: "Anathema") {
                Text(Texts.latestVersion).voice(.body, color: Theme.ink2)
            } buttons: {
                SysButton(title: Texts.close, kind: .primary, returnKey: true) { model.dialog = nil }
            }
        }
    }

    /// Limitations from the core or the hardware database, or the shared list when there are none.
    private var limits: [String] {
        model.limitations.isEmpty ? Texts.limitationsFallback : model.limitations.map(\.text)
    }
}

/// Plain, selectable machine text in a system text view. ImageRenderer cannot draw one, so snapshots use `Text`.
struct LicensesBox: View {
    var text: String
    @Environment(\.isSnapshot) private var snapshot

    var body: some View {
        Group {
            if snapshot {
                GeometryReader { geo in
                    // Only the first screenful: the whole text is taller than an image can be.
                    Text(text.prefix(4000)).font(AppFonts.mono(11)).foregroundColor(Theme.ink2)
                        .padding(12)
                        .frame(width: geo.size.width, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(height: geo.size.height, alignment: .top)
                        .clipped()
                }
            } else {
                PlainTextView(text: text)
            }
        }
        .frame(height: 320)
        .background(Theme.paper)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: 1))
    }
}

struct PlainTextView: NSViewRepresentable {
    var text: String

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        scroll.drawsBackground = false
        guard let view = scroll.documentView as? NSTextView else { return scroll }
        view.isEditable = false
        view.isRichText = false
        view.drawsBackground = false
        view.textContainerInset = NSSize(width: 8, height: 12)
        view.font = AppFonts.monoNSFont(11)
        view.textColor = NSColor(Theme.ink2)
        view.string = text
        view.setAccessibilityLabel(Texts.licenses)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {}
}
