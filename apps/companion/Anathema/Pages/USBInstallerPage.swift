import AnathemaEngine
import SwiftUI

/// Writes an Anathema installer onto a USB drive. It names the drive and asks before it erases anything.
struct USBInstallerPage: View {
    @Environment(PCModel.self) private var model
    @Environment(\.openURL) private var openURL
    @State private var chosen: USBDrive.ID?
    @State private var version = ""
    @State private var asking = false

    private var drive: USBDrive? { model.usbDrives.first { $0.id == chosen && $0.fits } }

    var body: some View {
        Form {
            Section {
                HeaderCard(page: .usbInstaller, about: "Put Anathema on a USB drive to install it on another PC, or to fix this one.")
            }
            if !model.can(.makeInstaller) {
                elsewhere
            } else {
                switch model.flashStep {
                case .choosing: choices
                case .working(let part): working(part)
                case .done: done
                }
            }
            HelpCorner()
        }
        .onChange(of: model.installerVersions, initial: true) { version = model.installerVersions.first ?? "" }
        .task(id: model.situation == .loading) {
            guard model.can(.makeInstaller), model.situation != .loading else { return }
            model.openInstaller()
            await model.watchUSBDrives()
        }
        .onChange(of: model.usbDrives) { if drive == nil { asking = false } }
        .alert("Erase “\(drive?.name ?? "")”?", isPresented: $asking) {
            Button("Erase and Continue", role: .destructive) { if let drive { model.makeInstaller(onto: drive, version: version) } }
            Button("Cancel", role: .cancel) {}
        } message: {
            if let drive { Text("Everything on this \(drive.size) USB drive is deleted: \(drive.holdsInSentence). This can't be undone.") }
        }
    }

    /// The app can't write a drive itself, so it says where that is done.
    private var elsewhere: some View {
        Section {
            Row(title: "Use the Anathema installer", about: "This app can't make the drive. The installer for Windows, Linux and Mac is on the releases page.",
                symbol: "externaldrive") {
                Button("Open Releases Page…") { openURL(URL(string: "https://github.com/summythq/anathema/releases")!) }
            }
        }
    }

    @ViewBuilder private var choices: some View {
        Section {
            if model.usbListFailed {
                Row(title: "The USB drives can't be listed", about: "Unplug the drive and plug it in again. If that doesn't help, restart this PC.",
                    symbol: "externaldrive.badge.exclamationmark") { EmptyView() }
            } else if model.usbDrives.isEmpty {
                Row(title: "Plug in a USB drive", about: "It shows up here by itself. 8 GB or more is best.", symbol: "externaldrive") { ProgressView().controlSize(.small) }
            }
            ForEach(model.usbDrives) { drive in
                Button { chosen = drive.id } label: {
                    HStack(spacing: 10) {
                        DriveIcon(outside: true).frame(width: 32, height: 32)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(drive.name)
                            Text(drive.fits ? "\(drive.size). On it now: \(drive.holdsInSentence)" : "\(drive.size). \(drive.problem ?? "Too small, use one with 2 GB or more")")
                                .font(.subheadline).foregroundStyle(.secondary)
                        }
                        Spacer()
                        if self.drive == drive { Image(systemName: "checkmark").fontWeight(.semibold).foregroundStyle(.tint) }
                    }
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .disabled(!drive.fits)
                .accessibilityAddTraits(self.drive == drive ? .isSelected : [])
            }
        } header: { Text("USB Drive") } footer: {
            Text("Only USB drives are listed, never the drives inside this PC.")
        }

        make
    }

    @ViewBuilder private var make: some View {
        Section {
            if model.installerVersions.count > 1 {
                Picker("Version", selection: $version) {
                    ForEach(model.installerVersions, id: \.self) { Text($0 == model.installerVersions[0] ? "Anathema \($0), the newest" : "Anathema \($0)").tag($0) }
                }
            } else {
                LabeledContent("Version", value: version.isEmpty ? "Not known yet" : "Anathema \(version), the newest")
            }
        } footer: {
            HStack {
                if let why = notYet { Text(why).fixedSize(horizontal: false, vertical: true) }
                Spacer()
                if model.installerVersions.isEmpty && model.installerProblem != nil {
                    Button("Try Again") { model.openInstaller() }.controlSize(.large)
                }
                Button("Make Installer…") { asking = true }
                    .buttonStyle(.borderedProminent).controlSize(.large)
                    .disabled(drive == nil || version.isEmpty || model.situation == .offline || !model.facts.administrator)
            }
            .padding(.top, 8)
        }
    }

    private var notYet: String? {
        if model.situation == .offline { return "Connect to the internet first." }
        if !model.facts.administrator { return "Only an administrator can make the drive. Log in as one and open Anathema." }
        if let problem = model.installerProblem { return problem }
        return version.isEmpty ? "Looking for the newest installer…" : nil
    }

    private func working(_ part: Double) -> some View {
        let writing = part >= PCUSBInstaller.writingFrom
        return Section {
            VStack(alignment: .leading, spacing: 8) {
                Text(!writing ? "Downloading Anathema \(model.installerVersion)…" : part < 0.85 ? "Writing to \(model.installerTarget?.name ?? "the drive")…" : "Checking the drive…").font(.headline)
                ProgressView(value: part)
                HStack {
                    Text(writing ? "Enter your password if asked, and keep the drive plugged in. It can't be stopped while it's being written." : "Keep the drive plugged in.")
                        .font(.subheadline).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button("Stop") { model.stopInstaller() }.disabled(writing)
                }
            }
            .padding(.vertical, 4)
        }
    }

    private var done: some View {
        Section {
            Row(title: "Your USB drive is ready", about: "Plug it into the other PC and start that PC from it. Its boot menu is often F12, F11 or Esc.", symbol: "checkmark.circle.fill", color: .green) {
                Button("Done") { chosen = nil; model.newInstaller() }.buttonStyle(.borderedProminent)
            }
        }
    }
}

#if DEBUG
#Preview { USBInstallerPage().environment(PCModel.preview).formStyle(.grouped) }
#endif
