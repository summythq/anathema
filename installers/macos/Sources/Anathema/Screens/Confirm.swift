import SwiftUI
import AnathemaKit
import AnathemaUI

struct ConfirmView: View {
    @Bindable var model: InstallerModel

    @Environment(\.windowSize) private var window

    var body: some View {
        if let disk = model.selectedDisk {
            let name = Safety.confirmationName(for: disk)
            let short = window.height < 610
            // In a short window the size sits beside the name, so the drive name field stays above the footer.
            let heading = short ? AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 16))
                                : AnyLayout(VStackLayout(alignment: .leading, spacing: 8))
            VStack(alignment: .leading, spacing: short ? 8 : 12) {
                Notice(Texts.eraseNotice)
                VStack(alignment: .leading, spacing: short ? 2 : 8) {
                    heading {
                        Text(name).voice(.state).fixedSize(horizontal: false, vertical: true)
                        Text("\(Safety.formatSize(disk.size))\(Texts.separator)\(Safety.locationText(disk))").sys(.body, bold: true)
                    }
                    Text(Texts.onItNow(Safety.volumeNames(disk), partitions: disk.partitions.count)).voice(.small, color: Theme.ink2)
                }
                if !disk.removable { Notice(Texts.internalWarning) }
                Rule()
                Tick(isOn: $model.backupTicked, label: Texts.eraseTick)
                VStack(alignment: .leading, spacing: 8) {
                    Text(Texts.eraseType(name: name, size: Safety.formatSize(disk.size))).voice(.body)
                        .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 640, alignment: .leading)
                    FieldBox(label: "Drive name", placeholder: Texts.exactDriveName, text: $model.typedName)
                        .frame(maxWidth: 420)
                    Text(Texts.typeExactly).voice(.small, color: Theme.muted)
                }
                Text("\(Texts.adminPrompt) \(Texts.cantCancel)").voice(.small, color: Theme.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        } else {
            Notice(kind: .warning) {
                Text(FailureMessages.failure(code: "drive-gone").message).sys(.label, bold: true)
                Text(FailureMessages.failure(code: "drive-gone").todo).voice(.body, color: Theme.ink2)
            }
        }
    }
}
