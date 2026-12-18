import XCTest
@testable import AnathemaKit

final class SafetyTests: XCTestCase {
    func disk(id: String = "disk4", model: String = "SanDisk", size: Int = 61_530_439_680,
              removable: Bool = true, system: Bool = false) -> Disk {
        Disk(id: id, model: model, size: size, bus: "usb", removable: removable, system: system)
    }

    func testEligibility() {
        XCTAssertTrue(Safety.isEligible(disk(), showFixed: false))
        XCTAssertFalse(Safety.isEligible(disk(system: true), showFixed: false))
        XCTAssertFalse(Safety.isEligible(disk(system: true, ), showFixed: true), "system disks are never offered")
        XCTAssertFalse(Safety.isEligible(disk(size: 30_499_999_999), showFixed: false))
        XCTAssertTrue(Safety.isEligible(disk(size: 30_500_000_000), showFixed: false))
        XCTAssertFalse(Safety.isEligible(disk(removable: false), showFixed: false))
        XCTAssertTrue(Safety.isEligible(disk(removable: false), showFixed: true))
        XCTAssertFalse(Safety.isEligible(disk(size: 8_000_000_000, removable: false), showFixed: true))
    }

    func testMockListFiltering() {
        let plain = Safety.eligibleDisks(MockData.disks, showFixed: false).map(\.id)
        XCTAssertEqual(plain, ["disk4", "disk5"])
        let adv = Safety.eligibleDisks(MockData.disks, showFixed: true).map(\.id)
        XCTAssertEqual(adv, ["disk1", "disk4", "disk5"])
    }

    func testRecheckTellsIdenticalDrivesApart() {
        var sel = disk()
        sel.partitions = [.init(id: "disk4s1", size: 100), .init(id: "disk4s2", size: 200)]
        sel.volumes = ["/Volumes/PHOTOS", "/Volumes/MUSIC"]
        func verdict(_ change: (inout Disk) -> Void) -> Safety.Recheck {
            var now = sel
            change(&now)
            return Safety.recheck(selected: sel, current: [now])
        }
        XCTAssertEqual(verdict { _ in }, .ok)
        XCTAssertEqual(verdict { $0.partitions.reverse(); $0.volumes.reverse() }, .ok)
        XCTAssertEqual(verdict { $0.partitions[0].size = 101 }, .changed)
        XCTAssertEqual(verdict { $0.partitions[0].id = "disk4s3" }, .changed)
        XCTAssertEqual(verdict { $0.partitions.removeLast() }, .changed)
        XCTAssertEqual(verdict { $0.volumes[0] = "/Volumes/BACKUP" }, .changed)
        XCTAssertEqual(verdict { $0.volumes = [] }, .changed)
        XCTAssertEqual(verdict { $0.removable = false }, .gone)
    }

    func testConfirmationName() {
        XCTAssertEqual(Safety.confirmationName(for: disk(model: "SanDisk Ultra")), "SanDisk Ultra")
        XCTAssertEqual(Safety.confirmationName(for: disk(model: "")), "disk4")
        XCTAssertEqual(Safety.confirmationName(for: disk(model: "  ")), "disk4")
    }

    func testConfirmationMatchesExactly() {
        let d = disk(model: "SanDisk Ultra")
        XCTAssertTrue(Safety.confirmationMatches(typed: "SanDisk Ultra", disk: d))
        XCTAssertFalse(Safety.confirmationMatches(typed: "sandisk ultra", disk: d))
        XCTAssertFalse(Safety.confirmationMatches(typed: "SanDisk", disk: d))
        XCTAssertFalse(Safety.confirmationMatches(typed: "", disk: d))
        XCTAssertTrue(Safety.confirmationMatches(typed: "disk4", disk: disk(model: "")))
    }

    func testRecheck() {
        let sel = disk()
        XCTAssertEqual(Safety.recheck(selected: sel, current: [sel]), .ok)
        XCTAssertEqual(Safety.recheck(selected: sel, current: []), .gone)
        XCTAssertEqual(Safety.recheck(selected: sel, current: [disk(id: "disk5")]), .gone)
        XCTAssertEqual(Safety.recheck(selected: sel, current: [disk(model: "Other")]), .changed)
        XCTAssertEqual(Safety.recheck(selected: sel, current: [disk(size: 62_000_000_000)]), .changed)
        XCTAssertEqual(Safety.recheck(selected: sel, current: [disk(system: true)]), .nowSystem)
        XCTAssertEqual(Safety.recheck(selected: sel, current: [disk(removable: false)]), .gone)
        XCTAssertNotNil(Safety.recheckMessage(.gone))
        XCTAssertNil(Safety.recheckMessage(.ok))
    }

