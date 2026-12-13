import SwiftUI
import AnathemaKit
import AnathemaUI

struct LicenseView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            switch model.licenseState {
            case .idle, .loading:
                Text("Asking Apple for its license\u{2026}").sysText(15)
                Spacer()
            case .failed(let failure):
                ErrorPanel(failure: failure, detailsOpen: model.openDetailsItem == "error") { Task { await model.loadLicense() } }
                Spacer()
            case .ready:
                Text("Apple's license for macOS. Read it, then press Agree if you accept it.").voice(19)
                Scroller {
                    Text(model.licenseText)
                        .voice(17, color: Theme.ink2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(12)
                        .textSelection(.enabled)
                }
                .background(Theme.white)
                .overlay(Rectangle().strokeBorder(Theme.rule, lineWidth: Theme.line))
                .accessibilityLabel("Apple's license text")
            }
        }
    }
}
