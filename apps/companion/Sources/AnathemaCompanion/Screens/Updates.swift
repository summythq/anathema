import SwiftUI
import AnathemaKit
import AnathemaUI

struct UpdatesView: View {
    @Environment(CompanionModel.self) private var model
    @Environment(\.openURL) private var openURL
    @State private var confirmUndo = false

    var body: some View {
        @Bindable var model = model
        Scrolling {
            VStack(alignment: .leading, spacing: 14) {
                if model.install == .idle { check } else { installing }
                if model.canUndo && !model.install.busy { undo }
                Toggle(isOn: $model.autoCheck) {
                    Text("Check for updates automatically").font(AppFonts.sys(15, bold: true)).foregroundStyle(Theme.ink)
                }
                .toggleStyle(CheckboxStyle())
                Text("When this is on, Anathema asks GitHub once when it opens whether a new version exists. GitHub can see your IP address, like any website you visit. Nothing else is sent: no name, no list of your hardware, no identifier. Files are only downloaded when you press Install update.")
                    .voice(18, color: Theme.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                if !model.autoCheck {
                    HazardBox {
                        Text("You will miss fixes.").sysText(14, bold: true)
                        Text("Automatic checks are off. You can still press Check now whenever you like.").voice(18)
                    }
                }
            }
            .padding(.trailing, 4).padding(.bottom, 12)
        }
    }

    private var undo: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Something wrong with the latest update?").voice(18, color: Theme.ink2)
            // inline, not .confirmationDialog: m27aot gets that call's stacked generic arguments wrong and the app crashes
            if confirmUndo {
                HazardBox {
                    Text("Go back to Anathema \(model.undoVersion ?? "the previous version")?").sysText(14, bold: true)
                    Text("Your files are not touched. Your Mac needs to restart to finish.").voice(18)
                    HStack {
                        SysButton(title: "Undo update") { confirmUndo = false; Task { await model.undoLastUpdate() } }
                        SysButton(title: "Cancel") { confirmUndo = false }
                    }
                }
            } else {
                SysButton(title: "Undo last update") { confirmUndo = true }
            }
        }
    }

    // MARK: the result of the check

    @ViewBuilder private var check: some View {
        switch model.update {
        case .available(let u):
            Text("A new version of Anathema is available.").voice(23).accessibilityAddTraits(.isHeader)
            Text(versionLine(u)).sysText(14, bold: true)
            if let notes = model.manifest.flatMap({ $0.notes.isEmpty ? nil : $0.notes }) ?? u.notes {
                Text(notes).voice(19, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            }
            if model.services != nil && u.assets != nil {
                Text("Your Mac needs to restart to finish. The previous version is kept, so you can undo it.")
                    .voice(18, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                HStack {
                    SysButton(title: "Install update", isDefault: true) { Task { await model.installUpdate() } }
                    SysButton(title: "Check now") { Task { await model.checkForUpdates(manual: true) } }
                }
            } else {
                HStack {
                    SysButton(title: "Open the update page", isDefault: true) { openURL(model.releasePageURL) }
                    SysButton(title: "Check now") { Task { await model.checkForUpdates(manual: true) } }
                }
            }
        case .upToDate:
            Text("You are up to date.").voice(23).accessibilityAddTraits(.isHeader)
            if let line = upToDateLine { Text(line).voice(19, color: Theme.ink2).fixedSize(horizontal: false, vertical: true) }
            SysButton(title: "Check now", isDefault: true) { Task { await model.checkForUpdates(manual: true) } }
        case .checking:
            Text("Checking\u{2026}").voice(23)
        case .couldNotCheck:
            Text("Could not check right now.").voice(23).accessibilityAddTraits(.isHeader)
            Text("Check your internet connection and try again.").voice(19, color: Theme.ink2)
            SysButton(title: "Check now", isDefault: true) { Task { await model.checkForUpdates(manual: true) } }
        case .unchecked:
            Text(model.autoCheck ? "Not checked yet." : "Automatic checks are off.").voice(23).accessibilityAddTraits(.isHeader)
            SysButton(title: "Check now", isDefault: true) { Task { await model.checkForUpdates(manual: true) } }
        }
    }

    private func versionLine(_ u: AvailableUpdate) -> String {
        var parts = ["Version \(u.version)"]
        if let m = model.manifest {
            if !m.released.isEmpty { parts.append(UpdateText.released(m.released)) }
            parts.append("\(Safety.formatSize(m.totalSize)) to download")
        }
        return parts.joined(separator: "  \u{00B7}  ")
    }

    private var upToDateLine: String? {
        var parts: [String] = []
        if let i = model.info.install { parts.append("Anathema \(i.systemText) is installed.") }
        if let t = model.lastChecked { parts.append("Last checked \(UpdateText.time(t)).") }
        return parts.isEmpty ? nil : parts.joined(separator: " ")
    }

    // MARK: install and undo

    @ViewBuilder private var installing: some View {
        switch model.install {
        case .idle:
            EmptyView()
        case .preparing:
            Text("Getting ready\u{2026}").voice(23).accessibilityAddTraits(.isHeader)
        case .needsApproval:
            Text("One more step: allow Anathema to install updates.").voice(23).accessibilityAddTraits(.isHeader)
            Text("macOS asks you to approve this once. Open System Settings, find Anathema under Login Items, and switch it on. Then come back and press Continue.")
                .voice(19, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            HStack {
                SysButton(title: "Open System Settings", isDefault: true) { model.openApprovalSettings() }
                SysButton(title: "Continue") { Task { await model.installUpdate() } }
            }
        case .downloading(let done, let total):
            Text("Downloading the update\u{2026}").voice(23).accessibilityAddTraits(.isHeader)
            progress(total > 0 ? Double(done) / Double(total) : 0, label: "Download")
            Text("\(Safety.formatSize(done)) of \(Safety.formatSize(total))").sysText(13, color: Theme.ink2)
        case .verifying:
            Text("Checking that the update is genuine\u{2026}").voice(23).accessibilityAddTraits(.isHeader)
            progress(1, label: "Verifying")
            Text("Every file is checked against the Anathema signature before anything is installed.").sysText(13, color: Theme.ink2)
        case .installing(let step, let fraction):
            Text("Installing the update\u{2026}").voice(23).accessibilityAddTraits(.isHeader)
            progress(fraction, label: "Install")
            Text("\(UpdateText.step(step)). Keep your Mac on until this finishes.").sysText(13, color: Theme.ink2)
        case .rollingBack(let step, let fraction):
            Text("Going back to the previous version\u{2026}").voice(23).accessibilityAddTraits(.isHeader)
            progress(fraction, label: "Undo")
            Text("\(UpdateText.step(step)). Keep your Mac on until this finishes.").sysText(13, color: Theme.ink2)
        case .installed(let version):
            Text("Anathema \(version) is installed.").voice(23).accessibilityAddTraits(.isHeader)
            restart("Restart your Mac to start using it.")
        case .rolledBack:
            Text("The previous version is back.").voice(23).accessibilityAddTraits(.isHeader)
            restart("Restart your Mac to start using it.")
        case .failed(let f):
            VStack(alignment: .leading, spacing: 10) {
                HazardBox {
                    Text(f.message).sysText(14, bold: true)
                    Text(f.todo).voice(18)
                }
                SysButton(title: "Try again", isDefault: true) { Task { await model.tryAgain() } }
                DetailsDisclosure(lines: f.details.components(separatedBy: "\n"), expanded: model.openDetails == "update")
            }
        }
    }

    private func progress(_ fraction: Double, label: String) -> some View {
        HardProgressBar(fraction: fraction, label: label).frame(maxWidth: 520)
    }

    @ViewBuilder private func restart(_ line: String) -> some View {
        Text(line).voice(19, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
        SysButton(title: "Restart now", isDefault: true) { model.restartNow() }
        if model.restartFailed {
            Text("Your Mac did not accept the restart. Choose Restart from the Apple menu instead.").sysText(13, bold: true)
        }
    }
}
