import XCTest
@testable import M27InstallerKit

/// A PC with the stick on disk0 (ESP, then its APFS store) and, after them, room for a partition target; disk1 is a
/// second disk, disk2 a small one.
final class Fake {
    var replies: [String: [String: Any]] = [:]
    init() {
        replies["info /"] = ["APFSPhysicalStores": [["APFSPhysicalStore": "disk0s2"]], "ParentWholeDisk": "disk3", "VolumeName": "M27"]
        replies["info disk0s2"] = ["ParentWholeDisk": "disk0"]
        replies["list physical"] = ["AllDisksAndPartitions": [
            disk("disk10", 500, [part("disk10s1", "Microsoft Basic Data", 400, "Data"), part("disk10s2", "Linux", 90)]),
            disk("disk0", 1000, [
                part("disk0s1", "EFI", 1), part("disk0s2", "Apple_APFS", 40),
                part("disk0s3", "EFI", 1), part("disk0s4", "Apple_APFS", 250),
                part("disk0s5", "EFI", 1), part("disk0s6", "Apple_APFS", 250),
            ]),
            disk("disk2", 32, []),
        ]]
        replies["list"] = ["AllDisksAndPartitions": [
            ["APFSPhysicalStores": [["DeviceIdentifier": "disk0s4"]], "APFSVolumes": [["VolumeName": "anathema"]]],
        ]]
        replies["info disk0"] = ["WholeDisk": true, "MediaName": "Stick disk", "Internal": true, "TotalSize": gb(1000)]
        replies["info disk10"] = ["WholeDisk": true, "IORegistryEntryName": "Other", "Removable": true, "TotalSize": gb(500)]
        replies["info disk2"] = ["WholeDisk": true, "MediaName": "Small", "TotalSize": gb(32)]
    }
    func diskutil(_ args: [String]) -> [String: Any]? {
        replies[args.filter { $0 != "-plist" }.joined(separator: " ")]
    }
    func targets(dry: Bool = false) -> (targets: [Target], note: String?) { Disks.candidates(dry: dry, diskutil: diskutil) }
}
func gb(_ n: Int) -> NSNumber { NSNumber(value: UInt64(n) * 1_000_000_000) }
func disk(_ id: String, _ size: Int, _ parts: [[String: Any]]) -> [String: Any] {
    ["DeviceIdentifier": id, "Size": gb(size), "Partitions": parts]
}
func part(_ id: String, _ content: String, _ size: Int, _ name: String = "") -> [String: Any] {
    ["DeviceIdentifier": id, "Content": content, "Size": gb(size), "VolumeName": name]
}

final class GateTests: XCTestCase {
    func facts(_ change: (inout GateFacts) -> Void = { _ in }) -> GateFacts {
        var f = GateFacts(cpuVendor: "GenuineIntel", cpuBrand: "", translated: false, productVersion: "27.3", productBuild: "26C62",
                          markerExists: true, rootVolumeName: { "M27" })
        change(&f)
        return f
    }

    func testOnlyTheStickPasses() {
        XCTAssertNil(Gate.failure(facts()))
        XCTAssertNil(Gate.failure(facts { $0.cpuVendor = "AuthenticAMD" }))
        XCTAssertNil(Gate.failure(facts { $0.cpuVendor = nil; $0.cpuBrand = "AMD Ryzen 7 5800X" }))
        let broken: [(inout GateFacts) -> Void] = [
            { $0.cpuVendor = "Apple" }, { $0.cpuVendor = nil }, { $0.cpuVendor = nil; $0.cpuBrand = "Apple M3 Pro" }, { $0.translated = true },
            { $0.productVersion = "27.2" }, { $0.productBuild = "26C5056a" }, { $0.markerExists = false },
            { $0.rootVolumeName = { "Macintosh HD" } }, { $0.rootVolumeName = { "" } },
        ]
        for b in broken { XCTAssertNotNil(Gate.failure(facts(b))) }
    }

    func testTheVolumeIsAskedLast() {
        var asked = false
        _ = Gate.failure(facts { $0.markerExists = false; $0.rootVolumeName = { asked = true; return "M27" } })
        XCTAssertFalse(asked)
    }
}

final class DiskTests: XCTestCase {
    func testListsDisksAndPartitionsButNeverTheStick() {
        let t = Fake().targets().targets
        // disk0 itself is the running disk, disk2 is small, disk0s2 is the stick's store
        XCTAssertEqual(t.map(\.id), ["disk0s4", "disk10"])
        let p = t[0]
        XCTAssertTrue(p.isPartition)
        XCTAssertEqual(p.model, "Stick disk \u{2014} partition anathema")
        XCTAssertEqual(p.kind, "internal partition")
        XCTAssertEqual(p.esp, "disk0s3, 1 GB")
        XCTAssertEqual(p.contents, "Erases disk0s4 Mac \"anathema\" and the startup partition before it (disk0s3, 1 GB)")
        XCTAssertEqual(p.erases, "anathema")
        let d = t[1]
        XCTAssertEqual(d.model, "Other")
        XCTAssertEqual(d.kind, "external, removable")
        XCTAssertEqual(d.sizeText, "500 GB")
        XCTAssertEqual(d.contents, "disk10s1 Microsoft Basic Data \"Data\"; disk10s2 Linux")
        XCTAssertEqual(d.erases, "Data, and 1 partition whose name we can't read")
    }

