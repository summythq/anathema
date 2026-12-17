import SwiftUI
import AnathemaKit
import AnathemaUI

/// Drivers that fit this PC. Shown only when the feature is switched on.
struct DriversSection: View {
    @Environment(CompanionModel.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Drivers").sysText(14, bold: true).accessibilityAddTraits(.isHeader)
            if case .idle = model.driversPhase {
                status
            } else {
                HandoffView(phase: model.driversPhase, ready: "Open Anathema Installer to finish adding these drivers.",
                            approved: { await model.continueDrivers() }, reset: { model.resetDrivers() },
                            again: { await model.retryDrivers() })
                if model.driversPhase == .ready {
                    SysButton(title: "Remove the downloaded drivers") { Task { await model.removeDrivers() } }
                }
            }
        }
    }

    @ViewBuilder private var status: some View {
        switch model.driversStatus {
        case .available(let offer):
            Text("Drivers for this PC are available: version \(offer.update.version).").voice(19)
            Text(offer.names.joined(separator: ", ")).sysText(13, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            SysButton(title: "Add drivers") { Task { await model.installDrivers() } }
        case .nothingNew:
            Text("There are no new drivers for this PC.").voice(18, color: Theme.ink2)
        case .checking:
            Text("Checking\u{2026}").voice(18, color: Theme.ink2)
        case .couldNotCheck:
            Text("Could not check for drivers right now.").voice(18, color: Theme.ink2)
        case .unchecked:
            Text("Drivers have not been checked yet.").voice(18, color: Theme.ink2)
        }
    }
}

/// A system update made for a newer macOS than the one running.
struct BuildOffer: View {
    @Environment(CompanionModel.self) private var model

    var body: some View {
        if let mac = model.buildOffer {
            Text("macOS \(mac.version) (\(mac.build)) is available").voice(23).accessibilityAddTraits(.isHeader)
            if !model.buildUpdatesEnabled {
                Text("This update is for a newer macOS than this Mac runs, so it cannot be installed from here yet.")
                    .voice(19, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            } else if case .idle = model.buildPhase {
                Text("Anathema Installer does this update. This button gets it ready.")
                    .voice(19, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                SysButton(title: "Get macOS \(mac.version) ready", isDefault: true) { Task { await model.prepareBuild() } }
            }
            WantedBuild()
        }
        SysButton(title: "Check now") { Task { await model.checkForUpdates(manual: true) } }
    }
}

/// The build handoff after the button, and the way to take it back.
struct WantedBuild: View {
    @Environment(CompanionModel.self) private var model

    var body: some View {
        HandoffView(phase: model.buildPhase, ready: "Open Anathema Installer to finish updating macOS.",
                    approved: { await model.retryBuild() }, reset: { model.resetBuild() },
                    again: { await model.retryBuild() })
        if model.wantedBuild != nil && (model.buildPhase == .ready || model.buildPhase == .idle) {
            SysButton(title: "Cancel") { Task { await model.cancelBuild() } }
        }
    }
}

/// Everything after the button: progress, approval, failure, and the way into the installer.
private struct HandoffView: View {
    @Environment(CompanionModel.self) private var model
    var phase: HandoffPhase
    var ready: String
    var approved: () async -> Void
    var reset: () -> Void
    var again: () async -> Void

    var body: some View {
        switch phase {
        case .idle:
            EmptyView()
        case .preparing:
            Text("Getting ready\u{2026}").voice(19)
        case .needsApproval:
            Text("macOS asks you to approve installing updates once. Open System Settings, find Anathema under Login Items, switch it on, then press Continue.")
                .voice(19, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            HStack {
                SysButton(title: "Open System Settings") { model.openApprovalSettings() }
                SysButton(title: "Continue") { Task { await approved() } }
                SysButton(title: "Not now") { reset() }
            }
        case .downloading(let done, let total):
            Text("Downloading\u{2026}").voice(19)
            HardProgressBar(fraction: total > 0 ? Double(done) / Double(total) : 0, label: "Download").frame(maxWidth: 520)
            Text("\(Safety.formatSize(done)) of \(Safety.formatSize(total))").sysText(13, color: Theme.ink2)
        case .working(_, let fraction):
            Text("Working\u{2026}").voice(19)
            HardProgressBar(fraction: fraction, label: "Progress").frame(maxWidth: 520)
            Text("Keep your Mac on until this finishes.").sysText(13, color: Theme.ink2)
        case .ready:
            Text(ready).voice(19).fixedSize(horizontal: false, vertical: true)
            if model.services?.installer.isAvailable == true {
                SysButton(title: "Open Anathema Installer", isDefault: true) { Task { await model.openInstaller() } }
                if model.installerOpenFailed { Text("Anathema Installer could not be opened.").sysText(13, bold: true) }
            } else {
                Text("Anathema Installer is not on this Mac yet. It comes with a later Anathema update.")
                    .sysText(13, bold: true).fixedSize(horizontal: false, vertical: true)
            }
        case .failed(let f):
            VStack(alignment: .leading, spacing: 10) {
                HazardBox {
                    Text(f.message).sysText(14, bold: true)
                    Text(f.todo).voice(18)
                }
                SysButton(title: "Try again") {
                    reset()
                    Task { await again() }
                }
                DetailsDisclosure(lines: f.details.components(separatedBy: "\n"), expanded: false)
            }
        }
    }
}
