import SwiftUI
import AnathemaKit
import AnathemaUI

struct DoneView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        Scroller {
            VStack(alignment: .leading, spacing: 12) {
                Text("Next steps").sysText(14, bold: true)
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(Array(model.nextSteps.enumerated()), id: \.offset) { i, step in
                        HStack(alignment: .top, spacing: 12) {
                            Text("\(i + 1)").font(AppFonts.sys(15, bold: true)).foregroundColor(Theme.ink)
                                .frame(width: 28, height: 28)
                                .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: Theme.line))
                            Text(step).voice(20).frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityLabel("Step \(i + 1). \(step)")
                    }
                }
                HStack(spacing: 12) {
                    SysButton(title: "Make a report") { Task { await model.makeReport() } }
                        .disabled(model.reportRunning)
                    if let path = model.reportPath {
                        Text(path).machine(10).lineLimit(2).truncationMode(.middle)
                        if !model.backend.isMock { SysButton(title: "Show in Finder") { model.revealReport() } }
                    } else if model.reportRunning {
                        Text("Making the report\u{2026}").sysText(13, color: Theme.ink3)
                    }
                }
                if let e = model.reportError { ErrorPanel(failure: e) { Task { await model.makeReport() } } }
            }
            .padding(.trailing, 4)
        }
    }
}
