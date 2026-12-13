import SwiftUI
import AnathemaKit
import AnathemaUI

struct StickView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Choose the USB stick to write. Only removable disks of 32 GB or more are listed. The disk this Mac runs from is never listed.").voice(19)
            Scroller {
                VStack(spacing: 8) {
                    if model.disksLoading && model.offeredDisks.isEmpty {
                        Text("Looking for disks\u{2026}").sysText(15).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    if let e = model.disksError {
                        ErrorPanel(failure: e, detailsOpen: model.openDetailsItem == "error") { Task { await model.loadDisks() } }
                    }
                    if !model.disksLoading && model.offeredDisks.isEmpty && model.disksError == nil {
                        HazardBox {
                            Text("No suitable stick found").sysText(14, bold: true)
                            Text("Plug in a USB stick of 32 GB or more, then press Refresh.").voice(18)
                        }
                    }
                    ForEach(model.offeredDisks, id: \.id) { d in
                        DiskRow(disk: d, selected: d.id == model.selectedDiskID) { model.selectedDiskID = d.id }
                    }
                }
                .padding(4)
            }
            HStack(spacing: 14) {
                Toggle(isOn: $model.showFixed) { Text("Show fixed disks (advanced)").font(AppFonts.sys(14)).foregroundColor(Theme.ink) }
                    .toggleStyle(CheckboxStyle())
                Spacer()
                SysButton(title: "Refresh") { Task { await model.loadDisks() } }
            }
        }
    }
}

struct DiskRow: View {
    var disk: Disk
    var selected: Bool
    var pick: () -> Void

    var body: some View {
        Button(action: pick) {
            HStack(alignment: .top, spacing: 12) {
                ZStack {
                    Rectangle().strokeBorder(Theme.ink, lineWidth: 2)
                    if selected { Rectangle().fill(Theme.ink).padding(4) }
                }
                .frame(width: 20, height: 20)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 10) {
                        Text(Safety.confirmationName(for: disk)).sysText(16, bold: true)
                        Text(Safety.formatSize(disk.size)).sysText(15)
                        Text(disk.bus.uppercased() + (disk.removable ? "" : ", fixed")).sysText(13, color: Theme.ink3)
                    }
                    Text(disk.volumes.isEmpty ? "No volumes" : disk.volumes.joined(separator: ", ")).machine(11)
                }
                Spacer(minLength: 0)
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(selected ? Theme.selectedRow : Theme.white)
            .overlay(Rectangle().strokeBorder(selected ? Theme.ink : Theme.rule, lineWidth: Theme.line))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(Safety.confirmationName(for: disk)), \(Safety.formatSize(disk.size)), \(disk.bus), \(disk.removable ? "removable" : "fixed"), volumes: \(disk.volumes.isEmpty ? "none" : disk.volumes.joined(separator: ", "))")
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }
}
