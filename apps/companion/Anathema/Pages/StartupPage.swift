import SwiftUI

/// Startup Disk: pick a system, or restart into it once.
struct StartupPage: View {
    @Environment(PCModel.self) private var model

    private var systems: [String] { model.startChoices.filter { $0 != PCModel.ask } }

    var body: some View {
        @Bindable var model = model
        Form {
            Section {
                if model.can(.chooseStart) {
                    Text(systems.count > 1 ? "Select the system you want this PC to start with" : "macOS is the only system on this PC")
                } else {
                    Text(systems.count > 1 ? "These are the systems on this PC" : "Anathema didn't find another system on this PC")
                    if systems.count > 1 {
                        Text("To start another one, restart and open your PC's boot menu, usually with F12, F11, F9, F8 or Esc.")
                            .foregroundStyle(.secondary)
                    }
                }
                HStack(spacing: 14) {
                    ForEach(systems, id: \.self) { system in disk(system) }
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 6)
                if systems.count > 1 && model.can(.chooseStart) {
                    Toggle(isOn: Binding { model.startWith == PCModel.ask } set: { model.choose(start: $0 ? PCModel.ask : systems[0]) }) {
                        Text("Ask every time")
                        Text(model.startWith == PCModel.ask ? "You pick a system each time this PC starts." : "You can still pick another one in your PC's boot menu.")
                    }
                }
                if let note = model.facts.startNote {
                    Text(note).foregroundStyle(.secondary)
                }
                if let once = model.facts.startOnce {
                    Text("The next restart goes to \(once).").foregroundStyle(.secondary)
                }
            }
            if !model.otherSystems.isEmpty && model.can(.restartInto) {
                Section("Switch Now") {
                    ForEach(model.otherSystems, id: \.self) { system in
                        Row(title: "Restart into \(system)", about: "Only this once.") {
                            Button("Restart…") { model.restartInto = system }.buttonStyle(.borderedProminent)
                        }
                    }
                }
            }
            HelpCorner()
        }
        // the helper may have written it after the app was opened
        .task { await (model.source as? RealSource)?.readStart(model) }
    }

    private func disk(_ system: String) -> some View {
        let chosen = model.startWith == system
        return Button { if model.can(.chooseStart) { model.choose(start: system) } } label: {
            VStack(spacing: 10) {
                // the drive as this macOS draws it
                DriveIcon().frame(width: 64, height: 64)
                Text(system).fontWeight(chosen ? .semibold : .regular).multilineTextAlignment(.center)
            }
            // narrower when there are many: four drives have to fit beside the sidebar
            .frame(minWidth: 0, maxWidth: 128, minHeight: 112)
            .background(chosen ? AnyShapeStyle(.quaternary) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 10, style: .continuous))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(chosen ? .isSelected : [])
        .allowsHitTesting(model.can(.chooseStart))
    }
}

#if DEBUG
#Preview { StartupPage().environment(PCModel.preview).formStyle(.grouped) }
#endif
