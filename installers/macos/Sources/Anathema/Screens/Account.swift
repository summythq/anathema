import SwiftUI
import AnathemaKit
import AnathemaUI

struct AccountView: View {
    @Bindable var model: InstallerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 8) {
                Text(Texts.accountTitle).voice(.title).fixedSize(horizontal: false, vertical: true)
                Text(Texts.accountSub).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: 640, alignment: .leading)
            FieldBox(label: Texts.userName, placeholder: Texts.userNamePlaceholder, text: $model.username, maxLength: 31,
                     onBlur: { model.accountBlurred(.user) })
                .frame(maxWidth: 420)
            HStack(alignment: .top, spacing: 16) {
                FieldBox(label: Texts.password, text: $model.password, secure: true, onBlur: { model.accountBlurred(.password) })
                FieldBox(label: Texts.repeatPassword, text: $model.passwordAgain, secure: true, onBlur: { model.accountBlurred(.repeatPassword) })
            }
            Problem(text: model.accountLine.text, good: model.accountLine.isGood)
            Rule()
            spaceBlock
        }
        .onChange(of: model.username) { model.accountEdited(.user) }
        .onChange(of: model.password) { model.accountEdited(.password) }
        .onChange(of: model.passwordAgain) { model.accountEdited(.repeatPassword) }
    }

    @ViewBuilder private var spaceBlock: some View {
        VStack(alignment: .leading, spacing: 8) {
            if model.freeBytes == nil && !model.spaceChecked {
                Text(Texts.checkingSpace).voice(.body, color: Theme.muted)
            } else if !model.spaceOK {
                Notice(kind: .warning) {
                    Text(Texts.spaceShort(free: model.freeText, need: model.needText)).voice(.body, color: Theme.ink2)
                    Text("Free up some space, then choose Check again.").voice(.body, color: Theme.ink2)
                }
            } else {
                Text(Texts.spaceEnough(free: model.freeText, need: model.needText)).voice(.small, color: Theme.ink2)
            }
            Text(Texts.spaceWhere).voice(.small, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
            if !model.compilerOK {
                Notice(kind: .warning) {
                    Text(Texts.compilerMissing).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                    Text(Texts.compilerHowTo).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }
}
