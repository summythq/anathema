import SwiftUI
import AnathemaKit
import AnathemaUI

struct DoneView: View {
    var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 8) {
                Text(Texts.doneState(name: model.selectedDisk.map(Safety.confirmationName(for:)) ?? "The USB drive"))
                    .voice(.state).fixedSize(horizontal: false, vertical: true)
                Text(Texts.doneSub(user: model.builtUsername)).voice(.title, color: Theme.ink2)
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 640, alignment: .leading)
            }
            Rule()
            NumberedSteps(steps: model.nextSteps)
            Notice(Texts.notTestedBooting, kind: .note)
            HStack(spacing: 12) {
                SysButton(title: Texts.makeReport) { Task { await model.makeReport() } }
                    .disabled(model.reportRunning)
                if let path = model.reportPath {
                    Text(path).machine().lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                    SysLink(title: Texts.showInFinder) { model.revealReport() }
                } else if model.reportRunning {
                    Text(Texts.makingReport).sys(.label, color: Theme.muted)
                }
            }
            if let e = model.reportError { ErrorPanel(failure: e) { Task { await model.makeReport() } } }
        }
    }
}
