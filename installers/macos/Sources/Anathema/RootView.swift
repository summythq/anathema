import AppKit
import SwiftUI
import AnathemaKit
import AnathemaUI

struct RootView: View {
    @Bindable var model: InstallerModel
    /// Off for snapshots: nothing should run behind the renderer.
    var autoload = true
    @Environment(\.colorSchemeContrast) private var contrast
    @AccessibilityFocusState private var headlineFocused: Bool
    @State private var watcher: DiskWatcher?

    var body: some View {
        GeometryReader { geo in
            let wide = geo.size.width >= 875
            ZStack {
                Theme.desk.ignoresSafeArea()
                HStack(alignment: .top, spacing: 24) {
                    StepList(current: model.screen, version: model.appVersionLabel)
                        .frame(width: wide ? 208 : 176)
                        .allowsHitTesting(false)
                    VStack(alignment: .trailing, spacing: 0) {
                        Headline(text: headline, short: geo.size.height < 610)
                            .accessibilityFocused($headlineFocused)
                            .padding(.trailing, 4).padding(.bottom, 16)
                        if model.showUpdateBanner {
                            UpdateBanner(state: model.updateState, update: { Task { await model.startUpdate() } },
                                         later: { model.dismissUpdate() })
                                .padding(.bottom, 8 - Theme.drop)
                        }
                        WindowPanel(title: caption) {
                            VStack(spacing: 0) {
                                // Confirm must show the drive name field, so a short window tightens it. An internal
                                // drive's second warning or the update banner push the field out: open at the end.
                                let confirm = model.page == .steps && model.screen == .confirm
                                let tight = confirm && geo.size.height < 610
                                Scroller(startAtEnd: confirm && (model.selectedDisk?.removable == false || model.showUpdateBanner)) {
                                    ScreenBody(model: model)
                                        .padding(.horizontal, 24).padding(.vertical, tight ? 10 : 20)
                                        .frame(maxWidth: .infinity, alignment: .topLeading)
                                }
                                .id(model.page == .steps ? "\(model.screen.rawValue)" : "drives")
                                .frame(maxHeight: .infinity)
                                Rule()
                                Footer(model: model)
                            }
                        }
                        .padding(.trailing, Theme.drop).padding(.bottom, Theme.drop)
                    }
                }
                .padding(.top, 40).padding(.leading, 30).padding(.trailing, 29).padding(.bottom, 23)
                if model.dialog != nil { Theme.ink.opacity(0.4).ignoresSafeArea().allowsHitTesting(false) }
            }
            .environment(\.windowSize, geo.size)
        }
        .environment(\.lineColor, contrast == .increased ? Theme.ink : Theme.rule)
        .frame(minWidth: 760, minHeight: 560)
        .sheet(item: $model.dialog) { d in
            DialogHost(model: model, dialog: d)
                .environment(\.lineColor, contrast == .increased ? Theme.ink : Theme.rule)
                .presentationBackground(Theme.desk)
                .interactiveDismissDisabled(d == .keepWriting)
        }
        .onExitCommand { model.escape() }
        .task(id: "\(model.screen.rawValue)-\(model.page == .steps)") {
            // A screen reader reads the new screen: focus goes to the headline.
            guard autoload else { return }
            headlineFocused = false
            try? await Task.sleep(for: .milliseconds(150))
            headlineFocused = true
        }
        .task {
            guard autoload else { return }
            if !model.backend.isMock, watcher == nil { watcher = DiskWatcher { Task { @MainActor in model.disksChanged() } } }
            await model.checkForUpdate()
            await model.loadLimits()
            await model.loadCompat()
        }
    }

    private var headline: String { model.page == .usbDrives ? Texts.usbDrivesHeadline : model.screen.headline }
    private var caption: String { model.page == .usbDrives ? Texts.usbDrives : model.screen.title }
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
    var current: Screen
    var version: String

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                PixelArt(grid: Art.mark)
                Text("Anathema").sys(.brand, bold: true)
            }
            .padding(.top, 8).padding(.bottom, 24)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Screen.allCases, id: \.rawValue) { s in
                    HStack(spacing: 0) {
                        marker(for: s).frame(width: 24, alignment: .leading)
                        Text(s.title)
                            .font(AppFonts.sys(SysStyle.body.size, bold: s == current))
                            .foregroundColor(s.rawValue > current.rawValue || s.rawValue < current.rawValue ? Theme.muted : Theme.ink)
                            .lineLimit(1)
                    }
                    .frame(height: 37, alignment: .leading)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("Step \(s.rawValue + 1) of \(Screen.allCases.count), \(s.title), \(state(of: s))")
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Steps")
            Spacer()
            VStack(alignment: .leading, spacing: 2) {
                Text("macOS\(Texts.separator)Beta 1").sys(.small, color: Theme.muted)
                Text("Version \(version)").sys(.small, color: Theme.muted)
            }
            .accessibilityElement(children: .combine)
        }
    }

    private func state(of s: Screen) -> String {
        s == current ? "current" : (s.rawValue < current.rawValue ? "complete" : "later")
    }

    @ViewBuilder private func marker(for s: Screen) -> some View {
        if s == current {
            Rectangle().fill(Theme.ink).overlay(Rectangle().strokeBorder(Theme.ink, lineWidth: 2)).frame(width: 12, height: 12)
        } else if s.rawValue < current.rawValue {
            Rectangle().fill(Theme.muted).frame(width: 8, height: 8).frame(width: 12, height: 12)
        } else {
            Rectangle().fill(Theme.desk).overlay(Rectangle().strokeBorder(Theme.muted, lineWidth: 2)).frame(width: 12, height: 12)
        }
    }
}

