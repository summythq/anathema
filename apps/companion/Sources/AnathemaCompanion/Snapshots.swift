import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import AnathemaKit
import AnathemaUI

/// `Anathema --mock --snapshots DIR`: every screen as a 2x PNG.
@MainActor
enum Snapshots {
    static let width: CGFloat = 900

    static func model(_ variant: MockUpdateVariant = .available) -> CompanionModel {
        CompanionBuild.make(mock: variant, defaults: UserDefaults(suiteName: "snap-\(UUID().uuidString)")!)
    }

    static let canned: [LogFile] = {
        let now = Date()
        return [
            LogFile(name: "hardware.txt", size: 1_840, path: "", modified: now, kind: .hardwareText),
            LogFile(name: "Anathema.log", size: 21_300, path: "/Users/you/Library/Logs/Anathema/Anathema.log", modified: now, kind: .anathemaLog),
            LogFile(name: "launchd_2026-12-10-091500.ips", size: 48_200, path: "/Users/you/Library/Logs/DiagnosticReports/launchd_2026-12-10-091500.ips", modified: now, kind: .diagnostic),
            LogFile(name: "Kernel_2026-12-09-224012.panic", size: 301_000, path: "/Users/you/Library/Logs/DiagnosticReports/Kernel_2026-12-09-224012.panic", modified: now, kind: .diagnostic),
        ]
    }()

    /// A screen to draw, at a fixed size or (nil) the window's width and the content's own height.
    struct Shot {
        var name: String
        var view: AnyView
        var size: CGSize?
    }

    static func renderAll(to dir: String) async {
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        var made: [Shot] = []
        func window(_ name: String, _ m: CompanionModel, _ section: Pane) {
            m.section = section
            made.append(Shot(name: name, view: AnyView(RootView(autoload: false).environment(m)), size: nil))
        }
        var m = model(); await m.loadHardware()
        window("01-this-mac", m, .thisMac)

        m = model(); await m.loadHardware(); await m.checkForUpdates(manual: true)
        window("02-updates-available", m, .updates)

        m = model(.current); await m.loadHardware(); await m.checkForUpdates(manual: true)
        window("03-updates-current", m, .updates)

        m = model(.current); await m.loadHardware(); m.autoCheck = false
        window("04-updates-off-warning", m, .updates)

        m = model(); await m.loadHardware()
        window("05-report", m, .report)

        m = model(); await m.loadHardware()
        m.logFiles = canned; m.unticked = [canned[3].id]
        made.append(Shot(name: "06-attach-logs", view: AnyView(AttachLogsView().environment(m)), size: CGSize(width: 640, height: 480)))

        m = model(); await m.loadHardware()
        window("07-links", m, .links)

        m = model(); await m.loadHardware(); m.openDetails = "2"
        window("08-this-mac-details-open", m, .thisMac)

        // The install and undo states. Each one is the Updates screen with the model put into that state.
        func updates(_ name: String, _ variant: MockUpdateVariant = .available, check: Bool = true, details: String? = nil,
                     _ set: (CompanionModel) -> Void) async {
            let m = model(variant); await m.loadHardware()
            if check { await m.checkForUpdates(manual: true) }
            m.openDetails = details
            set(m)
            window(name, m, .updates)
        }
        await updates("09-updates-needs-approval") { $0.install = .needsApproval }
        await updates("10-updates-downloading") { $0.install = .downloading(done: 18_400_000, total: 41_300_000) }
        await updates("11-updates-verifying") { $0.install = .verifying }
        await updates("12-updates-installing") { $0.install = .installing(step: "copy", progress: 0.55) }
        await updates("13-updates-installed") { $0.install = .installed(version: MockRelease.version) }
        await updates("14-updates-restart-refused") { $0.install = .installed(version: MockRelease.version); $0.restartFailed = true }
        await updates("15-updates-failed") { $0.install = .failed(MockUpdates.sampleFailure) }
        await updates("16-updates-failed-details-open", details: "update") { $0.install = .failed(MockUpdates.sampleFailure) }
        await updates("17-updates-undo", .undo) { _ in }
        await updates("18-updates-rolling-back", .undo) { $0.install = .rollingBack(step: "swap", progress: 0.7) }
        await updates("19-updates-rolled-back", .undo) { $0.install = .rolledBack }
        await updates("20-updates-checking", check: false) { $0.update = .checking }

        for shot in made { write(shot, to: dir + "/" + shot.name + ".png") }
    }

    static func write(_ shot: Shot, to path: String) {
        let content: AnyView
        let proposed: ProposedViewSize
        if let size = shot.size {
            content = AnyView(shot.view.frame(width: size.width, height: size.height).environment(\.isSnapshot, true))
            proposed = ProposedViewSize(size)
        } else {
            content = AnyView(shot.view.frame(width: width).environment(\.isSnapshot, true))
            proposed = ProposedViewSize(width: width, height: nil)
        }
        let renderer = ImageRenderer(content: content)
        renderer.scale = 2
        renderer.proposedSize = proposed
        guard let cg = renderer.cgImage,
              let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, UTType.png.identifier as CFString, 1, nil) else {
            FileHandle.standardError.write(Data("could not render \(path)\n".utf8))
            return
        }
        CGImageDestinationAddImage(dest, cg, nil)
        guard CGImageDestinationFinalize(dest) else {
            FileHandle.standardError.write(Data("could not write \(path)\n".utf8))
            return
        }
        print("wrote \(path) (\(cg.width / 2)x\(cg.height / 2))")
    }
}
