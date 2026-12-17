import SwiftUI
import AnathemaKit
import AnathemaUI

struct LicenseView: View {
    var model: InstallerModel
    @Environment(\.windowSize) private var window

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            switch model.licenseState {
            case .idle, .loading:
                Text(Texts.licenseLoading).voice(.item)
                HardProgressBar(fraction: nil, label: "License progress")
                Text(Texts.fewSeconds).voice(.small, color: Theme.muted)
            case .failed(let failure):
                ErrorPanel(failure: failure, detailsOpen: model.openDetailsItem == "error") { Task { await model.loadLicense() } }
            case .ready:
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Text("macOS 27.3").sys(.body, bold: true)
                    Text(model.licenseBuild ?? Texts.targetBuild).machine(color: Theme.muted)
                }
                Text(Texts.licenseLead).voice(.title, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                LicenseBox(text: model.licenseText, height: min(306, max(160, window.height - 376)))
                Text(Texts.licenseAfter).voice(.small, color: Theme.muted)
            }
        }
    }
}
