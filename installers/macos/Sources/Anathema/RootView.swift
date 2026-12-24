import AppKit
import SwiftUI
import AnathemaKit
import AnathemaUI

extension AppDialog: Identifiable { public var id: Self { self } }

struct RootView: View {
    @Bindable var controller: FlashController
    @Environment(\.colorSchemeContrast) private var contrast
    @AccessibilityFocusState private var headlineFocused: Bool

    var body: some View {
        GeometryReader { geo in
            let wide = geo.size.width >= 875
            ZStack {
                Theme.desk.ignoresSafeArea()
                HStack(alignment: .top, spacing: 24) {
                    StepList(current: controller.stage)
                        .frame(width: wide ? 208 : 176)
                        .allowsHitTesting(false)
                    VStack(alignment: .trailing, spacing: 0) {
                        Headline(text: controller.stage.headline, short: geo.size.height < 610)
                            .accessibilityFocused($headlineFocused)
                            .padding(.trailing, 4).padding(.bottom, 16)
                        WindowPanel(title: controller.stage.title) {
                            VStack(spacing: 0) {
                                Scroller {
                                    ScreenBody(controller: controller)
                                        .padding(.horizontal, 24).padding(.vertical, 20)
                                        .frame(maxWidth: .infinity, alignment: .topLeading)
                                }
                                .id(controller.stage.rawValue)
                                .frame(maxHeight: .infinity)
                                Rule()
                                Footer(controller: controller)
                            }
                        }
                        .padding(.trailing, Theme.drop).padding(.bottom, Theme.drop)
                    }
                }
                .padding(.top, 40).padding(.leading, 30).padding(.trailing, 29).padding(.bottom, 23)
                if controller.dialog != nil { Theme.ink.opacity(0.4).ignoresSafeArea().allowsHitTesting(false) }
            }
            .environment(\.windowSize, geo.size)
        }
        .environment(\.lineColor, contrast == .increased ? Theme.ink : Theme.rule)
        .frame(minWidth: 760, minHeight: 560)
        .sheet(item: $controller.dialog) { d in
            DialogHost(controller: controller, dialog: d)
                .environment(\.lineColor, contrast == .increased ? Theme.ink : Theme.rule)
                .presentationBackground(Theme.desk)
                .interactiveDismissDisabled(d == .keepWriting)
        }
        .onExitCommand { if controller.stage == .confirm { controller.backToDrives() } }
        .task(id: controller.stage.rawValue) {
            // A screen reader reads the new screen: focus goes to the headline.
            headlineFocused = false
            try? await Task.sleep(for: .milliseconds(150))
            headlineFocused = true
        }
    }
}

/// One line, never wraps, never truncates. If 52 does not fit it drops to 38.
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

struct StepList: View {
    var current: Stage

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                PixelArt(grid: Art.mark)
                Text("Anathema").sys(.brand, bold: true)
            }
            .padding(.top, 8).padding(.bottom, 24)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Stage.allCases, id: \.rawValue) { s in
                    HStack(spacing: 0) {
                        marker(for: s).frame(width: 24, alignment: .leading)
                        Text(s.title)
                            .font(AppFonts.sys(SysStyle.body.size, bold: s == current))
                            .foregroundColor(s == current ? Theme.ink : Theme.muted)
                            .lineLimit(1)
                    }
                    .frame(height: 37, alignment: .leading)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("Step \(s.rawValue + 1) of \(Stage.allCases.count), \(s.title), \(state(of: s))")
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Steps")
            Spacer()
            VStack(alignment: .leading, spacing: 2) {
                Text("macOS\(Texts.separator)Beta 1").sys(.small, color: Theme.muted)
                Text("Version \(AppVersion.current ?? "dev")").sys(.small, color: Theme.muted)
            }
            .accessibilityElement(children: .combine)
        }
    }

    private func state(of s: Stage) -> String {
        s == current ? "current" : (s.rawValue < current.rawValue ? "complete" : "later")
    }

    @ViewBuilder private func marker(for s: Stage) -> some View {
        if s == current {
            Rectangle().fill(Theme.ink).overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: 2)).frame(width: 12, height: 12)
        } else if s.rawValue < current.rawValue {
            Rectangle().fill(Theme.muted).frame(width: 8, height: 8).frame(width: 12, height: 12)
        } else {
            Rectangle().fill(Theme.desk).overlay(Rectangle().strokeBorder(Theme.muted, lineWidth: 2)).frame(width: 12, height: 12)
        }
    }
}

