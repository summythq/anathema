import SwiftUI
import AnathemaKit
import AnathemaUI

struct CheckView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        Scroller {
            VStack(alignment: .leading, spacing: 12) {
                if model.checkRunning && model.checkResults.isEmpty {
                    Text("Checking this PC\u{2026}").sysText(15)
                }
                if let error = model.checkError {
                    ErrorPanel(failure: error) { Task { await model.runCheck() } }
                }
                VStack(spacing: 0) {
                    ForEach(model.checkRows, id: \.item) { row in
                        PartRow(row: row, detailsOpen: model.openDetailsItem == row.item)
                    }
                }
                if model.checkBlocked {
                    HazardBox {
                        Text("This PC cannot run macOS 27 yet.").sysText(14, bold: true)
                        Text("The processor or the firmware is not supported. You can still build the stick here for a different PC.").voice(18)
                    }
                }
                Toggle(isOn: $model.skipCheck) {
                    Text("I'm building the stick for a different PC").font(AppFonts.sys(15)).foregroundColor(Theme.ink)
                }
                .toggleStyle(CheckboxStyle())
                .padding(.top, 4)
                if !model.orderedChecks.isEmpty {
                    HStack(alignment: .center, spacing: 12) {
                        SysButton(title: "Add my hardware") { model.openAddHardware() }
                        Text("Opens a GitHub issue in your browser with these parts filled in. Nothing is sent automatically, and you decide whether to post it.")
                            .voice(17, color: Theme.ink2)
                    }
                }
            }
            .padding(.trailing, 4)
        }
    }
}
