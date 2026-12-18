import SwiftUI
import AnathemaKit
import AnathemaUI

struct WelcomeView: View {
    var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .center, spacing: 24) {
                VStack(alignment: .leading, spacing: 8) {
                    Text(Texts.welcomeLead).voice(.lead).fixedSize(horizontal: false, vertical: true)
                    Text(Texts.welcomeBody).voice(.title, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                PixelArt(grid: Art.welcome, label: "A desktop computer and a red USB drive")
                    .frame(width: 155)
            }
            Rule()
            Text(Texts.beforeYouBegin).sys(.caption, bold: true)
                .accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Texts.beforeItems, id: \.self) { item in
                    HStack(alignment: .firstTextBaseline, spacing: 0) {
                        Rectangle().fill(Theme.ink).frame(width: 7, height: 7).offset(y: -4)
                            .frame(width: 22, alignment: .leading)
                        Text(item).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                    }
                    .frame(maxWidth: 640, alignment: .leading)
                    .accessibilityElement(children: .combine)
                }
            }
            Rule()
            if model.coreMissing {
                Notice(Texts.coreMissing)
                HStack(spacing: 16) {
                    SysLink(title: Texts.openDownloadPage) { model.openLink(InstallerLinks.downloads) }
                    SysLink(title: Texts.licenses) { model.dialog = .licenses }
                }
            } else {
                Notice(Texts.earlyResearch)
                HStack(spacing: 16) {
                    SysLink(title: Texts.knownLimitations) { model.dialog = .limitations }
                    SysLink(title: Texts.projectFAQ) { model.openFAQ() }
                    SysLink(title: Texts.licenses) { model.dialog = .licenses }
                }
            }
        }
        .task { await model.checkForUpdate() }
    }
}
