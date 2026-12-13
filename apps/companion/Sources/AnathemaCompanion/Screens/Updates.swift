import SwiftUI
import AnathemaKit
import AnathemaUI

struct UpdatesView: View {
    @Environment(CompanionModel.self) private var model
    @Environment(\.openURL) private var openURL

    var body: some View {
        @Bindable var model = model
        Scrolling {
            VStack(alignment: .leading, spacing: 14) {
                status
                Toggle(isOn: $model.autoCheck) {
                    Text("Check for updates automatically").font(AppFonts.sys(15, bold: true)).foregroundStyle(Theme.ink)
                }
                .toggleStyle(CheckboxStyle())
                Text("When this is on, Anathema asks GitHub once when it opens whether a new version exists. GitHub can see your IP address, like any website you visit. Nothing else is sent: no name, no list of your hardware, no identifier.")
                    .voice(18, color: Theme.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                if !model.autoCheck {
                    HazardBox {
                        Text("You will miss fixes.").sysText(14, bold: true)
                        Text("Automatic checks are off. You can still press Check now whenever you like.").voice(18)
                    }
                }
            }
            .padding(.trailing, 4).padding(.bottom, 12)
        }
    }

    @ViewBuilder private var status: some View {
        switch model.update {
        case .available(let u):
            Text("A new version of Anathema is available.").voice(23).accessibilityAddTraits(.isHeader)
            Text("Version \(u.version)").sysText(14, bold: true)
            if let notes = u.notes { Text(notes).voice(19, color: Theme.ink2).fixedSize(horizontal: false, vertical: true) }
            HStack {
                SysButton(title: "Open the update page", isDefault: true) { openURL(model.releasePageURL) }
                SysButton(title: "Check now") { Task { await model.checkForUpdates(manual: true) } }
            }
        case .upToDate:
            Text("You are up to date.").voice(23).accessibilityAddTraits(.isHeader)
            SysButton(title: "Check now", isDefault: true) { Task { await model.checkForUpdates(manual: true) } }
        case .checking:
            Text("Checking\u{2026}").voice(23)
        case .couldNotCheck:
            Text("Could not check right now.").voice(23).accessibilityAddTraits(.isHeader)
            Text("Check your internet connection and try again.").voice(19, color: Theme.ink2)
            SysButton(title: "Check now", isDefault: true) { Task { await model.checkForUpdates(manual: true) } }
        case .unchecked:
            Text(model.autoCheck ? "Not checked yet." : "Automatic checks are off.").voice(23).accessibilityAddTraits(.isHeader)
            SysButton(title: "Check now", isDefault: true) { Task { await model.checkForUpdates(manual: true) } }
        }
    }
}
