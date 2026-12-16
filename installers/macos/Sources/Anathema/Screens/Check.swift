import SwiftUI
import AnathemaKit

struct CheckView: View {
    @Bindable var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let error = model.checkError {
                ErrorPanel(failure: error) { Task { await model.runCheck() } }
            } else if model.checkRunning && model.checkResults.isEmpty {
                Text(Texts.thisMac).sys(.body, bold: true)
                Text(Texts.readingHardware).voice(.item)
                HardProgressBar(fraction: nil, label: "Reading hardware progress")
                Text(Texts.fewSeconds).voice(.small, color: Theme.muted)
            } else if model.checkFinished && model.checkRows.isEmpty {
                Notice(kind: .warning) {
                    Text(Texts.noPartsMessage).sys(.label, bold: true)
                    Text(Texts.noPartsNext).voice(.body, color: Theme.ink2)
                }
                HStack(spacing: 12) {
                    SysButton(title: "Try again", kind: .primary) { Task { await model.runCheck() } }
                    SysLink(title: Texts.buildForAnotherPCLink) { model.skipCheck = true }
                }.padding(.leading, 5).padding(.vertical, 5)
                Tick(isOn: $model.skipCheck, label: Texts.buildForAnotherPC)
            } else {
                Text(model.checkedThisMac ? Texts.thisMac : MachineInfo().machine ?? Texts.thisPC).sys(.body, bold: true)
                if model.checkedThisMac { Notice(Texts.macCheckNotice, kind: .note) }
                Tick(isOn: $model.skipCheck, label: Texts.buildForAnotherPC)
                VStack(spacing: 0) {
                    ForEach(Array(model.checkGroups.enumerated()), id: \.offset) { _, row in
                        PartRow(row: row, detailsOpen: model.openDetailsItem == row.item)
                    }
                }
                if model.checkBlocked && !model.skipCheck {
                    Notice(kind: .warning) {
                        Text(Texts.blockedTitle).sys(.label, bold: true)
                        Text(Texts.blockedBody).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
    }
}

struct PartRow: View {
    var row: CheckRow
    var detailsOpen = false

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .top, spacing: 0) {
                Text(Texts.partTitle(row.item)).sys(.label, bold: true, color: Theme.muted)
                    .frame(width: 104, alignment: .leading).padding(.top, 6)
                VStack(alignment: .leading, spacing: 2) {
                    Text(row.count > 1 ? "\(row.displayName)  \u{00D7}\(row.count)" : row.displayName).voice(.title).fixedSize(horizontal: false, vertical: true)
                    if !row.detail.isEmpty {
                        Text(row.detail).voice(.small, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                VerdictChip(verdict: row.verdict).frame(width: 102, alignment: .trailing).padding(.top, 4)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(row.spokenSummary)
            if !row.technical.isEmpty {
                DetailsDisclosure(lines: row.technical, expanded: detailsOpen).padding(.leading, 104)
            }
        }
        .padding(.vertical, 8)
        .overlay(alignment: .top) { Rule() }
        .accessibilityElement(children: .contain)
    }
}
