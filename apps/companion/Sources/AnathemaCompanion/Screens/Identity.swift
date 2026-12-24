import AppKit
import SwiftUI
import AnathemaKit

extension Pane {
    static let macIdentity = Pane(id: "mac-identity", title: "Mac identity", statement: "A Mac you own.") { IdentityPage() }
}

struct IdentityPage: View {
    @Environment(CompanionModel.self) private var model

    var body: some View {
        IdentityView(model: model.identity, helper: model.services?.helper, restart: { model.services?.restarter.restart() ?? false })
            // the page is macOS's own look, light or dark, up to the edge of the app's window
            .background { Color(nsColor: .windowBackgroundColor).padding(.horizontal, -20).padding(.top, -18).padding(.bottom, -12) }
            .onAppear { model.identity.refresh() }
    }
}

/// Plain system controls and text styles: they follow the light and dark look, the text size and VoiceOver by themselves.
struct IdentityView: View {
    @Bindable var model: IdentityModel
    var helper: (any UpdateHelper)?
    var restart: () -> Bool
    @State private var showWhere = false
    @State private var copied = false
    @State private var confirmRemove = false

    /// Shows all five values on a Mac with an Intel processor, in a form `MacIdentity.parse` reads.
    static let command = "system_profiler SPHardwareDataType; nvram 4D1EDE05-38C7-4A6A-9CC6-4BCCA8B38C14:MLB 4D1EDE05-38C7-4A6A-9CC6-4BCCA8B38C14:ROM"

    var body: some View {
        Form {
            switch model.state {
            case .off: off
            case .entering: entering
            case .restartToUse:
                status("arrow.clockwise.circle", .accentColor, "Restart to use this identity",
                       "It is saved on this PC. Until you restart, everything stays as it is.")
                restartButtons(remove: true)
            case .restartToRemove:
                status("arrow.clockwise.circle", .accentColor, "Restart to finish removing",
                       "The identity is gone from this PC. After a restart it uses its own details again.")
                restartButtons(remove: false)
            case .active:
                status("checkmark.circle.fill", .green, "This PC uses the identity you entered",
                       "Keep the Mac it comes from signed out of its Apple Account while this is on.")
                actions(note: Self.privacy) { removeButton(prominent: false) }
            case .damaged:
                status("exclamationmark.triangle.fill", .orange, "The saved identity can't be used",
                       "The file it is kept in is damaged, so this PC started with its own details. Remove it, then enter it again if you still want it.")
                actions { removeButton(prominent: true) }
            }
            if let f = model.failure {
                Section { Label(f, systemImage: "exclamationmark.triangle").foregroundStyle(.primary) }
            }
        }
        .formStyle(.grouped)
        .scrollContentBackground(.hidden)
        .confirmationDialog("Remove the Mac identity?", isPresented: $confirmRemove) {
            Button("Remove", role: .destructive) { Task { await model.remove(helper: helper) } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This PC uses its own details again after the next restart. Passwords you saved while the identity was on can be gone then, so copy them first. If you signed in to an Apple Account with it, sign out first.")
        }
    }

    static let privacy = "It stays on this PC, where only an administrator can read the file. Reports and logs never include it."

    // MARK: states

    @ViewBuilder private var off: some View {
        Section {
            header("desktopcomputer", .secondary, "Off", "This PC uses its own details. Most people should leave it that way.")
            VStack(alignment: .leading, spacing: 10) {
                Text("Some Apple services only work on a Mac that Apple knows. If you own a Mac with an Intel processor, this PC can use that Mac's identity instead of its own.")
                Text("That may let you sign in to iMessage, FaceTime and iCloud. It may also change nothing.")
            }
            .fixedSize(horizontal: false, vertical: true)
            .padding(.vertical, 4)
        }
        actions { Button("Enter an Identity\u{2026}") { model.enter() }.keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent) }
    }

