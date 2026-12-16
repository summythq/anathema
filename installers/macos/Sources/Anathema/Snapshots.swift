import AppKit
import SwiftUI
import AnathemaKit
import AnathemaUI

/// `Anathema --mock --snapshots DIR`: every screen, and a few extra states, as 2x PNGs for review.
@MainActor
enum Snapshots {
    static let size = CGSize(width: 880, height: 640)

    static func model(_ scenario: MockScenario = .ok, mockUpdate: MockUpdateMode? = nil) -> InstallerModel {
        InstallerModel(backend: MockCore(scenario: scenario, speed: 0),
                       compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                       limitsProvider: LimitsProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                       host: MockData.hostCPU,
                       updateChecker: mockUpdate == nil ? nil : MockUpdate.checker(), mockUpdate: mockUpdate,
                       appVersionLabel: MockUpdate.appVersion)
    }

    static func account(_ m: InstallerModel) {
        m.username = "aiyan"; m.password = "hunter22"; m.passwordAgain = "hunter22"
        m.refreshSpace()
    }

    static func renderAll(to dir: String) {
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        var made: [(String, Screen, InstallerModel, CGSize)] = []
        let runner = Runner()
        runner.run {
            // 01 welcome
            var m = model()
            await m.loadLimits(); await m.loadCompat()
            made.append(("01-welcome", .welcome, m, size))

            m = model(); await m.loadCompat(); await m.runCheck()
            made.append(("02-check", .check, m, size))
            // The real window scrolls here: this one is tall enough to show everything.
            made.append(("02-check-full", .check, m, CGSize(width: 880, height: 1900)))

            m = model(); await m.loadLicense()
            made.append(("03-license", .license, m, size))

            m = model(); account(m)
            made.append(("04-account", .account, m, size))

            m = model(); account(m)
            m.buildState = .running
            [CoreEvent.step(id: "catalog", title: "Finding macOS 27.3 in Apple's catalog"),
             .log(level: "info", text: "Apple product 142-68308: 18750000000 bytes"),
             .step(id: "download", title: "Downloading macOS 27.3 from Apple"),
             .progress(done: 8_437_500_000, total: 18_750_000_000, unit: "bytes")].forEach(m.applyBuild)
            m.buildEstimate = "about 12 minutes left"
            made.append(("05-build", .build, m, size))

            m = model(); await m.loadDisks(); m.selectedDiskID = "disk4"
            made.append(("06-stick", .stick, m, size))

            m = model(); await m.loadDisks(); m.selectedDiskID = "disk4"; m.backupTicked = true; m.typedName = "SanDisk Ultra"
            made.append(("07-confirm", .confirm, m, size))

            m = model(); await m.loadDisks(); m.selectedDiskID = "disk4"
            m.writeState = .running
            [CoreEvent.step(id: "write", title: "Writing the stick"),
             .progress(done: 13_625_000_000, total: 30_279_000_000, unit: "bytes")].forEach(m.applyWrite)
            made.append(("08-write", .write, m, size))

            m = model(); await m.loadDisks(); m.selectedDiskID = "disk4"
            await m.startWrite(); await m.makeReport()
            made.append(("09-done", .done, m, size))

            // extra states
            m = model(mockUpdate: .succeed)
            await m.loadLimits(); await m.checkForUpdate()
            made.append(("18-update-banner", .welcome, m, size))

            m = model(mockUpdate: .fail)
            await m.loadLimits(); await m.checkForUpdate(); await m.startUpdate()
            made.append(("19-update-fallback", .welcome, m, size))

            m = model(.badHardware); await m.loadCompat(); await m.runCheck()
            made.append(("10-check-bad-hardware", .check, m, size))

            m = model(.noDisks); await m.loadDisks()
            made.append(("11-stick-no-disks", .stick, m, size))

            m = model(.writeError); await m.loadDisks(); m.selectedDiskID = "disk4"; await m.startWrite()
            made.append(("12-write-error", .write, m, size))

            m = model(.admin); await m.loadDisks(); m.selectedDiskID = "disk4"; await m.startWrite()
            made.append(("13-write-admin-refused", .write, m, size))

            m = model(.fetchNetwork); await m.loadLicense()
            made.append(("14-license-error", .license, m, size))

            m = model(.buildError); account(m); await m.startBuild()
            made.append(("15-build-error", .build, m, size))

            m = model(); await m.loadCompat(); await m.runCheck(); m.openDetailsItem = "network"
            made.append(("16-check-details-open", .check, m, CGSize(width: 880, height: 1900)))

            m = model(.buildError); account(m); await m.startBuild(); m.openDetailsItem = "error"
            made.append(("17-build-error-details-open", .build, m, size))
        }
        for (name, screen, m, size) in made {
            m.screen = screen
            write(RootView(model: m, autoload: false), size: size, to: dir + "/" + name + ".png")
        }
    }

    static func write<V: View>(_ view: V, size: CGSize, to path: String) {
        let content = view.frame(width: size.width, height: size.height).environment(\.isSnapshot, true)
        let renderer = ImageRenderer(content: content)
        renderer.scale = 2
        renderer.proposedSize = ProposedViewSize(size)
        guard let cg = renderer.cgImage,
              let png = NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:]) else {
            FileHandle.standardError.write(Data("could not render \(path)\n".utf8))
            return
        }
        try? png.write(to: URL(fileURLWithPath: path))
        print("wrote \(path)")
    }
}

/// Runs async work to the end from synchronous main-thread code by spinning the run loop.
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
