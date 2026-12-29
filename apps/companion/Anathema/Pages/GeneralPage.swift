import SwiftUI

struct GeneralPage: View {
    @Environment(PCModel.self) private var model

    var body: some View {
        Form {
            Section {
                HeaderCard(page: .general, about: "Updates, which system starts, and how Anathema behaves on this PC.")
            }
            Section {
                OpenRow(page: .yourPC)
                OpenRow(page: .updates) { if !model.updates.isEmpty { Text("\(model.updates.count) available") } }
                OpenRow(page: .startup) { Text(model.startWith) }
            }
            Section { OpenRow(page: .menuBar) }
        }
    }
}

struct MenuBarPage: View {
    @Environment(PCModel.self) private var model
    @AppStorage("showInMenuBar") private var showInMenuBar = true
    @AppStorage("menuBarNumber") private var number = MenuBarNumber.Shows.nothing
    @AppStorage("menuLoad") private var load = true
    @AppStorage("menuRestart") private var restart = true
    @AppStorage("menuSaves") private var saves = true
    @State private var atLogin = LoginItem().on
    @State private var refused = false

    var body: some View {
        Form {
            Section {
                Toggle("Show Anathema in the menu bar", isOn: $showInMenuBar)
                Picker("Next to the icon", selection: $number) {
                    ForEach(MenuBarNumber.Shows.allCases, id: \.self) { Text($0.rawValue) }
                }
                .disabled(!showInMenuBar)
                Toggle(isOn: Binding { atLogin } set: { on in
                    do { try LoginChoice().choose(on) } catch { refused = true }
                    atLogin = LoginItem().on
                }) {
                    Text("Open Anathema when you log in")
                    Text("The performance log only runs while Anathema is open.")
                }
            }
            Section {} footer: { Text("If you don't see the icon, the menu bar may be full, or Anathema is turned off in System Settings, under Menu Bar.") }
            Section("In the Menu") {
                Toggle("How busy your PC is", isOn: $load)
                if model.can(.restartInto) { Toggle("Restart into another system", isOn: $restart) }
                if model.can(.goBack) { Toggle("Save and go back", isOn: $saves) }
            }
            .disabled(!showInMenuBar)
            HelpCorner()
        }
        .onAppear { atLogin = LoginItem().on }
        .onChange(of: showInMenuBar) {
            MainWindow.shared.iconSwitched(showInMenuBar)
            atLogin = LoginItem().on
        }
        .alert("macOS didn't allow that", isPresented: $refused) { Button("OK") {} } message: {
            Text("Look in System Settings, under General, Login Items & Extensions.")
        }
    }
}

#if DEBUG
#Preview { GeneralPage().environment(PCModel.preview).formStyle(.grouped) }
#endif
