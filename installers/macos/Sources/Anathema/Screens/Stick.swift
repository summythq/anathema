import SwiftUI
import AnathemaKit
import AnathemaUI

/// Choose a USB drive (DESIGN.md 6.6), and the read-only list of the same drives (6.1).
struct StickView: View {
    @Bindable var model: InstallerModel
    var readOnly = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(readOnly ? Texts.usbDrivesIntro : Texts.chooseDriveLead(size: model.installerBytes.map(Safety.formatSize)))
                .voice(.title, color: readOnly ? Theme.ink2 : Theme.ink)
                .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 640, alignment: .leading)
            if let e = model.disksError {
                ErrorPanel(failure: e, detailsOpen: model.openDetailsItem == "error") { Task { await model.loadDisks() } }
            } else if model.disksLoading && model.listedDisks.isEmpty {
                Text(Texts.lookingForDrives).voice(.item)
                HardProgressBar(fraction: nil, label: "Looking for USB drives")
            }
            if model.disksError == nil {
                if !model.disksLoading && model.offeredDisks.isEmpty && model.listedDisks.isEmpty {
                    Notice(Texts.noDrives, kind: .note)
                }
                VStack(spacing: 8) {
                    ForEach(model.listedDisks, id: \.id) { d in
                        DriveCard(disk: d, available: Safety.unavailableReason(d, showFixed: model.showFixed) == nil,
                                  reason: Safety.unavailableReason(d, showFixed: model.showFixed),
                                  selected: !readOnly && d.id == model.selectedDiskID, readOnly: readOnly) { model.selectedDiskID = d.id }
                    }
                }
                .padding(.trailing, 4)
                Text(Texts.drivesHidden).voice(.small, color: Theme.muted)
                    .fixedSize(horizontal: false, vertical: true)
                Tick(isOn: $model.showFixed, label: Texts.showInternal)
            }
        }
        .onChange(of: model.showFixed) { model.dropSelectionIfNotOffered() }
    }
}

/// A drive as a full width radio button (DESIGN.md 5.11).
struct DriveCard: View {
    var disk: Disk
    var available: Bool
    var reason: String?
    var selected: Bool
    var readOnly = false
    var pick: () -> Void
    @Environment(\.lineColor) private var line
    @State private var hovering = false
    @FocusState private var focused: Bool

    var body: some View {
        if available && !readOnly {
            Button(action: pick) { card }
                .buttonStyle(.plain)
                .focused($focused)
                .focusEffectDisabled()
                .onHover { hovering = $0 }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(spoken)
                .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
        } else {
            card
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(spoken)
        }
    }

    private var interactive: Bool { available && !readOnly }

    private var card: some View {
        HStack(alignment: .top, spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                Text(Safety.confirmationName(for: disk)).voice(.item, color: available ? Theme.ink : Theme.muted)
                    .fixedSize(horizontal: false, vertical: true)
                Text(detailLine).sys(.label, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                if let reason { Text(reason).voice(.small, color: Theme.muted).fixedSize(horizontal: false, vertical: true) }
            }
            Spacer(minLength: 8)
            Text(status).sys(.body, bold: true, color: available ? Theme.ink : Theme.muted)
        }
        .padding(.leading, 14).padding(.trailing, 14).padding(.top, 10).padding(.bottom, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background((selected || (hovering && interactive)) ? Theme.pale : Theme.paper)
        .overlay(Rectangle().strokeBorder(selected ? Theme.ink : line, lineWidth: Theme.border))
        .overlay { if focused { FocusRing(cornerRadius: 0, gap: 3) } }
        .contentShape(Rectangle())
    }

    private var status: String {
        if !available { return Texts.unavailable }
        if readOnly { return Texts.eligible }
        return selected ? Texts.selected : Texts.select
    }

    private var volumes: String {
        let v = Safety.volumeNames(disk)
        if !v.isEmpty { return v.joined(separator: ", ") }
        return disk.partitions.isEmpty ? Texts.noVolumes : Texts.unreadablePartitions(disk.partitions.count)
    }

    private var detailLine: String {
        [Safety.formatSize(disk.size), Safety.locationText(disk), volumes].joined(separator: Texts.separator)
    }

    /// `{name}, {size}, {location}, {volumes}, {selected|not selected|unavailable, {reason}}`
    private var spoken: String {
        let state = !available ? "unavailable, \(reason ?? "")" : (readOnly ? "eligible" : (selected ? "selected" : "not selected"))
        return "\(Safety.confirmationName(for: disk)), \(Safety.formatSize(disk.size)), \(Safety.locationText(disk)), \(volumes), \(state)"
    }
}
