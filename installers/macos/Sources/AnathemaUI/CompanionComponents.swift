import AnathemaKit
import SwiftUI

// Kept for the Anathema Companion app, which shares this package.

public struct VerdictChip: View {
    var verdict: Verdict

    public init(verdict: Verdict) { self.verdict = verdict }

    public var label: String { verdict.label }

    public var body: some View {
        Text(verdict.label)
            .font(AppFonts.sys(SysStyle.label.size, bold: true))
            .foregroundColor(textColor)
            .padding(.horizontal, 9).padding(.vertical, 4)
            .background(background)
            .fixedSize()
            .accessibilityLabel(verdict.spokenLabel)
    }

    private var textColor: Color {
        switch verdict {
        case .works: return Theme.worksInk
        case .partly: return Theme.paper
        case .notYet: return Theme.noInk
        case .unknown, .untested: return Theme.ink2
        }
    }

    private var background: Color {
        switch verdict {
        case .works: return Theme.works
        case .partly: return Theme.ink
        case .notYet: return Theme.no
        case .unknown, .untested: return Theme.pale
        }
    }
}

public struct PartRow: View {
    var row: CheckRow
    var detailsOpen = false

    public init(row: CheckRow, detailsOpen: Bool = false) { self.row = row; self.detailsOpen = detailsOpen }

    public var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .top, spacing: 0) {
                Text(Texts.partTitle(row.item)).sys(.label, bold: true, color: Theme.muted)
                    .frame(width: 104 * AppFonts.textScale, alignment: .leading).padding(.top, 6)
                VStack(alignment: .leading, spacing: 2) {
                    Text(row.count > 1 ? "\(row.displayName)  \u{00D7}\(row.count)" : row.displayName).voice(.title).fixedSize(horizontal: false, vertical: true)
                    if !row.detail.isEmpty {
                        Text(row.detail).voice(.small, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                VerdictChip(verdict: row.verdict).frame(width: 102 * AppFonts.textScale, alignment: .trailing).padding(.top, 4)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(row.spokenSummary)
            if !row.technical.isEmpty {
                DetailsDisclosure(lines: row.technical, expanded: detailsOpen).padding(.leading, 104 * AppFonts.textScale)
            }
        }
        .padding(.vertical, 8)
        .overlay(alignment: .top) { Rule() }
        .accessibilityElement(children: .contain)
    }
}

/// A calm note that a new version exists. Not a warning, so no red.
public struct UpdateBanner: View {
    var state: UpdateState
    var update: () -> Void
    var later: () -> Void
    var openPage: () -> Void = {}

    public init(state: UpdateState, update: @escaping () -> Void, later: @escaping () -> Void, openPage: @escaping () -> Void = {}) {
        self.state = state; self.update = update; self.later = later; self.openPage = openPage
    }

    public var body: some View {
        HStack(spacing: 12) {
            Text(message).sys(.label, bold: true)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            if state == .idle {
                SysButton(title: "Update", action: update)
            }
            if state == .unsigned {
                SysButton(title: "Open download page", action: openPage)
            }
            if state != .working {
                SysButton(title: "Later", action: later)
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 4)
        .background(Theme.paper)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.border))
        .background(Rectangle().fill(Theme.ink).offset(x: Theme.drop, y: Theme.drop))
        .padding(.trailing, Theme.drop).padding(.bottom, Theme.drop)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Update")
    }

    public var message: String {
        switch state {
        case .idle: return "A new version of Anathema is available."
        case .working: return "Updating\u{2026} Anathema will restart."
        case .unsigned: return "This update isn\u{2019}t signed by Anathema, so it wasn\u{2019}t installed."
        case .openedPage: return "We couldn\u{2019}t install the update here, so the download page is open in your browser."
        }
    }
}