    @ViewBuilder private var entering: some View {
        Section {
            HStack {
                Text("Copy the values, then paste them all at once.")
                Spacer()
                Button("Paste") { model.paste(NSPasteboard.general.string(forType: .string)) }
                    .accessibilityHint("Sorts the copied text into the fields below")
            }
            DisclosureGroup("Where do I find them?", isExpanded: $showWhere) {
                VStack(alignment: .leading, spacing: 10) {
                    Text("On the Mac you own, open Terminal. Paste this line and press Return. Then copy everything it shows and bring it here.")
                    Text(Self.command).font(.callout.monospaced()).textSelection(.enabled)
                    HStack {
                        Button("Copy Line") {
                            NSPasteboard.general.clearContents()
                            copied = NSPasteboard.general.setString(Self.command, forType: .string)
                        }
                        if copied { Text("Copied").foregroundStyle(.secondary) }
                    }
                    Text("Macs with an Apple processor don't have all five values.").foregroundStyle(.secondary)
                }
                .fixedSize(horizontal: false, vertical: true)
                .padding(.vertical, 6)
            }
        }
        Section {
            ForEach(MacIdentity.Field.allCases, id: \.self) { f in
                TextField(f.title, text: Binding(get: { model.draft[f] }, set: { model.draft[f] = $0; model.edited() }))
                    .autocorrectionDisabled()
                    .accessibilityLabel(f.title)
            }
        } footer: {
            if let p = model.problem { note(p).foregroundStyle(.primary) }
        }
        Section("Before you use it") {
            VStack(alignment: .leading, spacing: 10) {
                Text("A number that isn't from your own Mac can belong to somebody else.")
                Text("Apple can lock the account that's used with it. Never try it with your main Apple Account.").bold()
                Text("Apple's terms don't allow this, and Anathema can't help if Apple blocks something.")
                Text("Sign out of your Apple Account on the Mac it comes from. Don't use both at the same time.")
                Text("Passwords and passkeys saved on this PC can be missing while it's on. The ones you save while it's on can be gone after you remove it. Keep a copy of them somewhere else.").bold()
                Text("Some settings can start over too, like when the screen saver starts.")
            }
            .fixedSize(horizontal: false, vertical: true)
            .padding(.vertical, 4)
            Toggle("This is my own Mac, and I understand the risks", isOn: $model.understood).toggleStyle(.checkbox)
        }
        actions(note: Self.privacy) {
            Button("Cancel", role: .cancel) { model.cancel() }.keyboardShortcut(.cancelAction).disabled(model.working)
            Button("Use This Identity") { Task { await model.use(helper: helper) } }
                .keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent).disabled(!model.canUse)
        }
    }

    // MARK: parts

    private func status(_ symbol: String, _ colour: Color, _ title: String, _ text: String) -> some View {
        Section { header(symbol, colour, title, text) }
    }

    private func header(_ symbol: String, _ colour: Color, _ title: String, _ text: String) -> some View {
        HStack(alignment: .top, spacing: 14) {
            Image(systemName: symbol).font(.largeTitle).foregroundStyle(colour).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(.title3.weight(.semibold))
                Text(text).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.vertical, 6)
        .accessibilityElement(children: .combine)
    }

    private func note(_ s: String) -> some View {
        Text(s).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// The buttons sit below the boxes, not in one, with at most one sentence above them.
    private func actions(note text: String? = nil, @ViewBuilder _ buttons: () -> some View) -> some View {
        let buttons = buttons()
        return Section {} footer: {
            VStack(alignment: .leading, spacing: 16) {
                if let text { note(text).foregroundStyle(.secondary) }
                HStack(spacing: 10) {
                    Spacer()
                    if model.working {
                        ProgressView().controlSize(.small).accessibilityHidden(true)
                        Text(model.state == .entering ? "Saving\u{2026}" : "Removing\u{2026}").foregroundStyle(.secondary)
                    }
                    buttons
                }
                .controlSize(.large)
            }
        }
    }

    @ViewBuilder private func removeButton(prominent: Bool) -> some View {
        let b = Button("Remove Identity\u{2026}") { confirmRemove = true }.disabled(model.working)
        if prominent { b.keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent) } else { b }
    }

    private func restartButtons(remove: Bool) -> some View {
        actions(note: model.restartFailed ? "macOS didn't restart. Choose Restart from the Apple menu." : remove ? Self.privacy : nil) {
            if remove { removeButton(prominent: false) }
            Button("Restart") { model.restartFailed = !restart() }
                .keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent).disabled(model.working)
        }
    }
}

/// `--mock --snapshots DIR` draws this page too, in a real window off the screen: ImageRenderer cannot draw forms.
@MainActor
enum IdentitySnapshots {
    static let sample = MacIdentity(model: "Example1,1", serial: "EXAMPLE00001", boardSerial: "EXAMPLEBOARD00001",
                                    uuid: "00112233-4455-6677-8899-AABBCCDDEEFF", rom: "0A0B0C0D0E0F")

    static func model(_ s: IdentityModel.State) -> IdentityModel {
        func saved(_ on: Bool, _ session: String) -> IdentityResult { IdentityResult(request: "x", ok: true, on: on, session: session) }
        let m: IdentityModel
        switch s {
        case .off, .entering: m = IdentityModel(store: MockIdentityStore())
        case .restartToUse: m = IdentityModel(store: MockIdentityStore(last: saved(true, "mock")))
        case .restartToRemove: m = IdentityModel(store: MockIdentityStore(started: .on, last: saved(false, "mock")))
        case .active: m = IdentityModel(store: MockIdentityStore(started: .on, last: saved(true, "earlier")))
        case .damaged: m = IdentityModel(store: MockIdentityStore(started: .damaged, last: saved(true, "earlier")))
        }
        m.refresh()
        if s == .entering { m.enter() }
        return m
    }

    static func renderAll(to dir: String) async {
        let states: [(String, IdentityModel.State)] = [("off", .off), ("entering", .entering), ("restart-to-use", .restartToUse),
                                                       ("active", .active), ("restart-to-remove", .restartToRemove), ("damaged", .damaged)]
        for dark in [false, true] {
            for (name, s) in states {
                let m = model(s)
                if s == .entering { m.draft = sample; m.understood = true }
                await draw(m, "\(dir)/identity-\(name)-\(dark ? "dark" : "light").png", dark: dark, height: s == .entering ? 900 : 420)
            }
        }
        let half = model(.entering); half.paste("Type: Example1,1\nSerial: EXAMPLE00001\nSmUUID: 00112233-4455-6677-8899-AABBCCDDEEFF")
        await draw(half, "\(dir)/identity-half-pasted-light.png", dark: false, height: 900)
    }

    private static func draw(_ m: IdentityModel, _ path: String, dark: Bool, height: CGFloat) async {
        let view = IdentityView(model: m, helper: MockHelper(), restart: { true }).background(Color(nsColor: .windowBackgroundColor))
        let host = NSHostingView(rootView: view)
        let window = NSWindow(contentRect: NSRect(x: -5000, y: -5000, width: 640, height: height), styleMask: [.titled], backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.contentView = host
        window.orderFrontRegardless()
        try? await Task.sleep(for: .milliseconds(400))
        guard let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { return }
        host.cacheDisplay(in: host.bounds, to: rep)
        window.orderOut(nil)
        try? rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: path))
        print("wrote \(path)")
    }
}
