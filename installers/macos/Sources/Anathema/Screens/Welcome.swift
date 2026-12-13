import SwiftUI
import AnathemaKit

struct WelcomeView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(Texts.welcome).voice(23)
            if model.backend is MissingCoreBackend {
                HazardBox { Text("The anathema-core program is missing from this app. Download the installer again.").voice(19) }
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
            TextLink(title: "Read the FAQ", url: Texts.faqURL)
            Spacer(minLength: 0)
        }
    }
}
