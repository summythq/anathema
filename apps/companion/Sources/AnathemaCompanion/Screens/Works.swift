import SwiftUI
import AnathemaKit
import AnathemaUI

/// Each part of this PC as macOS drives it right now, from the same reading as the hardware report.
struct WorksView: View {
    @Environment(CompanionModel.self) private var model

    var body: some View {
        Scrolling {
            VStack(alignment: .leading, spacing: 10) {
                if let s = model.snapshot {
                    Text("This is what macOS can use on this PC right now.").voice(21)
                    VStack(spacing: 0) {
                        ForEach(Array(model.workRows(s).enumerated()), id: \.offset) { _, row in WorkRowView(row: row) }
                    }
                    Text("Working means macOS has started the part. If it still misbehaves, tell us in Report.")
                        .voice(18, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                    Text("Parts that macOS can't see at all, such as some laptop keyboards, are not listed.")
                        .sysText(12, color: Theme.ink3).fixedSize(horizontal: false, vertical: true)
                } else {
                    Text("Looking at your PC\u{2026}").voice(21)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.trailing, 4).padding(.bottom, 12)
        }
    }
}

struct WorkRow: Equatable {
    var title: String
    var name: String
    var id: String?
    var state: WorkState
}

struct WorkRowView: View {
    var row: WorkRow

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(row.title).sysText(13, bold: true, color: Theme.ink3).frame(width: 110 * AppFonts.textScale, alignment: .leading)
            VStack(alignment: .leading, spacing: 2) {
                Text(row.name).voice(19).fixedSize(horizontal: false, vertical: true)
                if let id = row.id { Text(id).machine(10) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            StateChip(state: row.state)
        }
        .padding(.vertical, 8)
        .overlay(alignment: .top) { Rule() }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(row.title), \(row.name), \(row.state.label)")
    }
}

/// The word is always there, never colour alone.
struct StateChip: View {
    var state: WorkState

    var body: some View {
        Text(state.label)
            .font(AppFonts.sys(12, bold: true))
            .foregroundColor(state == .working ? Theme.worksInk : state == .unsupported ? Theme.noInk : Theme.paper)
            .multilineTextAlignment(.center)
            .padding(.horizontal, 9).padding(.vertical, 4)
            .background(state == .working ? Theme.works : state == .unsupported ? Theme.no : Theme.ink)
            .frame(maxWidth: 150 * AppFonts.textScale, alignment: .trailing)
            .fixedSize(horizontal: false, vertical: true)
    }
}
