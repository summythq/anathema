import SwiftUI
import AnathemaKit
import AnathemaUI

struct WelcomeView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(Texts.welcome).voice(23).fixedSize(horizontal: false, vertical: true)
            if model.backend is MissingCoreBackend {
                HazardBox { Text("A part of this app is missing. Download the installer again.").voice(19) }
            }
            Text("What does not work yet").sysText(14, bold: true).padding(.top, 4)
            VStack(alignment: .leading, spacing: 5) {
                ForEach(model.limitations, id: \.text) { item in
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Rectangle().fill(Theme.ink).frame(width: 6, height: 6).offset(y: -3)
                        Text(item.text).voice(20)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
            Spacer(minLength: 0)
        }
        .task { await model.checkForUpdate() }
    }
}