enum AppVersion {
    static var current: String? { Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String }
}

struct Footer: View {
    @Bindable var controller: FlashController

    var body: some View {
        HStack(spacing: 12) {
            HStack(spacing: 16) { leading }
            Spacer(minLength: 12)
            HStack(spacing: 12) { trailing }
        }
        .padding(.leading, 20).padding(.top, 12).padding(.bottom, 12).padding(.trailing, 16)
        .frame(minHeight: 48)
    }

    @ViewBuilder private var leading: some View {
        switch controller.stage {
        case .welcome:
            SysLink(title: Texts.licenses) { controller.dialog = .licenses }
        case .fetch where controller.failure == nil:
            SysButton(title: Texts.cancel) { controller.cancelFetch() }
        case .drives where controller.copyingFor != nil:
            SysButton(title: Texts.cancel, escapeKey: true) { controller.cancelCopy() }
        case .drives:
            SysLink(title: Texts.lookAgain) { Task { await controller.refreshDrives() } }
        case .done:
            SysLink(title: Texts.installationGuide) { NSWorkspace.shared.open(InstallerLinks.installGuide) }
        default:
            EmptyView()
        }
    }

    @ViewBuilder private var trailing: some View {
        switch controller.stage {
        case .welcome:
            SysButton(title: Texts.begin, kind: .primary, returnKey: true) { Task { await controller.begin() } }
                .disabled(controller.helperMissing)
        case .fetch, .write:
            EmptyView()
        case .drives:
            EmptyView()
        case .confirm:
            SysButton(title: Texts.back, escapeKey: true) { controller.backToDrives() }
            SysButton(title: Texts.eraseAndWrite, kind: .danger) { Task { await controller.erase() } }
                .disabled(!controller.canErase)
        case .done:
            SysButton(title: Texts.close, kind: .primary, returnKey: true) { NSApplication.shared.terminate(nil) }
        }
    }
}

struct ScreenBody: View {
    var controller: FlashController

    var body: some View {
        switch controller.stage {
        case .welcome: WelcomeView(controller: controller)
        case .fetch: FetchView(controller: controller)
        case .drives: DrivesView(controller: controller)
        case .confirm: ConfirmView(controller: controller)
        case .write: WriteView(controller: controller)
        case .done: DoneView(controller: controller)
        }
    }
}

struct DialogHost: View {
    var controller: FlashController
    var dialog: AppDialog

    var body: some View {
        Group {
            switch dialog {
            case .keepWriting:
                DialogPanel(title: Texts.keepWritingTitle) {
                    Text(Texts.keepWritingBody).voice(.body, color: Theme.ink2).fixedSize(horizontal: false, vertical: true)
                } buttons: {
                    SysButton(title: Texts.keepWriting, kind: .primary, returnKey: true) { controller.dialog = nil }
                }
            case .licenses:
                DialogPanel(title: Texts.licenses, width: 700) {
                    Text(Texts.licensesLead).voice(.body, color: Theme.ink2)
                    PlainTextView(text: Licenses.text(resources: Bundle.main.resourceURL))
                        .frame(height: 320)
                        .background(Theme.paper)
                        .overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: 1))
                } buttons: {
                    SysButton(title: Texts.close, kind: .primary, escapeKey: true) { controller.dialog = nil }
                }
            }
        }
        .padding(32)
        .background(Theme.desk)
    }
}

/// Plain, selectable machine text in a system text view.
struct PlainTextView: NSViewRepresentable {
    var text: String

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        scroll.drawsBackground = false
        guard let view = scroll.documentView as? NSTextView else { return scroll }
        view.isEditable = false
        view.isRichText = false
        view.drawsBackground = false
        view.textContainerInset = NSSize(width: 8, height: 12)
        view.font = AppFonts.monoNSFont(11)
        view.textColor = NSColor(Theme.ink2)
        view.string = text
        view.setAccessibilityLabel(Texts.licenses)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {}
}
