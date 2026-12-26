import SwiftUI
import AnathemaKit
import AnathemaUI

struct ReportView: View {
    @Environment(CompanionModel.self) private var model
    @Environment(\.openURL) private var openURL
    @State private var copied = false
    @Environment(\.isSnapshot) private var snapshot

    private func show(_ url: URL) {
        copied = false
        model.openPage(url) { url, done in openURL(url, completion: done) }
    }

    var body: some View {
        Scrolling {
        VStack(alignment: .leading, spacing: 14) {
            Text("Something not working? Or a part that works well? Tell us.").voice(21)
            hardwareReport
            Rectangle().fill(Theme.rule).frame(height: 1).padding(.vertical, 4)
            logs
            Rectangle().fill(Theme.rule).frame(height: 1).padding(.vertical, 4)
            Text("Report on GitHub").sysText(14, bold: true)
            HStack(spacing: 8) {
                SysButton(title: "Report a problem") { show(model.problemURL) }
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
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.trailing, 4).padding(.bottom, 12)
        }
    }
}

extension ReportView {
    @ViewBuilder var logs: some View {
        Text("Logs").sysText(14, bold: true)
        Text("A zip file with the start log, the install log and the crash reports of the last seven days. You see the list before it is saved.")
            .voice(18, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
        SysButton(title: model.collectingLogs ? "Collecting\u{2026}" : "Collect logs\u{2026}") { Task { await model.collectLogs() } }
            .disabled(model.collectingLogs)
    }

    @ViewBuilder var hardwareReport: some View {
        Text("Hardware report").sysText(14, bold: true)
        Text("Everything we ask for about your PC, in one text. No serial numbers, names or addresses. Read it, then copy it or save it.")
            .voice(18, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
        SysButton(title: model.report == nil ? "Make hardware report" : "Make it again", isDefault: model.report == nil) {
            Task { await model.makeReport() }
        }
        if let text = model.report {
            TextBox(text: text, height: 240)
            HStack(spacing: 8) {
                SysButton(title: "Copy", isDefault: true) { model.copyReport() }
                SysButton(title: "Save to Desktop") { model.saveReport() }
                if model.reportCopied { Text("Copied.").sysText(13, color: Theme.ink2) }
                if let url = model.reportSaved { Text("Saved as \(url.lastPathComponent).").sysText(13, color: Theme.ink2).lineLimit(1) }
            }
            if let e = model.reportError { Text(e).sysText(13, color: Theme.blade) }
        }
    }
}

/// Everything that would go into the zip, each file readable first.
struct LogSheetView: View {
    var bundle: LogBundle
    @Environment(CompanionModel.self) private var model

    var body: some View {
        WindowPanel(title: "Logs") {
            VStack(alignment: .leading, spacing: 12) {
                if let item = bundle.items.first(where: { $0.name == model.openLog }) {
                    Text(item.name).sysText(14, bold: true)
                    TextBox(text: item.text, height: 320)
                    HStack {
                        Spacer()
                        SysButton(title: "Back to the list", isDefault: true, isCancel: true) { model.openLog = nil }
                    }
                } else {
                    list
                }
            }
            .padding(22)
        }
        .padding(18)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(Theme.desk)
    }

    @ViewBuilder private var list: some View {
        Text("This is what goes into the zip file. Names, addresses and serial numbers are taken out. Open any file to check it.").voice(19)
            .fixedSize(horizontal: false, vertical: true)
        Scroller {
            VStack(spacing: 0) {
                ForEach(bundle.items) { item in
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(item.what).sysText(14, bold: true)
                            Text("\(item.name), \(Int64(item.size).formatted(.byteCount(style: .file)))").machine(10).lineLimit(1).truncationMode(.middle)
                        }
                        Spacer(minLength: 8)
                        SysButton(title: "Read") { model.openLog = item.name }
                            .accessibilityLabel("Read \(item.name)")
                    }
                    .padding(.horizontal, 10).padding(.vertical, 8)
                    .overlay(alignment: .bottom) { Rectangle().fill(Theme.rule).frame(height: 1) }
                }
                ForEach(bundle.missing, id: \.self) { line in
                    Text(line).sysText(13, color: Theme.ink2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 10).padding(.vertical, 8)
                }
            }
        }
        .background(Theme.white)
        .overlay(Rectangle().strokeBorder(Theme.rule, lineWidth: Theme.line))
        if let url = model.logSaved { Text("Saved as \(url.lastPathComponent) on your Desktop.").voice(18) }
        if let e = model.logError { Text(e).sysText(13, color: Theme.blade) }
        HStack {
            Text("Nothing is uploaded.").sysText(13, color: Theme.ink3)
            Spacer()
            SysButton(title: "Close", isCancel: true) { model.logSheet = nil }
            SysButton(title: "Save zip to Desktop", isDefault: model.logSaved == nil) { model.saveLogs() }
        }
    }
}
