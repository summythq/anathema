import SwiftUI
import AnathemaKit
import AnathemaUI

// The six screens (apps/shared/FLASHER.md, "The flow"). They only show the controller and press its buttons.

struct WelcomeView: View {
    var controller: FlashController

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .center, spacing: 24) {
                VStack(alignment: .leading, spacing: 8) {
                    Text(Texts.welcomeLead).voice(.lead).fixedSize(horizontal: false, vertical: true)
                    Text(Texts.welcomeBody).voice(.title, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                PixelArt(grid: Art.welcome, label: "A desktop computer and a red USB drive")
                    .frame(width: 155)
            }
            Rule()
            Text(Texts.beforeYouBegin).sys(.caption, bold: true)
                .accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Texts.beforeItems, id: \.self) { item in
                    HStack(alignment: .firstTextBaseline, spacing: 0) {
                        Rectangle().fill(Theme.ink).frame(width: 7, height: 7).offset(y: -4)
                            .frame(width: 22, alignment: .leading)
                        Text(item).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                    }
                    .frame(maxWidth: 640, alignment: .leading)
                    .accessibilityElement(children: .combine)
                }
            }
            Rule()
            if controller.helperMissing {
                Notice(Texts.helperMissing)
                SysLink(title: Texts.openDownloadPage) { NSWorkspace.shared.open(InstallerLinks.downloads) }
            } else {
                Notice(Texts.earlyResearch)
            }
        }
    }
}

/// The step checklist and the bar, shared by getting the installer and writing.
struct ActivityView: View {
    var activity: Activity
    var barLabel: String
    var failed = false
    var finished = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(finished ? Texts.installerReady : (activity.currentTitle ?? Texts.gettingReady)).voice(.state)
            HardProgressBar(fraction: finished ? 1 : activity.fraction, failed: failed, label: barLabel)
            if let text = activity.progressText {
                Text(text).sys(.label, color: Theme.muted)
            }
            VStack(alignment: .leading, spacing: 6) {
                ForEach(activity.steps) { step in
                    HStack(spacing: 10) {
                        Rectangle().fill(step.done ? Theme.ink : Theme.paper).frame(width: 8, height: 8)
                            .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: step.done ? 0 : 2))
                            .frame(width: 12)
                        Text(step.title).sys(.label, color: step.done ? Theme.muted : Theme.ink)
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityValue(step.done ? "done" : "running")
                }
            }
            DetailsDisclosure(lines: activity.warnings + activity.logs, count: activity.warnings.count + activity.logs.count)
        }
    }
}

struct FetchView: View {
    var controller: FlashController

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let failure = controller.failure {
                ErrorPanel(failure: failure) { Task { await controller.performFailureAction() } }
                ActivityView(activity: controller.fetchActivity, barLabel: "Download progress", failed: true)
            } else {
                ActivityView(activity: controller.fetchActivity, barLabel: "Download progress")
                Text(Texts.fetchPlugIn).voice(.small, color: Theme.muted).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

struct DrivesView: View {
    var controller: FlashController

    var body: some View {
        if let drive = controller.copyingFor {
            CopyView(controller: controller, drive: drive)
        } else {
            list
        }
    }

    private var list: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(Texts.chooseLead).voice(.title).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: 640, alignment: .leading)
            if let notice = controller.notice { Notice(notice) }
            if let macOS = controller.macOS { MacOSOption(controller: controller, info: macOS) }
            if let failure = controller.failure {
                ErrorPanel(failure: failure) { Task { await controller.performFailureAction() } }
            } else if !controller.drivesLoaded {
                Text(Texts.lookingForDrives).voice(.item)
                HardProgressBar(fraction: nil, label: "Looking for USB drives")
            } else if controller.drives.isEmpty && controller.alike.isEmpty {
                Notice(Texts.noDrives, kind: .note)
            } else {
                VStack(spacing: 8) {
                    ForEach(controller.drives, id: \.id) { drive in
                        DriveCard(drive: drive, reason: reason(drive)) { Task { await controller.choose(drive) } }
                    }
                    ForEach(controller.alike, id: \.id) { drive in
                        DriveCard(drive: drive) {}.disabled(true)
                    }
                }
            }
            Text(Texts.drivesHidden).voice(.small, color: Theme.muted)
        }
        // Looks again every 2 seconds while this screen is up.
        .task { await controller.pollDrives() }
    }

    private func reason(_ drive: Drive) -> String? {
        guard controller.tooSmall(drive), let macOS = controller.macOS else { return nil }
        return Texts.macTooSmall(drive: Safety.soldSize(macOS.drive))
    }
}

/// The box that puts macOS on the drive too. Off until ticked.
struct MacOSOption: View {
    var controller: FlashController
    var info: FlashController.MacOSInfo

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Tick(isOn: Binding(get: { controller.wantsMacOS }, set: { controller.setWantsMacOS($0) }), label: Texts.macTick)
            VStack(alignment: .leading, spacing: 0) {
                Text(Texts.macBody(download: Safety.roundSize(info.download), drive: Safety.soldSize(info.drive)))
                    .voice(.small, color: Theme.muted)
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 640, alignment: .leading)
                SysLink(title: Texts.appleLicense) { NSWorkspace.shared.open(InstallerLinks.appleLicense) }
                    .padding(.leading, -4)
            }
            // Under the label, past the 22 square and its 12.
            .padding(.leading, 34)
        }
    }
}

