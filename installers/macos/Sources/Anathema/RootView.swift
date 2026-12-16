import SwiftUI
import AnathemaKit
import AnathemaUI

struct RootView: View {
    @ObservedObject var model: InstallerModel
    /// Off for snapshots: nothing should run behind the renderer.
    var autoload = true

    var body: some View {
        ZStack {
            Theme.desk.ignoresSafeArea()
            HStack(alignment: .top, spacing: 26) {
                StepList(current: model.screen)
                    .frame(width: 150)
                    .allowsHitTesting(false)
                VStack(alignment: .trailing, spacing: 14) {
                    Text(statement)
                        .voice(48)
                        .lineLimit(1)
                        .minimumScaleFactor(0.6)
                        .padding(.trailing, 4)
                        .accessibilityHidden(true)
                    if model.showUpdateBanner {
                        UpdateBanner(state: model.updateState, update: { Task { await model.startUpdate() } },
                                     later: { model.dismissUpdate() })
                    }
                    WindowPanel(title: model.screen.title) {
                        VStack(spacing: 0) {
                            ScreenBody(model: model)
                                .padding(.horizontal, 22).padding(.top, 18).padding(.bottom, 8)
                                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                            Rectangle().fill(Theme.rule).frame(height: 1)
                            Footer(model: model)
                        }
                    }
                    .padding(.trailing, Theme.drop).padding(.bottom, Theme.drop)
                }
            }
            .padding(.top, 40).padding(.leading, 26).padding(.trailing, 26).padding(.bottom, 22)
        }
        .overlay(alignment: .bottomLeading) {
            Text("Anathema \(model.appVersionLabel)").font(AppFonts.sys(12)).foregroundColor(Theme.ink3)
                .padding(.leading, 26).padding(.bottom, 6)
                .accessibilityLabel("Anathema version \(model.appVersionLabel)")
        }
        .frame(minWidth: 760, minHeight: 560)
        .task {
            guard autoload else { return }
            await model.checkForUpdate()
            await model.loadLimits()
            await model.loadCompat()
        }
    }

    private var statement: String {
        switch model.screen {
        case .welcome: return "macOS 27, on a PC."
        case .check: return "Will it run here?"
        case .license: return "Apple's terms."
        case .account: return "Pick a login."
        case .build: return "Getting macOS."
        case .stick: return "Pick a stick."
        case .confirm: return "This erases it."
        case .write: return "Writing the stick."
        case .done: return "Now boot it."
        }
    }
}

struct StepList: View {
    var current: Screen

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                PixelMark(size: 26)
                Text("Anathema").sysText(17, bold: true)
            }
            .padding(.bottom, 18)
            ForEach(Screen.allCases, id: \.rawValue) { s in
                HStack(spacing: 10) {
                    marker(for: s)
                    Text(s.title)
                        .font(AppFonts.sys(14, bold: s == current))
                        .foregroundColor(s.rawValue > current.rawValue ? Theme.ink3 : Theme.ink)
                        .lineLimit(1)
                }
                .padding(.vertical, 5)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Step \(s.rawValue + 1) of \(Screen.allCases.count), \(s.title)")
                .accessibilityValue(s == current ? "current" : (s.rawValue < current.rawValue ? "done" : "not yet"))
            }
            Spacer()
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Steps")
    }

    @ViewBuilder private func marker(for s: Screen) -> some View {
        if s == current {
            Rectangle().fill(Theme.ink).frame(width: 12, height: 12)
        } else if s.rawValue < current.rawValue {
            Rectangle().fill(Theme.ink3).frame(width: 8, height: 8).frame(width: 12, height: 12)
        } else {
            Rectangle().strokeBorder(Theme.ink3, lineWidth: 2).frame(width: 12, height: 12)
        }
    }
}

struct Footer: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        HStack(spacing: 6) {
            FooterLeading(model: model)
            Spacer()
            if Flow.canGoBack(from: model.screen, running: false) {
                SysButton(title: "Back", isCancel: true) { model.back() }
                    .disabled(!model.canGoBack)
            }
            if model.screen != .write || model.writeState == .finished {
                SysButton(title: Flow.nextLabel(model.screen), isDefault: Flow.hasDefaultButton(model.screen) && model.canAdvance) { model.advance() }
                    .disabled(!model.canAdvance && model.screen != .done)
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 6)
        .frame(minHeight: 68)
    }
}

/// Left side of the footer: the one extra action of a screen.
struct FooterLeading: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
        switch model.screen {
        case .build where model.buildState == .running:
            SysButton(title: "Cancel") { model.cancelBuild() }
        default:
            EmptyView()
        }
    }
}

struct ScreenBody: View {
    @ObservedObject var model: InstallerModel

    var body: some View {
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
