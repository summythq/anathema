import SwiftUI
import AnathemaKit
import AnathemaUI

struct ThisMacView: View {
    @Environment(CompanionModel.self) private var model

    var body: some View {
        Scrolling {
            VStack(alignment: .leading, spacing: 12) {
                Text("Anathema \(model.info.install.map { InstallInfo.shown($0.system) } ?? model.appVersion), \(model.info.header)").voice(23)
                    .accessibilityAddTraits(.isHeader)
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(Array(model.info.versionRows().enumerated()), id: \.offset) { _, row in versionLine(row.title, row.value) }
                }
                Text("Hardware").sysText(14, bold: true).padding(.top, 4)
                VStack(spacing: 0) {
                    ForEach(Array(model.rows.enumerated()), id: \.offset) { i, row in
                        PartRow(row: row, detailsOpen: model.openDetails == "\(i)")
                    }
                }
                Text("This list is made on this Mac. Nothing is sent anywhere.").sysText(12, color: Theme.ink3)
            }
            .padding(.trailing, 4).padding(.bottom, 12)
        }
    }

    private func versionLine(_ title: String, _ value: String) -> some View {
        HStack(spacing: 12) {
            Text(title).sysText(13, color: Theme.ink3).frame(width: 92 * AppFonts.textScale, alignment: .leading)
            Text(value == SystemInfo.unknown ? "Not known" : value).voice(19)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(title), \(value == SystemInfo.unknown ? "not known" : value)")
    }
}
