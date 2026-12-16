import SwiftUI
import AnathemaKit
import AnathemaUI

struct AccountView: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("The installed Mac never logs in by itself. Choose the name and password you will use at its login window.").voice(20)
            HStack(alignment: .top, spacing: 16) {
                VStack(alignment: .leading, spacing: 4) {
                    FieldBox(label: "User name", text: $model.username)
                    Problem(text: model.usernameProblem)
                }
                VStack(alignment: .leading, spacing: 4) {
                    FieldBox(label: "Password", text: $model.password, secure: true)
                    FieldBox(label: "Password again", text: $model.passwordAgain, secure: true)
                    Problem(text: model.passwordProblem)
                }
            }
            Text("The password stays in this app's memory while the stick is built. It is never saved or logged.").voice(17, color: Theme.ink2)
            if !model.spaceOK {
                HazardBox {
                    Text("Not enough free space").sysText(14, bold: true)
                    Text("Building needs \(Safety.formatSize(Int(Safety.requiredFreeBytes))) free on the disk that holds your Anathema folder. This Mac has \(model.freeBytes.map { Safety.formatSize(Int($0)) } ?? "an unknown amount").")
                        .voice(18)
                }
                SysButton(title: "Check again", isDefault: true) { model.refreshSpace() }
            } else if let free = model.freeBytes {
                Text("Free space: \(Safety.formatSize(Int(free))). That is enough.").sysText(13, color: Theme.ink3)
            }
            Spacer(minLength: 0)
        }
    }
}

struct Problem: View {
    var text: String?
    var body: some View {
        if let text { Text(text).sysText(13, color: Theme.blade) } else { Text(" ").sysText(13) }
    }
}
