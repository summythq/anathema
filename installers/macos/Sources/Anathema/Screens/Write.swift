import SwiftUI
import AnathemaKit

struct WriteView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            switch model.writeState {
            case .waitingAdmin:
                Text("Waiting for administrator access...").sysText(15, bold: true)
                Text("macOS asks for your password so the stick can be written. Only the write is given those rights.").voice(19)
            case .running:
                HazardBox {
                    Text("Do not unplug the stick or quit the app.").sysText(14, bold: true)
                    Text(Texts.writeCannotCancel).voice(18)
                }
            case .adminRefused:
                HazardBox {
                    Text(Texts.adminNeeded).sysText(14, bold: true)
                    Text("Nothing was written. Press Retry and enter your password when macOS asks.").voice(18)
                }
                SysButton(title: "Retry", isDefault: true) { Task { await model.startWrite() } }
            case .failed(let text, let hint):
                HazardBox {
                    Text(model.recheckMessage == nil ? "The write failed." : "Nothing was written.").sysText(14, bold: true)
                    Text(text).voice(18)
                    if !hint.isEmpty { Text(hint).voice(17, color: Theme.ink2) }
                }
                HStack {
                    if model.recheckMessage == nil { SysButton(title: "Try again") { Task { await model.startWrite() } } }
                    SysButton(title: "Choose another stick", isDefault: model.recheckMessage != nil) { model.backToStick() }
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