    func testCheckBlocking() {
        func r(_ item: String, _ s: CheckStatus) -> CheckResult { .init(item: item, name: "n", status: s, detail: "") }
        func blocks(_ list: [CheckResult]) -> Bool { Safety.checkBlocksNext(EventStatusVerdicts().rows(for: list)) }
        XCTAssertTrue(blocks([r("cpu", .unsupported)]))
        XCTAssertTrue(blocks([r("ram", .supported), r("firmware", .unsupported)]))
        XCTAssertFalse(blocks([r("secure-boot", .partial), r("network", .unsupported), r("audio", .unsupported)]))
        XCTAssertFalse(blocks(MockData.checks(bad: false)))
        XCTAssertTrue(blocks(MockData.checks(bad: true)))
        XCTAssertTrue(Safety.storageUnsupported([r("storage", .unsupported)]))
    }

    func testUsername() {
        for ok in ["a", "Aiyan", "user_1", "x9"] { XCTAssertTrue(Safety.isValidUsername(ok), ok) }
        for bad in ["", "1abc", "_abc", "a b", "a-b", "é", "aé", "a.b", "a\n"] { XCTAssertFalse(Safety.isValidUsername(bad), bad) }
        XCTAssertNotNil(Safety.usernameProblem(""))
        XCTAssertNil(Safety.usernameProblem("anathema"))
    }

    func testPassword() {
        XCTAssertNotNil(Safety.passwordProblem("abc", again: "abc"))
        XCTAssertNotNil(Safety.passwordProblem("abcd", again: "abce"))
        XCTAssertNil(Safety.passwordProblem("abcd", again: "abcd"))
    }

    func testSpace() {
        XCTAssertFalse(Safety.enoughSpace(freeBytes: 39_999_999_999, doneEspExists: false))
        XCTAssertTrue(Safety.enoughSpace(freeBytes: 40_000_000_000, doneEspExists: false))
        XCTAssertFalse(Safety.enoughSpace(freeBytes: nil, doneEspExists: false))
        XCTAssertTrue(Safety.enoughSpace(freeBytes: 1, doneEspExists: true))
    }

    func testDoneEspAndFreeBytes() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("ana-test-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir.appendingPathComponent(".done"), withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        XCTAssertFalse(Safety.doneEspExists(out: dir.path))
        FileManager.default.createFile(atPath: dir.path + "/.done/esp", contents: nil)
        XCTAssertTrue(Safety.doneEspExists(out: dir.path))
        XCTAssertNotNil(Safety.freeBytes(atOrAbove: dir.path + "/not/yet/made"))
    }

    func testDecimalSizes() {
        XCTAssertEqual(Safety.formatSize(61_530_439_680), "61.5 GB")
        XCTAssertEqual(Safety.formatSize(1_000_000_000), "1 GB")
        XCTAssertEqual(Safety.formatSize(500_107_862_016), "500.1 GB")
        XCTAssertEqual(Safety.formatSize(1_000_204_886_016), "1 TB")
        XCTAssertEqual(Safety.formatSize(512), "512 B")
    }
}

final class DriveListTests: XCTestCase {
    func testUnavailableDrivesAreListedWithTheirReason() {
        let listed = Safety.listedDisks(MockData.disks, showFixed: false)
        XCTAssertEqual(listed.map(\.id), ["disk1", "disk4", "disk5", "disk6"], "the system drive is never listed, order is by number")
        XCTAssertEqual(Safety.unavailableReason(MockData.disks[1], showFixed: false), "This isn\u{2019}t a removable USB drive.")
        XCTAssertNil(Safety.unavailableReason(MockData.disks[1], showFixed: true))
        XCTAssertEqual(Safety.unavailableReason(MockData.disks[4], showFixed: false), "Use a drive of 32 GB or larger.")
        XCTAssertNil(Safety.unavailableReason(MockData.disks[2], showFixed: false))
    }

    func testLocationAndNumber() {
        XCTAssertEqual(Safety.driveNumber("disk12s3"), 12)
        XCTAssertEqual(Safety.locationText(MockData.disks[2]), "Disk 4")
        XCTAssertEqual(Safety.locationText(MockData.disks[1]), "Disk 1, Internal")
    }

    func testUserNameIsAtMost31Characters() {
        XCTAssertTrue(Safety.isValidUsername("a" + String(repeating: "b", count: 30)))
        XCTAssertFalse(Safety.isValidUsername("a" + String(repeating: "b", count: 31)))
    }

    func testStepTitlesAndUnknownId() {
        XCTAssertEqual(StepNames.title(id: "verify", core: "raw core words"), "Reading the USB drive back\u{2026}")
        XCTAssertEqual(StepNames.title(id: "nope", core: "raw core words"), "Working\u{2026}")
    }
}
