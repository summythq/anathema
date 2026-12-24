import SwiftUI
import AnathemaUI

extension Pane {
    static let problems = Pane(id: "known-problems", title: "Known problems", statement: "Stuck?") { ProblemsView() }
}

/// The most common problems, one open at a time.
struct ProblemsView: View {
    @Environment(CompanionModel.self) private var model

    var body: some View {
        Scrolling {
            VStack(alignment: .leading, spacing: 0) {
                Text("Find your problem and click it.").voice(21).padding(.bottom, 8)
                if model.problems.isEmpty {
                    Text("This list could not be opened.").voice(19)
                    SysButton(title: "Read the FAQ online") { NSWorkspace.shared.open(Links.faq) }
                }
                ForEach(model.problems) { p in ProblemRow(problem: p) }
                Text("Not here? Make a hardware report and ask in #hardware-support on Discord. Add a photo of the screen, but none that shows serial numbers.").voice(18, color: Theme.ink2).fixedSize(horizontal: false, vertical: true).padding(.top, 14)
                SysButton(title: "Go to Report") { model.section = .report }.padding(.top, 6)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.trailing, 4).padding(.bottom, 12)
        }
    }
}

struct ProblemRow: View {
    var problem: KnownProblem
    @Environment(CompanionModel.self) private var model
    @Environment(\.openURL) private var openURL

    var body: some View {
        let open = model.openProblem == problem.id
        VStack(alignment: .leading, spacing: 8) {
            Button { model.openProblem = open ? nil : problem.id } label: {
                HStack(spacing: 10) {
                    Text(open ? "\u{2212}" : "+").sysText(16, bold: true).frame(width: 14)
                    Text(problem.title).sysText(14, bold: true).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 11)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(problem.title)
            .accessibilityValue(open ? "expanded" : "collapsed")
            if open {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(problem.text, id: \.self) { line in
                        Text(line).voice(19, color: Theme.ink2).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    }
                    if let action = problem.action { actionView(action) }
                }
                .padding(.leading, 24).padding(.bottom, 12)
            }
        }
        .overlay(alignment: .top) { Rule() }
    }

    @ViewBuilder private func actionView(_ a: KnownProblem.Action) -> some View {
        switch a.kind {
        case .timezone: TimeZoneAction(label: a.label)
        case .page:
            SysButton(title: a.label) { if let p = Pane.all.first(where: { $0.id == a.target }) { model.section = p } }
        case .settings, .link:
            SysButton(title: a.label) { if let url = URL(string: a.target) { openURL(url) } }
        }
    }
}

struct TimeZoneAction: View {
    var label: String
    @Environment(CompanionModel.self) private var model
    @Environment(\.isSnapshot) private var snapshot

    var body: some View {
        @Bindable var model = model
        VStack(alignment: .leading, spacing: 8) {
            if snapshot {
                // ImageRenderer cannot draw a pop up button
                Text("Time zone: \(model.timeZone)").sysText(13)
            } else {
                Picker("Time zone", selection: $model.timeZone) {
                    ForEach(TimeZone.knownTimeZoneIdentifiers, id: \.self) { Text($0).tag($0) }
                }
                .frame(maxWidth: 320)
            }
            if let command = Terminal.timeZoneCommand(model.timeZone) {
                Text(command).machine(11).textSelection(.enabled)
            }
            SysButton(title: label, isDefault: true) { model.openTimeZoneTerminal() }
            if let note = model.terminalNote { Text(note).sysText(13, color: Theme.ink2).fixedSize(horizontal: false, vertical: true) }
        }
    }
}
