import AppKit
import SwiftUI
import AnathemaKit
import AnathemaUI

/// `AnathemaCompanion --mock --snapshots DIR`: every screen as a 2x PNG.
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

    static func renderAll(to dir: String) {
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        var made: [(String, AnyView, CGSize?)] = []
        let runner = Runner()
        runner.run {
            @MainActor func shot(_ name: String, _ m: CompanionModel, _ section: Pane) {
                m.section = section
                made.append((name, AnyView(RootView(model: m, autoload: false)), nil))
            }
            var m = model(); await m.loadHardware()
            shot("01-this-mac", m, .thisMac)

            m = model(); await m.loadHardware(); await m.checkForUpdates(manual: true)
            shot("02-updates-available", m, .updates)

            m = model(.current); await m.loadHardware(); await m.checkForUpdates(manual: true)
            shot("03-updates-current", m, .updates)

            m = model(.current); await m.loadHardware(); m.autoCheck = false
            shot("04-updates-off-warning", m, .updates)

            m = model(); await m.loadHardware()
            shot("05-report", m, .report)

            m = model(); await m.loadHardware()
            m.logFiles = canned; m.unticked = [canned[3].id]
            made.append(("06-attach-logs", AnyView(AttachLogsView(model: m)), CGSize(width: 640, height: 480)))

            m = model(); await m.loadHardware()
            shot("07-links", m, .links)

            m = model(); await m.loadHardware(); m.openDetails = "2"
            shot("08-this-mac-details-open", m, .thisMac)
        }
        for (name, view, fixed) in made { write(view, size: fixed, to: dir + "/" + name + ".png") }
    }

    /// A fixed size, or nil: the width of the window and whatever height the content needs.
    static func write<V: View>(_ view: V, size: CGSize?, to path: String) {
        let content: AnyView
        let proposed: ProposedViewSize
        if let size {
            content = AnyView(view.frame(width: size.width, height: size.height).environment(\.isSnapshot, true))
            proposed = ProposedViewSize(size)
        } else {
            content = AnyView(view.frame(width: width).environment(\.isSnapshot, true))
            proposed = ProposedViewSize(width: width, height: nil)
        }
        let renderer = ImageRenderer(content: content)
        renderer.scale = 2
        renderer.proposedSize = proposed
        guard let cg = renderer.cgImage,
              let png = NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:]) else {
            FileHandle.standardError.write(Data("could not render \(path)\n".utf8))
            return
        }
        try? png.write(to: URL(fileURLWithPath: path))
        print("wrote \(path) (\(cg.width / 2)x\(cg.height / 2))")
    }
}

@MainActor
final class Runner {
    func run(_ work: @escaping @MainActor () async -> Void) {
        var finished = false
        Task { @MainActor in
            await work()
            finished = true
        }
        while !finished { RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.01)) }
    }
}
