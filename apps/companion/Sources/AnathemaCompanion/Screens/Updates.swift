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
                if let notice = model.notice {
                    HazardBox {
                        Text(notice).sysText(14, bold: true).fixedSize(horizontal: false, vertical: true)
                    }
                }
                if model.install == .idle { check } else { installing }
                // the offer may be gone (not checked, or withdrawn) while a build is still wanted
                if model.buildOffer == nil && model.wantedBuild != nil { WantedBuild() }
                if model.canUndo && !model.needsAdmin && !model.install.busy { undo }
                if model.appChecker != nil && !model.appLeads { appSection }
                if model.driversEnabled && model.driversChecker != nil { DriversSection() }
                Toggle(isOn: $model.autoCheck) {
                    Text("Check for updates automatically").font(AppFonts.sys(15, bold: true)).foregroundStyle(Theme.ink)
                }
                .toggleStyle(CheckboxStyle())
                Text("Anathema checks GitHub for new versions \(model.autoCheck ? "once a day and when it opens, and tells you once about each" : "only when you press Check now"). GitHub can see your IP address. Nothing about you or this Mac is sent. The update itself downloads only when you press Install update or Update the app.\(model.driversEnabled ? " Drivers download only when you press Add drivers. GitHub can see which drivers you download." : "")")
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
        // seen here, so the daily check does not bring it up again
        .onChange(of: model.offers, initial: true) { _, offers in model.prefs.tell(offers) }
        .confirmationDialog("Go back to Anathema \(model.undoVersion ?? "the previous version")?", isPresented: $confirmUndo, titleVisibility: .visible) {
            Button("Undo update") { Task { await model.undoLastUpdate() } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Your files are not touched. Your Mac needs to restart to finish.")
        }
    }

    private var undo: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Something wrong with the latest update?").voice(18, color: Theme.ink2)
            SysButton(title: "Undo last update") { confirmUndo = true }
        }
    }

    // MARK: the result of the check

    @ViewBuilder private var check: some View {
        switch model.update {
        case .available where model.buildOffer != nil:
            BuildOffer()
        case .available(let u):
            Text("A system update is available.").voice(23).accessibilityAddTraits(.isHeader)
            Text(versionLine(u)).sysText(14, bold: true)
            if let notes = model.manifest.flatMap({ $0.notes.isEmpty ? nil : $0.notes }) ?? u.notes {
                Text(notes).voice(19, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            }
            if model.needsAdmin {
                adminOnly
                SysButton(title: "Check now") { Task { await model.checkForUpdates(manual: true) } }
            } else if model.services != nil && u.assets != nil {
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
        case .upToDate where model.appLeads:
            Text("A new version of the Anathema app is ready.").voice(23).accessibilityAddTraits(.isHeader)
            appState
            Text("The rest of Anathema is up to date.").voice(18, color: Theme.ink2)
            SysButton(title: "Check now") { Task { await model.checkForUpdates(manual: true) } }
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

    private var adminOnly: some View {
        Text("Only an administrator of this Mac can install it. Ask them to log in and open Updates in Anathema.")
            .sysText(14, bold: true).fixedSize(horizontal: false, vertical: true)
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
        if let held = model.info.install?.heldNote { parts.append(held) }
        if let t = model.lastChecked { parts.append("Last checked \(UpdateText.time(t)).") }
        return parts.isEmpty ? nil : parts.joined(separator: " ")
    }

    // MARK: the app itself

    private var appSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Anathema app").sysText(14, bold: true).accessibilityAddTraits(.isHeader)
            appState
        }
    }

    @ViewBuilder private var appState: some View {
        switch model.appInstall {
        case .idle:
            appCheck
        case .preparing:
            Text("Getting ready\u{2026}").voice(19)
        case .needsApproval:
            Text("macOS asks you to approve installing updates once. Open System Settings, find Anathema under Login Items, switch it on, then press Continue.")
                .voice(19, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            HStack {
                SysButton(title: "Open System Settings") { model.openApprovalSettings() }
                SysButton(title: "Continue") { Task { await model.installAppUpdate() } }
                SysButton(title: "Not now") { model.appInstall = .idle }
            }
        case .downloading(let done, let total):
            Text("Downloading the new app\u{2026}").voice(19)
            progress(total > 0 ? Double(done) / Double(total) : 0, label: "Download")
            Text("\(Safety.formatSize(done)) of \(Safety.formatSize(total))").sysText(13, color: Theme.ink2)
        case .verifying:
            Text("Checking that the new app is genuine\u{2026}").voice(19)
            progress(1, label: "Verifying")
        case .installing(let step, let fraction):
            Text("Updating the app\u{2026}").voice(19)
            progress(fraction, label: "Install")
            Text("\(UpdateText.appStep(step)). Keep your Mac on until this finishes.").sysText(13, color: Theme.ink2)
        case .relaunching:
            Text("Opening the new version\u{2026}").voice(19)
        case .failed(let f):
            VStack(alignment: .leading, spacing: 10) {
                HazardBox {
                    Text(f.message).sysText(14, bold: true)
                    Text(f.todo).voice(18)
                }
                if !model.appRetryHeld {
                    SysButton(title: "Try again") { Task { await model.tryAppUpdateAgain() } }
                }
                DetailsDisclosure(lines: f.details.components(separatedBy: "\n"), expanded: false)
            }
        }
    }

    @ViewBuilder private var appCheck: some View {
        switch model.appStatus {
        case .available(let u):
            Text(model.appLeads ? "Version \(u.version). You have \(model.appVersion)." : "A new version of the app is available: \(u.version).").voice(19)
            if let notes = u.notes {
                Text(notes).voice(18, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            }
            if model.needsAdmin {
                adminOnly
            } else if model.services != nil {
                Text("The app closes and opens again when it is done. Your Mac does not need to restart.")
                    .voice(18, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                SysButton(title: "Update the app", isDefault: model.appLeads) { Task { await model.installAppUpdate() } }
            }
        case .upToDate:
            Text("The app is up to date. This is version \(model.appVersion).").voice(18, color: Theme.ink2)
        case .checking:
            Text("Checking\u{2026}").voice(18, color: Theme.ink2)
        case .couldNotCheck:
            Text("Could not check for a new app right now.").voice(18, color: Theme.ink2)
        case .unchecked:
            Text("This is version \(model.appVersion) of the app.").voice(18, color: Theme.ink2)
        }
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
                SysButton(title: "Not now") { model.install = .idle }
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
