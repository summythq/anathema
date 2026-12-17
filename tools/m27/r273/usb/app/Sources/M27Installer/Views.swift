import AppKit
import SwiftUI
import AnathemaUI
import M27InstallerKit

/// The frame of the main installer (apps/shared/DESIGN.md 3), around the steps of this one.
enum Step: Int, CaseIterable {
    case warnings, choose, install, done

    var title: String {
        switch self {
        case .warnings: return "Read this first"
        case .choose: return "Choose a disk"
        case .install: return "Install"
        case .done: return "Restart"
        }
    }

    var headline: String {
        switch self {
        case .warnings: return "Read before you continue."
        case .choose: return "Install macOS 27."
        case .install: return "Installing."
        case .done: return "Installed."
        }
    }
}

extension Model {
    var step: Step { !accepted ? .warnings : succeeded ? .done : installing ? .install : .choose }
}

struct RootView: View {
    @Bindable var model: Model
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        GeometryReader { geo in
            ZStack {
                Theme.desk.ignoresSafeArea()
                HStack(alignment: .top, spacing: 24) {
                    Sidebar(current: model.step)
                        .frame(width: geo.size.width >= 875 ? 208 : 176)
                    VStack(alignment: .trailing, spacing: 0) {
                        Headline(text: model.step.headline, short: geo.size.height < 610)
                            .padding(.trailing, 4).padding(.bottom, 16)
                        WindowPanel(title: model.step.title + (model.dry ? " [DRY RUN]" : "")) {
                            VStack(spacing: 0) {
                                PanelBody(model: model, short: geo.size.height < 610)
                                    .frame(maxHeight: .infinity)
                                Rule()
                                Footer(model: model)
                            }
                        }
                        .padding(.trailing, Theme.drop).padding(.bottom, Theme.drop)
                    }
                }
                .padding(.top, 40).padding(.leading, 30).padding(.trailing, 29).padding(.bottom, 23)
                if model.question != nil { Theme.ink.opacity(0.4).ignoresSafeArea().allowsHitTesting(false) }
            }
            .environment(\.windowSize, geo.size)
        }
        .environment(\.lineColor, contrast == .increased ? Theme.ink : Theme.rule)
        .frame(minWidth: 760, minHeight: 560)
        .sheet(item: $model.question) { q in
            QuestionView(model: model, question: q)
                .padding(24)
                .environment(\.lineColor, contrast == .increased ? Theme.ink : Theme.rule)
                .presentationBackground(Theme.desk)
        }
    }
}

struct Headline: View {
    var text: String
    var short: Bool

    var body: some View {
        ViewThatFits(in: .horizontal) {
            if !short { line(52) }
            line(38)
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(text)
        .accessibilityAddTraits(.isHeader)
        .accessibilityHeading(.h1)
    }

    private func line(_ size: CGFloat) -> some View {
        Text(text).font(AppFonts.serif(size)).foregroundColor(Theme.ink).lineLimit(1).fixedSize()
    }
}

struct Sidebar: View {
    var current: Step

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                PixelArt(grid: Art.mark)
                Text("Anathema").sys(.brand, bold: true)
            }
            .padding(.top, 8).padding(.bottom, 24)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Step.allCases, id: \.rawValue) { s in
                    HStack(spacing: 0) {
                        marker(s).frame(width: 24, alignment: .leading)
                        Text(s.title)
                            .font(AppFonts.sys(SysStyle.body.size, bold: s == current))
                            .foregroundColor(s == current ? Theme.ink : Theme.muted)
                            .lineLimit(1)
                    }
                    .frame(height: 37, alignment: .leading)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("Step \(s.rawValue + 1) of \(Step.allCases.count), \(s.title), \(state(s))")
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Steps")
            Spacer()
            VStack(alignment: .leading, spacing: 2) {
                Text("macOS 27  /  Beta").sys(.small, color: Theme.muted)
                Text("Live installer").sys(.small, color: Theme.muted)
            }
            .accessibilityElement(children: .combine)
        }
    }

    private func state(_ s: Step) -> String {
        s == current ? "current" : (s.rawValue < current.rawValue ? "complete" : "later")
    }

    @ViewBuilder private func marker(_ s: Step) -> some View {
        if s == current {
            Rectangle().fill(Theme.ink).frame(width: 12, height: 12)
        } else if s.rawValue < current.rawValue {
            Rectangle().fill(Theme.muted).frame(width: 8, height: 8).frame(width: 12, height: 12)
        } else {
            Rectangle().fill(Theme.desk).overlay(Rectangle().strokeBorder(Theme.muted, lineWidth: 2)).frame(width: 12, height: 12)
        }
    }
}

struct PanelBody: View {
    @Bindable var model: Model
    var short: Bool