    // disk0s6 is Apple_APFS with no container: not offered. With one it is.
    func testAPFSPartitionWithoutContainerIsNotOffered() {
        let f = Fake()
        XCTAssertFalse(f.targets().targets.contains { $0.id == "disk0s6" })
        f.replies["list"] = ["AllDisksAndPartitions": [["APFSPhysicalStores": [["DeviceIdentifier": "disk0s6"]], "APFSVolumes": []]]]
        XCTAssertTrue(f.targets().targets.contains { $0.id == "disk0s6" })
    }

    func testAStartupPartitionSmallerThanTheSticksIsRefused() {
        let f = Fake()
        f.replies["list physical"] = ["AllDisksAndPartitions": [disk("disk0", 1000, [
            part("disk0s1", "EFI", 2), part("disk0s2", "Apple_APFS", 40), part("disk0s3", "EFI", 1), part("disk0s4", "Linux", 250),
        ])]]
        XCTAssertEqual(f.targets().targets, [])
    }

    func testRefusesToGuessTheRunningDisk() {
        let f = Fake()
        f.replies["info /"] = nil
        XCTAssertEqual(f.targets().targets, [])
        XCTAssertEqual(f.targets().note, Disks.refusal)
        XCTAssertNil(f.targets(dry: true).note)
    }

    func testDryRunListsTheRunningDiskFlagged() {
        let t = Fake().targets(dry: true).targets
        XCTAssertEqual(t.map(\.id), ["disk0", "disk0s4", "disk10"])
        XCTAssertTrue(t[0].isRoot)
        XCTAssertEqual(t[0].kind, "RUNNING SYSTEM")
    }

    func testRecheckSeesEveryChange() {
        let shown = Fake().targets().targets
        XCTAssertTrue(Disks.unchanged(shown, Fake().targets().targets))
        XCTAssertFalse(Disks.unchanged(shown, Array(shown.dropLast())))
        for change in [{ (t: inout Target) in t.id = "disk9" }, { $0.model = "x" }, { $0.size += 1 }, { $0.contents = "x" }] {
            var now = shown
            change(&now[1])
            XCTAssertFalse(Disks.unchanged(shown, now))
        }
    }
}

final class WordsTests: XCTestCase {
    func testOnlyTheExactIdentifierConfirms() {
        let d = Fake().targets().targets[1]
        XCTAssertTrue(Confirmation.matches(typed: "disk10", target: d))
        for no in ["disk1", "Disk10", "disk10 ", " disk10", "disk100", ""] {
            XCTAssertFalse(Confirmation.matches(typed: no, target: d), no)
        }
        XCTAssertFalse(Confirmation.matches(typed: "", target: nil))
    }

    func testConfirmationNamesModelSizeAndId() {
        let t = Fake().targets().targets
        XCTAssertEqual(Confirmation.label(t[1]), "Type disk10 to confirm that Other (500 GB) will be erased:")
        XCTAssertEqual(Confirmation.question(t[1]), "Erase Other (500 GB)?")
        XCTAssertTrue(Confirmation.label(t[0]).hasPrefix("Two partitions are erased: disk0s4 (250 GB) and the startup partition before it (disk0s3, 1 GB)."))
        XCTAssertTrue(Confirmation.consequence(t[0]).contains("and the startup partition before it (disk0s3, 1 GB)"))
    }

    func testFailureClassification() {
        XCTAssertTrue(Failure.mayHaveErased(run: Data()))
        XCTAssertTrue(Failure.mayHaveErased(run: Data("m27inst: x\nm27inst: erasing now\n".utf8)))
        XCTAssertFalse(Failure.mayHaveErased(run: Data("m27inst: FAIL no such disk\n".utf8)))
    }

    func testLogFilterKeepsWholeLinesWithoutTheNoise() {
        var f = LogFilter()
        XCTAssertEqual(f.take("m27inst: a"), "")
        XCTAssertEqual(f.take(" b\ndyld[12]: open() failed due to 2\n\nm27"), "m27inst: a b\n")
        XCTAssertEqual(f.take("inst: c\r\nrest"), "m27inst: c\r\n")
    }

    func testCopyProgress() {
        var p = CopyProgress()
        XCTAssertEqual(p.read("m27inst: ... copying, 100 MiB used on target\n"), [])
        XCTAssertEqual(p.read("m27inst: copy size: 2048 MiB (approximate)\n"), [.sized])
        XCTAssertEqual(p.read("m27inst: ... copying, 1024 MiB used on target\n"), [.copying(
            percent: 50, status: "Copying the system: 50% (1.0 of about 2.0 GB). Do not power off or remove the stick.")])
        XCTAssertEqual(p.read("m27inst: ... copying, 2040 MiB used on target\n"), [.finishing])
        XCTAssertEqual(p.read("m27inst: ... copying, 1024 MiB used on target\n"), [])
        XCTAssertEqual(p.read("m27inst: root copy done after 5 s\n"), [.finishing])
    }
}
