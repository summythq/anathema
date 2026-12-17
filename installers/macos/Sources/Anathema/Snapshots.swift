import AppKit
import SwiftUI
import AnathemaKit
import AnathemaUI

/// `Anathema --mock --snapshots DIR`: every screen, and a few extra states, as 2x PNGs for review.
@MainActor
enum Snapshots {
    static let size = CGSize(width: 982, height: 704)

    static func model(_ scenario: MockScenario = .ok, mockUpdate: MockUpdateMode? = nil) -> InstallerModel {
        let m = InstallerModel(backend: MockCore(scenario: scenario, speed: 0),
                       compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                       limitsProvider: LimitsProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                       host: MockData.hostCPU,
                       updateChecker: mockUpdate == nil ? nil : MockUpdate.checker(), mockUpdate: mockUpdate,
                       appVersionLabel: MockUpdate.appVersion)
        m.finishDelay = .zero
        return m
    }

    static func account(_ m: InstallerModel) {
        m.username = "aiyan"; m.password = "hunter22"; m.passwordAgain = "hunter22"
        m.refreshSpace()
    }

    static func renderAll(to dir: String) {
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        var made: [(String, Screen, InstallerModel, CGSize)] = []
        let small = CGSize(width: 760, height: 560)
        let runner = Runner()
        runner.run {
            @MainActor func ready(_ m: InstallerModel) async { await m.loadDisks(); m.selectedDiskID = "disk4" }
            // 01 welcome
            var m = model()
            await m.loadLimits(); await m.loadCompat()
            made.append(("01-welcome", .welcome, m, size))
            made.append(("01-welcome-760x560", .welcome, m, small))

            m = model(); await m.loadLimits(); m.dialog = .limitations
            made.append(("01-welcome-limitations-dialog", .welcome, m, size))

            m = model(); await m.loadLimits(); m.dialog = .licenses
            made.append(("01-welcome-licenses-dialog", .welcome, m, size))

            m = model(mockUpdate: .succeed)
            await m.loadLimits(); await m.checkForUpdate()
            made.append(("01-welcome-update-banner", .welcome, m, size))

            m = model(mockUpdate: .fail)
            await m.loadLimits(); await m.checkForUpdate(); await m.startUpdate()
            made.append(("01-welcome-update-fallback", .welcome, m, size))

            m = InstallerModel(backend: MissingCoreBackend(), compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                               limitsProvider: LimitsProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                               host: MockData.hostCPU, appVersionLabel: MockUpdate.appVersion)
            made.append(("01-welcome-core-missing", .welcome, m, size))

            m = model(); await ready(m); m.page = .usbDrives
            made.append(("01-usb-drives-page", .welcome, m, size))

            // 02 check
            m = model(); m.checkRunning = true
            made.append(("02-check-reading", .check, m, size))

            m = model(); await m.loadCompat(); await m.runCheck()
            made.append(("02-check", .check, m, size))
            made.append(("02-check-760x560", .check, m, small))
            made.append(("02-check-full", .check, m, CGSize(width: 982, height: 2300)))

            m = model(); await m.loadCompat(); await m.runCheck(); m.checkedThisMac = true
            m.checkResults += m.checkResults.filter { $0.item == "audio" }
            made.append(("02-check-on-mac", .check, m, CGSize(width: 982, height: 2300)))

            m = model(.badHardware); await m.loadCompat(); await m.runCheck()
            made.append(("02-check-blocked", .check, m, CGSize(width: 982, height: 2300)))

            m = model(); await m.loadCompat(); await m.runCheck(); m.openDetailsItem = "network"
            made.append(("02-check-details-open", .check, m, CGSize(width: 982, height: 2300)))

            m = model(); await m.runCheck(); m.checkResults = []; m.checkFinished = true
            made.append(("02-check-no-parts", .check, m, size))

            m = model(); await m.loadCompat(); await m.runCheck(); m.dialog = .addHardware
            made.append(("02-check-add-hardware-dialog", .check, m, size))

            // 03 license
            m = model(); m.licenseState = .loading
            made.append(("03-license-loading", .license, m, size))

            m = model(); await m.loadLicense()
            made.append(("03-license", .license, m, size))

            m = model(.fetchNetwork); await m.loadLicense()
            made.append(("03-license-error", .license, m, size))

            // 04 account
            m = model(); m.refreshSpace()
            made.append(("04-account-empty", .account, m, size))

            m = model(); account(m)
            made.append(("04-account", .account, m, size))
            made.append(("04-account-760x560", .account, m, small))

            m = model(); account(m); m.passwordAgain = "hunter23"; m.touched = [.user, .password, .repeatPassword]; m.problemRevealed = true
            made.append(("04-account-mismatch", .account, m, size))

            m = model(); m.username = "1bad"; m.touched = [.user]; m.problemRevealed = true; m.refreshSpace()
            made.append(("04-account-bad-name", .account, m, size))

            m = model(); account(m); m.freeBytes = 21_000_000_000; m.spaceOK = false
            made.append(("04-account-no-space", .account, m, size))

            m = model(); account(m); m.compilerOK = false
            made.append(("04-account-no-compiler", .account, m, CGSize(width: 982, height: 960)))

            // 05 build
            m = model(); account(m)
            m.buildState = .running
            [CoreEvent.step(id: "catalog", title: "x"),
             .log(level: "info", text: "Apple product 142-68308: 18750000000 bytes"),
             .step(id: "download", title: "x"),
             .warn(text: "m27aot: usr/libexec/examplehelperd: unsupported instruction"),
             .progress(done: 8_437_500_000, total: 18_750_000_000, unit: "bytes")].forEach(m.applyBuild)
            m.buildEstimate = "about 12 minutes left"
            made.append(("05-build", .build, m, size))
            made.append(("05-build-760x560", .build, m, small))

            m = model(); account(m); m.buildState = .running
            [CoreEvent.step(id: "catalog", title: "x"), .step(id: "apfs", title: "x")].forEach(m.applyBuild)
            made.append(("05-build-indeterminate", .build, m, size))

            m = model(); account(m); m.buildState = .running; m.stopping = true
            [CoreEvent.step(id: "download", title: "x"), .progress(done: 1_000_000_000, total: 18_750_000_000, unit: "bytes")].forEach(m.applyBuild)
            made.append(("05-build-stopping", .build, m, size))

            m = model(); account(m); await m.startBuild()
            made.append(("05-build-finished", .build, m, size))

            m = model(); account(m); m.buildState = .cancelled
            [CoreEvent.step(id: "download", title: "x"), .progress(done: 5_000_000_000, total: 18_750_000_000, unit: "bytes")].forEach(m.applyBuild)
            made.append(("05-build-cancelled", .build, m, size))

            m = model(.buildError); account(m); await m.startBuild()
            made.append(("05-build-error", .build, m, size))

            m = model(.buildError); account(m); await m.startBuild(); m.openDetailsItem = "error"
            made.append(("05-build-error-details-open", .build, m, size))

            m = model(); account(m); m.buildState = .running; m.dialog = .stopBuilding
            made.append(("05-build-stop-dialog", .build, m, size))

            // 06 drive
            m = model(); m.disksLoading = true
            made.append(("06-drive-loading", .stick, m, size))

            m = model(); await ready(m); m.installerBytes = 30_279_000_000
            made.append(("06-drive", .stick, m, size))
            made.append(("06-drive-760x560", .stick, m, small))

            m = model(); await m.loadDisks(); m.installerBytes = 30_279_000_000
            made.append(("06-drive-none-selected", .stick, m, size))

            m = model(); await ready(m); m.showFixed = true; m.installerBytes = 30_279_000_000
            made.append(("06-drive-internal-on", .stick, m, CGSize(width: 982, height: 1100)))

            m = model(.noDisks); await m.loadDisks()
            made.append(("06-drive-empty", .stick, m, size))

            // 07 confirm
            m = model(); await ready(m); m.backupTicked = true; m.typedName = "SanDisk Ultra"
            made.append(("07-confirm", .confirm, m, size))
            made.append(("07-confirm-760x560", .confirm, m, small))

            m = model(); await m.loadDisks(); m.showFixed = true; m.selectedDiskID = "disk1"
            made.append(("07-confirm-internal", .confirm, m, CGSize(width: 982, height: 1100)))

            // 08 write
            m = model(); await ready(m); m.writeState = .waitingAdmin
            made.append(("08-write-waiting-admin", .write, m, size))

            m = model(); await ready(m); m.writeState = .running
            [CoreEvent.step(id: "write", title: "x"),
             .progress(done: 13_625_000_000, total: 30_279_000_000, unit: "bytes")].forEach(m.applyWrite)
            made.append(("08-write", .write, m, size))

            m = model(.admin); await ready(m); await m.startWrite()
            made.append(("08-write-admin-refused", .write, m, size))

            m = model(.writeError); await ready(m); await m.startWrite()
            made.append(("08-write-error", .write, m, size))

            m = model(); await ready(m); m.writeState = .running; m.dialog = .keepWriting
            made.append(("08-write-keep-writing-dialog", .write, m, size))

            // 09 done
            m = model(); await ready(m); account(m); m.builtUserForSnapshot("aiyan")
            await m.startWrite()
            made.append(("09-done", .done, m, CGSize(width: 982, height: 960)))

            m = model(); await ready(m); account(m); m.builtUserForSnapshot("aiyan"); await m.startWrite(); await m.makeReport()
            made.append(("09-done-report", .done, m, CGSize(width: 982, height: 960)))
            made.append(("09-done-760x560", .done, m, small))

            m = model(); await ready(m); await m.startWrite(); m.reportRunning = true
            made.append(("09-done-making-report", .done, m, CGSize(width: 982, height: 960)))

            m = model(); await ready(m); await m.startWrite(); m.reportError = FailureMessages.failure(code: "failed")
            made.append(("09-done-report-failed", .done, m, CGSize(width: 982, height: 960)))

            m = model(); m.dialog = .latestVersion
            made.append(("10-latest-version-dialog", .welcome, m, size))
        }
        for (name, screen, m, size) in made {
            m.screen = screen
            write(RootView(model: m, autoload: false), model: m, size: size, to: dir + "/" + name + ".png")
        }
    }

    static func write<V: View>(_ view: V, model: InstallerModel, size: CGSize, to path: String) {
        // A sheet cannot be drawn by ImageRenderer, so the dialog is laid over the dimmed window by hand.
        let content = view.frame(width: size.width, height: size.height)
            .overlay { if let d = model.dialog { DialogContent(model: model, dialog: d) } }
            .environment(\.isSnapshot, true)
            .environment(\.displayScale, 2)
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
