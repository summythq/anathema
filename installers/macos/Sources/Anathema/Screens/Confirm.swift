import SwiftUI
import AnathemaKit

struct ConfirmView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        if let disk = model.selectedDisk {
            VStack(alignment: .leading, spacing: 12) {
                HazardBox {
                    Text(Texts.eraseWarning).sysText(14, bold: true)
                    HStack(spacing: 10) {
                        Text(Safety.confirmationName(for: disk)).sysText(17, bold: true)
                        Text(Safety.formatSize(disk.size)).sysText(15)
                    }
                    Text("Volumes: " + (disk.volumes.isEmpty ? "none" : disk.volumes.joined(separator: ", "))).machine(11)
                    Text("\(disk.id), \(disk.partitions.count) \(disk.partitions.count == 1 ? "partition" : "partitions")").machine(11, color: Theme.ink3)
                }
                Toggle(isOn: $model.backupTicked) {
                    Text(Texts.eraseTick).voice(19)
                }
                .toggleStyle(CheckboxStyle())
                Text(Texts.eraseType(name: Safety.confirmationName(for: disk), size: Safety.formatSize(disk.size))).voice(19)
                FieldBox(label: "Type the name here", text: $model.typedName)
                Spacer(minLength: 0)
            }
        } else {
            Text("No stick is chosen. Go back and choose one.").voice(20)
        }
    }
}
