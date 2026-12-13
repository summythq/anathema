import SwiftUI
import AnathemaKit
import AnathemaUI

struct ConfirmView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        if let disk = model.selectedDisk {
            VStack(alignment: .leading, spacing: 12) {
                HazardBox {
                    Text(Texts.eraseWarning(name: Safety.confirmationName(for: disk))).sysText(17, bold: true)
                    Text("\(Safety.formatSize(disk.size)). On it now: " + (disk.volumes.isEmpty ? "nothing we can read" : disk.volumes.map { ($0 as NSString).lastPathComponent }.joined(separator: ", ")) + ".")
                        .voice(18)
                }
                DetailsDisclosure(lines: ["Disk: \(disk.id)", "\(disk.partitions.count) \(disk.partitions.count == 1 ? "partition" : "partitions")"])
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
