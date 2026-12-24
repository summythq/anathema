import Foundation
import XCTest
@testable import AnathemaKit
@testable import AnathemaCompanion

/// What the Updates screen says about a new version of the app before and after the click.
extension AppUpdateTests {
    func testANewAppIsMarkedAndTheScreenDoesNotSayUpToDate() async {
        let r = rig()
        r.model.update = .upToDate
        XCTAssertFalse(r.model.somethingNew); XCTAssertFalse(r.model.appLeads)
        await r.model.checkForAppUpdate(manual: false)
        XCTAssertEqual(r.model.appOffer?.version, "0.2.0")
        XCTAssertTrue(r.model.somethingNew)
        XCTAssertTrue(r.model.appLeads, "the headline would still be \"You are up to date.\"")
        let current = rig(app: "0.2.0")
        current.model.update = .upToDate
        await current.model.checkForAppUpdate(manual: false)
        XCTAssertFalse(current.model.somethingNew); XCTAssertFalse(current.model.appLeads)
    }

    func testSomeoneWhoIsNoAdministratorIsToldBeforeTheDownload() async throws {
        let r = rig()
        let fm = FileManager.default
        try fm.createDirectory(at: r.requests, withIntermediateDirectories: true)
        XCTAssertFalse(r.model.needsAdmin)
        try fm.setAttributes([.posixPermissions: 0o500], ofItemAtPath: r.requests.path)
        defer { try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: r.requests.path) }
        await r.model.checkForAppUpdate(manual: false)
        XCTAssertTrue(r.model.needsAdmin)
        await r.model.installAppUpdate()
        XCTAssertEqual(r.release.hits.all, [], "it downloads for somebody who can't install it")
        XCTAssertEqual(r.model.appInstall, .idle)
    }

    func testAFullDriveIsNamedBeforeTheAppIsDownloaded() async {
        let r = rig()
        r.model.services?.stager.freeSpace = { _ in 50_000_000 }
        await r.model.checkForAppUpdate(manual: false)
        await r.model.installAppUpdate()
        guard case .failed(let f) = r.model.appInstall else { return XCTFail("\(r.model.appInstall)") }
        XCTAssertEqual(f.message, "There is not enough free space on this Mac for the update.")
        XCTAssertTrue(f.todo.contains("Free up at least"), f.todo)
        XCTAssertFalse(r.release.hits.all.contains("Anathema.app.tar"))
        XCTAssertEqual(r.requestFiles().count, 0)
    }

    func testTheHelperRunningOutOfSpaceIsNamedToo() async {
        let r = rig(script: { at, _ in
            HelperStatus(state: .failed, action: .applyApp, message: "The app in this update could not be unpacked: No space left on device (os error 28).", at: at)
        })
        await r.model.checkForAppUpdate(manual: false)
        await r.model.installAppUpdate()
        guard case .failed(let f) = r.model.appInstall else { return XCTFail("\(r.model.appInstall)") }
        XCTAssertEqual(f.message, "There is not enough free space on this Mac for the update.")
    }

    func testAFailedWriteKnowsAFullDrive() {
        XCTAssertEqual(StageError.write(POSIXError(.ENOSPC)), .full(needs: nil))
        XCTAssertEqual(StageError.write(CocoaError(.fileWriteOutOfSpace)), .full(needs: nil))
        XCTAssertEqual(StageError.write(NSError(domain: NSCocoaErrorDomain, code: 512, userInfo: [NSUnderlyingErrorKey: POSIXError(.ENOSPC)])), .full(needs: nil))
        if case .disk = StageError.write(CocoaError(.fileWriteNoPermission)) {} else { XCTFail("a full drive is claimed for something else") }
    }

    func testTheNewHelperIsStartedOnceTheOldOneIsDone() async throws {
        let seen = Hits(), polls = Box(0), dir = Box<URL?>(nil)
        let list: @Sendable () -> [String] = {
            (try? FileManager.default.contentsOfDirectory(atPath: dir.value!.appendingPathComponent("requests").path)) ?? []
        }
        let r = rig(wait: { seconds in
            if seconds < 1 {
                polls.mutate { $0 += 1 }
                seen.add("waiting \(list().count)")
                // the old helper has put the new one in place
                if polls.value == 3 { try? FileManager.default.removeItem(at: dir.value!.appendingPathComponent("app-pending.json")) }
            } else { seen.add("rung \(list().filter { $0.hasPrefix(".") && $0.hasSuffix(".tmp") }.count) of \(list().count)") }
        })
        dir.mutate { $0 = r.dir }
        try FileManager.default.createDirectory(at: r.requests, withIntermediateDirectories: true)
        let pending = try XCTUnwrap(r.model.services?.channel.paths.appPending)
        XCTAssertEqual(pending.lastPathComponent, "app-pending.json")
        try Data("{}".utf8).write(to: pending)
        await r.model.startNewHelper()
        XCTAssertEqual(seen.all, ["waiting 0", "waiting 0", "waiting 0", "rung 1 of 1"])
        XCTAssertEqual(list(), [], "launchd would start the helper again and again")
    }
}