    var body: some View {
        ScrollViewReader { proxy in
            // Snapshots cannot scroll: open at the end where the window would have scrolled to the field.
            Scroller(startAtEnd: model.step == .choose && model.selected != nil && model.statusKind != .failure) {
                VStack(alignment: .leading, spacing: 12) {
                    switch model.step {
                    case .warnings: WarningsBody(model: model)
                    case .choose: ChooseBody(model: model)
                    case .install, .done: RunBody(model: model, logHeight: short ? 190 : 280)
                    }
                }
                .padding(.horizontal, 24).padding(.vertical, short ? 12 : 20)
                .frame(maxWidth: .infinity, alignment: .topLeading)
            }
            .id(model.step)
            .onChange(of: model.focusField) { _, _ in
                DispatchQueue.main.async { proxy.scrollTo("confirm", anchor: .bottom) }
            }
        }
    }
}

struct WarningsBody: View {
    @Bindable var model: Model

    var body: some View {
        Text("Read before you continue: anathema macOS 27 beta").voice(.title)
            .fixedSize(horizontal: false, vertical: true)
        Text("Tick every box to confirm you understand. If anything here is not OK for you, quit now: nothing has been changed.")
            .voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
        Rule()
        ForEach(warnings.indices, id: \.self) { i in
            Tick(isOn: $model.ticks[i], label: warnings[i])
        }
    }
}

struct ChooseBody: View {
    @Bindable var model: Model

    var body: some View {
        Notice("Warning: installing erases what you choose, and everything on it is lost. A disk is erased completely. "
            + "A partition means two partitions are erased, that one and the startup partition before it, "
            + "and other systems that start from it will stop booting. "
            + "The system you booted from this USB stick is copied onto your choice.")
        Text("Choose the disk to install onto:").sys(.caption, bold: true)
            .accessibilityAddTraits(.isHeader)
        StatusView(model: model)
        if model.detailsOffered {
            HStack(spacing: 16) {
                SysLink(title: model.logVisible ? "Hide Details" : "Show Details") { model.toggleDetails() }
            }
            if model.logVisible { LogView(text: model.log).frame(height: 190) }
        }
        VStack(spacing: 8) {
            ForEach(model.targets) { d in
                TargetCard(target: d, selected: d.id == model.selectedID) { model.select(d.id) }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Disks and partitions")
        VStack(alignment: .leading, spacing: 8) {
            Text(Confirmation.label(model.selected)).voice(.body)
                .fixedSize(horizontal: false, vertical: true)
            ConfirmField(model: model).frame(maxWidth: 320)
        }
        .id("confirm")
        Notice("This is the live installer. It runs from the stick and isn't meant for daily use. "
            + "Install to your disk, then restart and remove the stick. It is slow here, and that is expected. "
            + "There may be no Wi-Fi: use Ethernet if you can. The install does not need the internet.", kind: .note)
    }
}

/// The drive card of DESIGN.md 5.11, with the columns of the old disk list.
struct TargetCard: View {
    var target: Target
    var selected: Bool
    var choose: () -> Void
    @FocusState private var focused: Bool
    @State private var hovering = false

    var body: some View {
        Button(action: choose) {
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(target.model).voice(.item).fixedSize(horizontal: false, vertical: true)
                    Text("\(target.id)  /  \(target.sizeText)  /  \(target.kind)").sys(.label, color: Theme.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(target.contents).voice(.small, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Text(selected ? "Selected" : "Select").sys(.body, bold: true)
            }
            .padding(.horizontal, 14).padding(.top, 10).padding(.bottom, 12)
            .background(selected || hovering ? Theme.pale : Theme.paper)
            .overlay(Rectangle().strokeBorder(selected ? Theme.ink : Theme.rule, lineWidth: Theme.border))
            .overlay { if focused { FocusRing(cornerRadius: 0, gap: 1) } }
            .contentShape(Rectangle())
            .multilineTextAlignment(.leading)
        }
        .buttonStyle(.plain)
        .focused($focused)
        .focusEffectDisabled()
        .onHover { hovering = $0 }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(target.id), \(target.model), \(target.sizeText), \(target.kind). \(target.contents)")
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }
}

struct ConfirmField: View {
    @Bindable var model: Model
    @FocusState private var focused: Bool
    @Environment(\.isSnapshot) private var snapshot

    var body: some View {
        Group {
            if snapshot {
                Text(model.typed.isEmpty ? "diskN" : model.typed)
                    .sys(.body, color: model.typed.isEmpty ? Theme.muted : Theme.ink)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                TextField("", text: $model.typed,
                          prompt: Text("diskN").foregroundColor(Theme.muted).font(AppFonts.sys(SysStyle.body.size)))
                    .textFieldStyle(.plain).font(AppFonts.sys(SysStyle.body.size)).foregroundColor(Theme.ink)
                    .autocorrectionDisabled().focused($focused)
            }
        }
        .padding(.horizontal, 10).padding(.vertical, 8)
        .frame(minHeight: 38)
        .background(model.confirmEnabled ? Theme.paper : Theme.pale)
        .overlay(Rectangle().strokeBorder(model.confirmEnabled ? Theme.ink : Theme.rule, lineWidth: Theme.border))
        .overlay { if focused { FocusRing(cornerRadius: 0, gap: 3) } }
        .focusEffectDisabled()
        .disabled(!model.confirmEnabled)
        .accessibilityLabel("Disk identifier to confirm the erase")
        // the field has only just been enabled: focus it on the next turn
        .onChange(of: model.focusField) { _, _ in DispatchQueue.main.async { focused = true } }
    }
}

struct StatusView: View {
    var model: Model

    var body: some View {
        switch model.statusKind {
        case .info:
            text.voice(.small, color: Theme.muted)
        case .progress:
            text.sys(.label)
        case .success:
            Notice(kind: .note) { text.voice(.body, color: Theme.ink2) }
        case .warning, .failure:
            Notice(kind: .warning) { text.voice(.body, color: Theme.ink2) }
        }
    }

    private var text: some View { Text(model.status).fixedSize(horizontal: false, vertical: true) }
}

struct RunBody: View {
    var model: Model
    var logHeight: CGFloat

    var body: some View {
        StatusView(model: model)
        if model.barVisible {
            HardProgressBar(fraction: model.fraction, label: "Installation progress")
        }
        if model.logVisible {
            LogView(text: model.log).frame(height: logHeight)
        }
    }
}

/// The script's output as selectable text that stays at its end (ImageRenderer cannot draw AppKit views).
struct LogView: View {
    var text: String
    @Environment(\.isSnapshot) private var snapshot

    var body: some View {
        Group {
            if snapshot {
                GeometryReader { geo in
                    Text(text).machine().padding(8)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(width: geo.size.width, height: geo.size.height, alignment: .bottomLeading)
                        .clipped()
                }
            } else {
                LogText(text: text)
            }
        }
        .background(Theme.paper)
        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: 1))
    }
}

struct LogText: NSViewRepresentable {
    var text: String

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        if let view = scroll.documentView as? NSTextView {
            view.isEditable = false
            view.textContainerInset = NSSize(width: 4, height: 6)
            view.setAccessibilityLabel("Installation log")
        }
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView, view.string != text else { return }
        let attributes: [NSAttributedString.Key: Any] = [.font: AppFonts.monoNSFont(11), .foregroundColor: NSColor.textColor]
        let have = view.string as NSString
        if have.length > 0, text.hasPrefix(view.string) {
            // appending keeps what the person has selected
            view.textStorage?.append(NSAttributedString(string: (text as NSString).substring(from: have.length), attributes: attributes))
        } else {
            view.textStorage?.setAttributedString(NSAttributedString(string: text, attributes: attributes))
        }
        view.scrollRangeToVisible(NSRange(location: (view.string as NSString).length, length: 0))
    }
}