struct Footer: View {
    @Bindable var model: InstallerModel

    var body: some View {
        HStack(spacing: 12) {
            FooterLeading(model: model)
            Spacer(minLength: 12)
            FooterButtons(model: model)
        }
        .padding(.leading, 20).padding(.top, 12).padding(.bottom, 12).padding(.trailing, 16)
        .frame(minHeight: 48)
    }
}

/// Left side of the footer: links, and Cancel while a build runs.
struct FooterLeading: View {
    var model: InstallerModel

    var body: some View {
        HStack(spacing: 16) {
            if model.page == .usbDrives {
                SysLink(title: Texts.rescan) { Task { await model.loadDisks() } }
            } else {
                switch model.screen {
                case .welcome:
                    SysLink(title: Texts.usbDrives) { model.showPage(.usbDrives) }
                case .check:
                    SysLink(title: Texts.rescan) { Task { await model.runCheck() } }.disabled(model.checkRunning)
                    if !model.orderedChecks.isEmpty && !model.checkedThisMac { SysLink(title: Texts.addMyHardware) { model.dialog = .addHardware } }
                case .account:
                    if !model.spaceOK || !model.compilerOK {
                        SysLink(title: model.spaceOK ? Texts.checkAgain : Texts.checkSpaceAgain) { model.refreshSpace() }
                    }
                case .build where model.buildState == .running:
                    SysButton(title: model.stopping ? Texts.stopping : Texts.cancel) { model.cancelBuild() }
                        .disabled(model.stopping)
                case .stick:
                    SysLink(title: Texts.rescan) { Task { await model.loadDisks() } }
                case .done:
                    SysLink(title: Texts.installationGuide) { model.openInstallGuide() }
                default:
                    EmptyView()
                }
            }
        }
    }
}

struct FooterButtons: View {
    var model: InstallerModel

    var body: some View {
        HStack(spacing: 12) {
            if model.page == .usbDrives {
                SysButton(title: Texts.backToSteps, kind: .primary, returnKey: true) { model.page = .steps }
            } else {
                if Flow.canGoBack(from: model.screen, running: false) {
                    SysButton(title: "Back", escapeKey: model.screen != .build) { model.back() }
                        .disabled(!model.canGoBack)
                }
                primary
            }
        }
    }

    @ViewBuilder private var primary: some View {
        let s = model.screen
        switch s {
        case .write:
            EmptyView()
        case .build where model.buildState == .cancelled:
            SysButton(title: Texts.backToAccount, kind: .primary, returnKey: true) { model.backToAccount() }
        case .license:
            // Agree has no ring and is not the default button, so Return never accepts.
            SysButton(title: Flow.nextLabel(s)) { model.advance() }.disabled(!model.canAdvance)
        case .confirm:
            SysButton(title: Flow.nextLabel(s), kind: .danger) { model.advance() }.disabled(!model.canAdvance)
        default:
            SysButton(title: Flow.nextLabel(s), kind: .primary, returnKey: true) { model.advance() }
                .disabled(s == .welcome ? model.coreMissing : (!model.canAdvance && s != .done))
        }
    }
}

struct ScreenBody: View {
    var model: InstallerModel

    var body: some View {
        if model.page == .usbDrives {
            StickView(model: model, readOnly: true)
        } else {
            switch model.screen {
            case .welcome: WelcomeView(model: model)
            case .check: CheckView(model: model)
            case .license: LicenseView(model: model)
            case .account: AccountView(model: model)
            case .build: BuildView(model: model)
            case .stick: StickView(model: model)
            case .confirm: ConfirmView(model: model)
            case .write: WriteView(model: model)
            case .done: DoneView(model: model)
            }
        }
    }
}
