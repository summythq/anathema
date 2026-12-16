import SwiftUI
import AnathemaKit
import AnathemaUI

struct WriteView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            switch model.writeState {
            case .waitingAdmin:
                Text("Waiting for administrator access\u{2026}").sysText(15, bold: true)
                Text("macOS asks for your password so the stick can be written. Only the write is given those rights.").voice(19)
            case .running:
                HazardBox {
                    Text("Do not unplug the stick or quit the app.").sysText(14, bold: true)
                    Text(Texts.writeCannotCancel).voice(18)
                }
            case .adminRefused:
                ErrorPanel(failure: FailureMessages.failure(code: "admin")) { Task { await model.startWrite() } }
            case .failed(let failure):
                ErrorPanel(failure: failure, detailsOpen: model.openDetailsItem == "error",
                           secondary: failure.action == .tryAgain ? ("Choose another stick", { model.backToStick() }) : nil) {
                    switch failure.action {
                    case .tryAgain: Task { await model.startWrite() }
                    case .chooseAnotherStick, .goBack: model.backToStick()
                    }
                }
            case .finished:
                Text("The stick is written and checked. You can unplug it once you have read the next steps.").voice(20)
            case .idle, .cancelled:
                EmptyView()
            }
            ActivityView(activity: model.writeActivity, failed: isFailed, barLabel: "Write progress")
            Spacer(minLength: 0)
        }
    }

    private var isFailed: Bool {
        if case .failed = model.writeState { return true }
        return false
    }
}
