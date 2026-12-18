import SwiftUI
import AnathemaKit
import AnathemaUI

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
