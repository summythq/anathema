import SwiftUI
import AnathemaKit
import AnathemaUI

struct WriteView: View {
    var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let disk = model.selectedDisk {
                Text("\(Safety.confirmationName(for: disk))\(Texts.separator)\(Safety.locationText(disk))").sys(.body, bold: true)
            }
            switch model.writeState {
            case .waitingAdmin:
                Text(Texts.waitingAdmin).voice(.state)
                Text(Texts.waitingAdminBody).voice(.body, color: Theme.ink2)
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 640, alignment: .leading)
            case .adminRefused:
                ErrorPanel(failure: FailureMessages.failure(code: "admin"),
                           secondary: ("Choose another USB drive", { model.backToStick() })) { Task { await model.startWrite() } }
            case .failed(let failed):
                let failure = failed.afterWrite
                ErrorPanel(failure: failure, detailsOpen: model.openDetailsItem == "error", extra: Texts.writeIncomplete,
                           secondary: failure.action != .chooseAnotherStick ? ("Choose another USB drive", { model.backToStick() }) : nil) {
                    switch failure.action {
                    case .tryAgain, .confirmAgain: model.backToConfirm()
                    case .chooseAnotherStick, .goBack: model.backToStick()
                    }
                }
                ActivityView(activity: model.writeActivity, failed: true, barLabel: "Write progress")
            case .running, .finished:
                ActivityView(activity: model.writeActivity, finished: model.writeState == .finished, barLabel: "Write progress")
            case .idle, .cancelled:
                EmptyView()
            }
            if model.writeState != .adminRefused {
                Notice(Texts.writeNotice)
            }
        }
    }
}