struct Footer: View {
    var model: Model

    var body: some View {
        HStack(spacing: 12) {
            if model.step == .choose {
                SysLink(title: "Rescan disks") { model.rescan() }
            }
            Spacer(minLength: 12)
            switch model.step {
            case .warnings:
                SysButton(title: "I understand, continue") { model.proceed() }
                // the safe button is the default
                SysButton(title: "Quit", kind: .primary, returnKey: true) { NSApp.terminate(nil) }
            case .choose:
                SysButton(title: "Erase and Install", kind: .danger) { model.askToErase() }.disabled(!model.canErase)
            case .install:
                SysButton(title: "Erase and Install", kind: .danger) {}.disabled(true)
            case .done:
                SysButton(title: "Restart", kind: .primary) { model.restart() }
            }
        }
        .padding(.leading, 20).padding(.top, 12).padding(.bottom, 12).padding(.trailing, 16)
        .frame(minHeight: 48)
    }
}

struct QuestionView: View {
    var model: Model
    var question: Question

    var body: some View {
        switch question {
        case .tickEveryBox:
            DialogPanel(title: "Every box must be ticked to continue.", width: 520) {
                EmptyView()
            } buttons: {
                SysButton(title: "OK", kind: .primary, returnKey: true) { model.question = nil }
            }
        case .erase(let d):
            DialogPanel(title: Confirmation.question(d), width: 560) {
                Notice(Confirmation.consequence(d))
            } buttons: {
                SysButton(title: "Erase and Install", kind: .danger) { model.erase(d) }
                // the safe button is the default
                SysButton(title: "Cancel", kind: .primary, returnKey: true) { model.question = nil }
            }
            .onExitCommand { model.question = nil }
        case .failed(let what):
            DialogPanel(title: "The installation didn't finish.", width: 520) {
                Notice(what)
            } buttons: {
                SysButton(title: "Show Details") { model.question = nil; model.toggleDetails() }
                SysButton(title: "Rescan", kind: .primary, returnKey: true) { model.question = nil; model.rescan() }
            }
        }
    }
}