/// The copy of macOS on its way, after a drive was chosen.
struct CopyView: View {
    var controller: FlashController
    var drive: Drive

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("\(Safety.name(for: drive))\(Texts.separator)\(drive.id)").sys(.body, bold: true)
            if let failure = controller.copyFailure {
                ErrorPanel(failure: failure) { Task { await controller.fetchCopy(for: drive) } }
                ActivityView(activity: controller.copyActivity, barLabel: "macOS download progress", failed: true)
            } else {
                ActivityView(activity: controller.copyActivity, barLabel: "macOS download progress")
                Text(Texts.copyNote).voice(.small, color: Theme.muted).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// With a `reason` the drive cannot be used: it says why and is not a button (DESIGN.md 5.11).
struct DriveCard: View {
    var drive: Drive
    var reason: String?
    var choose: () -> Void
    @State private var hover = false

    var body: some View {
        if let why {
            face
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("\(Safety.name(for: drive)), \(detail), unavailable, \(why)")
        } else {
            Button(action: choose) { face }
                .buttonStyle(.plain)
                .onHover { hover = $0 }
                .accessibilityLabel("\(Safety.name(for: drive)), \(detail)")
                .accessibilityHint(Texts.select)
        }
    }

    /// Why this card cannot be picked: the helper's reason, or the copy of macOS not fitting.
    private var why: String? { drive.ok ? reason : drive.why }

    private var face: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(Safety.name(for: drive)).voice(.item)
                Text(detail).sys(.label, color: Theme.ink2)
                if let why { Text(why).voice(.small, color: Theme.muted).fixedSize(horizontal: false, vertical: true) }
            }
            Spacer(minLength: 12)
            Text(why == nil ? Texts.select : Texts.unavailable).sys(.body, bold: true, color: why == nil ? Theme.ink : Theme.muted)
        }
        .padding(.leading, 14).padding(.trailing, 14).padding(.top, 10).padding(.bottom, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(hover && why == nil ? Theme.pale : Theme.paper)
        .overlay(Rectangle().strokeBorder(Theme.rule, lineWidth: 2))
        .contentShape(Rectangle())
    }

    private var detail: String {
        let volumes = Safety.volumeNames(drive)
        let contents = volumes.isEmpty ? (drive.partitionCount > 0 ? Texts.unreadablePartitions(drive.partitionCount) : "No volumes")
                                       : volumes.joined(separator: ", ")
        return [Safety.formatSize(drive.size), drive.id, Safety.serialText(drive), contents].joined(separator: Texts.separator)
    }
}

struct ConfirmView: View {
    @Bindable var controller: FlashController

    var body: some View {
        if let drive = controller.selected {
            let name = Safety.name(for: drive)
            VStack(alignment: .leading, spacing: 12) {
                Notice(Texts.eraseNotice)
                VStack(alignment: .leading, spacing: 8) {
                    Text(name).voice(.state).fixedSize(horizontal: false, vertical: true)
                    Text("\(Safety.formatSize(drive.size))\(Texts.separator)\(drive.id)\(Texts.separator)\(Safety.serialText(drive))").sys(.body, bold: true)
                    Text(Texts.onItNow(Safety.volumeNames(drive), partitions: drive.partitionCount)).voice(.small, color: Theme.ink2)
                }
                Rule()
                VStack(alignment: .leading, spacing: 8) {
                    Text(Texts.eraseType(name: drive.confirm, size: Safety.formatSize(drive.size))).voice(.body)
                        .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 640, alignment: .leading)
                    FieldBox(label: Texts.driveNameLabel, placeholder: Texts.exactDriveName, text: $controller.typedName)
                        .frame(maxWidth: 420)
                    Text(Texts.typeExactly).voice(.small, color: Theme.muted)
                }
                Text("\(Texts.adminPrompt) \(Texts.cantCancel)").voice(.small, color: Theme.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        } else {
            ErrorPanel(failure: FailureMessages.failure(code: "drive-changed")) { controller.backToDrives() }
        }
    }
}

struct WriteView: View {
    var controller: FlashController

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let drive = controller.selected {
                Text("\(Safety.name(for: drive))\(Texts.separator)\(drive.id)").sys(.body, bold: true)
            }
            if let failure = controller.failure {
                ErrorPanel(failure: failure, 
                           secondary: failure.action == .chooseAnotherDrive ? nil : (Texts.driveChoice, { controller.backToDrives() })) {
                    Task { await controller.performFailureAction() }
                }
                ActivityView(activity: controller.writeActivity, barLabel: "Write progress", failed: true)
            } else if controller.waitingAdmin {
                Text(Texts.waitingAdmin).voice(.state)
                Text(Texts.waitingAdminBody).voice(.body, color: Theme.ink2)
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 640, alignment: .leading)
            } else {
                ActivityView(activity: controller.writeActivity, barLabel: "Write progress")
            }
            if controller.failure == nil || !controller.adminRefused { Notice(Texts.writeNotice) }
        }
    }
}

struct DoneView: View {
    var controller: FlashController

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 8) {
                Text(Texts.doneState(name: controller.selected.map(Safety.name(for:)) ?? "The USB drive"))
                    .voice(.state).fixedSize(horizontal: false, vertical: true)
                Text(Texts.doneSub).voice(.title, color: Theme.ink2)
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 640, alignment: .leading)
            }
            Rule()
            NumberedSteps(steps: controller.nextSteps)
            Notice(Texts.notTestedBooting, kind: .note)
        }
    }
}
