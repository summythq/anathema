import SwiftUI
import AnathemaKit
import AnathemaUI

struct ReportView: View {
    @Environment(CompanionModel.self) private var model
    @Environment(\.openURL) private var openURL
    @State private var copied = false

    private func show(_ url: URL) {
        copied = false
        model.openPage(url) { url, done in openURL(url) { done($0) } }
    }

    var body: some View {
        Scrolling {
        VStack(alignment: .leading, spacing: 14) {
            Text("Something not working? Or a part that works well? Tell us.").voice(21)
            HStack(spacing: 8) {
                SysButton(title: "Report a problem", isDefault: true) { show(model.problemURL) }
                SysButton(title: "Report my hardware") { show(model.hardwareIssueURL) }
            }
            if let link = model.unopenedLink {
                HazardBox {
                    Text("No browser here could open the page.").sysText(14, bold: true)
                    Text("Copy the link and open it on another device, or after you install a browser.").voice(18)
                    Text(link.absoluteString).machine(10).lineLimit(3).truncationMode(.tail).textSelection(.enabled)
                    HStack(spacing: 10) {
                        SysButton(title: "Copy link") { model.copyLink(link); copied = true }
                        if copied { Text("Copied.").sysText(13, color: Theme.ink2) }
                    }
                }
            }
            Text("Both open GitHub in your browser with details about this Mac filled in. GitHub receives those details when the page opens. Nothing is posted until you submit it.")
                .voice(18, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            Rectangle().fill(Theme.rule).frame(height: 1).padding(.vertical, 4)
            Text("Logs can help us find a problem. You choose which ones, and they only go into a folder on your Desktop. You attach them to your report yourself.")
                .voice(18, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            SysButton(title: "Attach logs\u{2026}") { model.prepareAttachLogs() }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.trailing, 4).padding(.bottom, 12)
        }
    }
}

/// The exact files that would be copied, each with its own checkbox.
struct AttachLogsView: View {
    @Environment(CompanionModel.self) private var model

    var body: some View {
        WindowPanel(title: "Attach logs") {
            VStack(alignment: .leading, spacing: 12) {
                Text("These files can be copied to a folder on your Desktop. Untick any you do not want to share.").voice(19)
                Scroller {
                    VStack(spacing: 0) {
                        ForEach(model.logFiles) { f in
                            LogRow(file: f, on: !model.unticked.contains(f.id)) { model.toggle(f) }
                        }
                    }
                }
                .background(Theme.white)
                .overlay(Rectangle().strokeBorder(Theme.rule, lineWidth: Theme.line))
                if let folder = model.collectedFolder {
                    Text("Done. The folder is called \(folder.lastPathComponent). Open the folder and drag its files into your report.").voice(18)
                }
                if let e = model.collectError { Text(e).sysText(13, color: Theme.blade) }
                HStack {
                    Text("Nothing is uploaded.").sysText(13, color: Theme.ink3)
                    Spacer()
                    SysButton(title: model.collectedFolder == nil ? "Cancel" : "Close", isCancel: true) { model.attachLogs = nil }
                    SysButton(title: "Copy to Desktop", isDefault: model.collectedFolder == nil) { model.collect() }
                        .disabled(model.ticked.isEmpty)
                }
            }
            .padding(22)
        }
        .padding(18)
        .background(Theme.desk)
    }
}

struct LogRow: View {
    var file: LogFile
    var on: Bool
    var toggle: () -> Void

    var body: some View {
        Toggle(isOn: Binding(get: { on }, set: { _ in toggle() })) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 10) {
                    Text(file.name).sysText(14, bold: true).lineLimit(1).truncationMode(.middle)
                    Text(Safety.formatSize(file.size)).sysText(13, color: Theme.ink2)
                }
                Text(file.location).machine(10).lineLimit(1).truncationMode(.middle)
            }
        }
        .toggleStyle(CheckboxStyle())
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 10).padding(.vertical, 8)
        .overlay(alignment: .bottom) { Rectangle().fill(Theme.rule).frame(height: 1) }
        .accessibilityLabel("\(file.name), \(Safety.formatSize(file.size)), in \(file.location)")
        .accessibilityValue(on ? "included" : "not included")
    }
}
