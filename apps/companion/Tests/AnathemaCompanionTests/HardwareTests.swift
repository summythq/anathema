import XCTest
import AppKit
import AnathemaKit
@testable import AnathemaCompanion

final class HardwareReportTests: XCTestCase {
    private func mock() -> PCSnapshot {
        MockHardwareProbe().snapshot(info: MockSystemInfo().read(), appVersion: "1.0.0")
    }

    func testTheReportHasWhatDevelopersAskFor() {
        let text = HardwareReport.text(mock(), scrubber: Scrubber())
        for expected in ["Anathema: 1.0.0", "App: 1.0.0, build a1b2c3d", "macOS: 27.3 (27D5105a)", "Board: Dell Inc. 0PC5F7", "Processor: Intel(R) Core(TM) i5-4570",
                         "Resize BAR: Looks off (256 MB memory window)", "PCI 1002:67df, subsystem 1028:05a4, class 030000",
                         "driver: net.summyt.anathema.em (AnathemaEM)", "Wi-Fi", "PCI 14c3:7961", "driver: none", "codec 1028:05a4",
                         "USB 0a12:0001", "1: 2560 x 1440, 60 Hz", "Kernel_2026-12-21-090113.panic"] {
            XCTAssertTrue(text.contains(expected), "\(expected) is missing from:\n\(text)")
        }
    }

    /// Every field a registry entry can carry is filled with something personal, as are the strings the report takes
    /// from elsewhere. None of it may come out.
    func testNoPersonalValueComesOutOfTheReport() {
        let spoil: [String: Any] = [
            "IOPlatformSerialNumber": "C02ZX9ABCDEF", "USB Serial Number": "1234ABCD5678", "kUSBSerialNumberString": "1234ABCD5678",
            "Serial Number": "S4EVNF0M812345", "IOMACAddress": Data([0xa4, 0x83, 0xe7, 0x12, 0x9b, 0x0c]), "IO80211SSID": "Doe Family 5G",
            "USB Product Name": "Jane's Phone", "IOUserName": "jdoe",
        ]
        var s = mock()
        s.pci.append(MockHardwareProbe.pci(0x10ec, 0x8168, 0x020000, model: "Card of jdoe serial number: WD-WCC4E1234567 at a4:83:e7:12:9b:0c",
                                           extra: spoil, children: [MockHardwareProbe.driver("Janes-Mac-ProDriver", "com.jdoe./Users/jdoe/x")]))
        s.usb.append(RegNode(className: "IOUSBHostDevice", kinds: ["IOUSBHostDevice"],
                             properties: spoil.merging(["idVendor": 0x0bda, "idProduct": 0x8812, "bDeviceClass": 0]) { _, b in b }))
        s.boardVendor = "Jane Quimby Doe"
        s.board = "board of bob@example.com 192.168.1.42"
        s.bios = "/Users/jdoe/Tax Returns"
        s.processor = "CPU of Janes-Mac-Pro, SSID=OtherNet"
        s.anathema = "1.0 5f0c1e2d-1111-2222-3333-944455556666 fe80::1c2a:9ff:fe33:4455"
        s.crashes = ["Kernel_2026-12-21-090113_Janes-Mac-Pro.panic", "jdoe-tool-2026-12-21-090113.ips", "Other_2026-12-21-090113_Marys-PC.crash"]
        let text = HardwareReport.text(s, scrubber: Planted.identity)
        ScrubberTests().assertNothingPlanted(text)
        XCTAssertNil(text.range(of: "Marys-PC"), text)
        XCTAssertNil(text.range(of: "Phone"), text)
        XCTAssertTrue(text.contains("USB 0bda:8812"), "the ids stay")
        XCTAssertTrue(text.contains("PCI 10ec:8168"))
    }

    func testTheRegistryEntryKeepsNoSerialNumber() {
        let node = RegNode(properties: ["USB Serial Number": "1234ABCD5678", "Serial Number": "S4EVNF0M812345", "idVendor": 1])
        XCTAssertFalse(String(describing: node).contains("1234ABCD5678"))
        XCTAssertFalse(String(describing: node).contains("S4EVNF0M812345"))
        XCTAssertFalse(RegNode.keys.contains { $0.lowercased().contains("serial") })
    }

    func testTheReportNamesAnInstallThatSaysZeroOneZeroAsItIs() {
        var info = MockSystemInfo().read()
        info.install?.system = "0.1.0"
        let text = HardwareReport.text(MockHardwareProbe().snapshot(info: info, appVersion: "0.2.0"), scrubber: Scrubber())
        XCTAssertTrue(text.contains("Anathema: 0.1.0 or 0.1.1\nApp: 0.2.0, build a1b2c3d\n"), text)
    }

    func testResizeBAR() {
        func card(_ vendor: UInt32, _ bytes: Int) -> String {
            var s = PCSnapshot()
            s.pci = [MockHardwareProbe.pci(vendor, 1, 0x030000, extra: ["IODeviceMemory": [[["length": bytes]], [["length": 4096]]]])]
            return Parts.resizeBAR(s)
        }
        XCTAssertEqual(card(0x1002, 8 << 30), "Looks on (a graphics card has a 8 GB memory window)")
        XCTAssertEqual(card(0x10de, 256 << 20), "Not known for NVIDIA cards (256 MB memory window)")
        XCTAssertEqual(card(0x8086, 8 << 30), "Not known", "built in Intel graphics say nothing about it")
    }

    func testSMBIOSGivesTheBoardAndOnlyMarksSerialsForRemoval() {
        func entry(_ kind: UInt8, _ formatted: [UInt8], _ strings: [String]) -> [UInt8] {
            [kind, UInt8(4 + formatted.count), 0, 0] + formatted + strings.flatMap { Array($0.utf8) + [0] } + [0]
        }
        let table = entry(2, [1, 2, 0, 3], ["ASUSTeK", "PRIME B550M", "MB-SERIAL-99"]) + entry(127, [], [""])
        let s = SMBIOS.parse(Data(table))
        XCTAssertEqual([s.boardVendor, s.board], ["ASUSTeK", "PRIME B550M"])
        XCTAssertEqual(s.serials, ["MB-SERIAL-99"])
        XCTAssertEqual(SMBIOS.parse(Data([2, 200, 0])), SMBIOS(), "a short table is not read past its end")
    }

    func testOnlyRecentCrashReportsAreListed() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("crashes-\(UUID())")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        for (name, days) in [("new.ips", 1.0), ("old.ips", 8.0), ("notes.txt", 1.0), ("k.panic", 6.0)] {
            let u = dir.appendingPathComponent(name)
            try Data("x".utf8).write(to: u)
            try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSinceNow: -days * 86400)], ofItemAtPath: u.path)
        }
        XCTAssertEqual(LogFiles.crashReports(in: [dir], now: Date()).map(\.lastPathComponent), ["new.ips", "k.panic"])
    }
}

final class WhatWorksTests: XCTestCase {
    typealias M = MockHardwareProbe

    private func state(_ node: RegNode, metal: Bool = true, only: Bool = true) -> WorkState? {
        Parts.pci(node, hasMetal: metal, onlyGraphics: only)?.state
    }

    func testGraphics() {
        let accel = RegNode(className: "AMDAccelerator", kinds: ["IOAccelerator"], properties: ["CFBundleIdentifier": "com.apple.kext.AMDRadeonX4000"])
        XCTAssertEqual(state(M.pci(0x1002, 1, 0x030000, children: [accel])), .working)
        XCTAssertEqual(state(M.pci(0x1002, 1, 0x030000, children: [accel]), metal: false), .unaccelerated)
        let ours = M.driver("AnathemaAccel", Parts.fakeAccelerator, kinds: ["IOAccelerator"])
        XCTAssertEqual(state(M.pci(0x1234, 0x1111, 0x030000, children: [ours])), .unaccelerated)
        XCTAssertEqual(state(M.pci(0x10de, 1, 0x030000)), .unaccelerated, "the only card draws the firmware's picture")
        XCTAssertEqual(state(M.pci(0x10de, 1, 0x030000), only: false), .unsupported)
    }

    func testNetworkAndSoundNeedMoreThanADriver() {
        let bare = M.driver("Some", "net.example.some")
        XCTAssertEqual(state(M.pci(0x8086, 1, 0x020000, children: [bare])), .unsupported)
        XCTAssertEqual(state(M.pci(0x8086, 1, 0x040300, children: [bare])), .unsupported)
        let engine = RegNode(kinds: ["IOAudioEngine"])
        XCTAssertEqual(state(M.pci(0x8086, 1, 0x040300, children: [M.driver("H", "a.b", children: [engine])])), .working)
        let wifi = RegNode(kinds: ["IONetworkInterface", "IO80211Interface"])
        let part = Parts.pci(M.pci(0x8086, 1, 0x020000, children: [M.driver("W", "a.w", children: [wifi])]), hasMetal: true, onlyGraphics: true)
        XCTAssertEqual(part?.kind, .wifi)
        XCTAssertEqual(part?.state, .working)
    }

    func testAnotherDevicesDriverDoesNotCount() {
        let behind = M.pci(0x8086, 2, 0x020000, children: [RegNode(kinds: ["IONetworkInterface"])])
        XCTAssertEqual(state(M.pci(0x8086, 1, 0x020000, children: [behind])), .unsupported)
    }
}

@MainActor
final class ReportButtonTests: XCTestCase {
    func testOneButtonMakesTheReportAndItCanBeCopiedAndSaved() async throws {
        let desktop = FileManager.default.temporaryDirectory.appendingPathComponent("desk-\(UUID())")
        try FileManager.default.createDirectory(at: desktop, withIntermediateDirectories: true)
        var shown: [URL] = []
        let model = CompanionModel(appVersion: "1.0.0", provider: MockSystemInfo(),
                                   compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                                   checker: nil, prefs: Preferences(defaults: UserDefaults(suiteName: "t-\(UUID())")!),
                                   reveal: { shown.append($0) }, desktop: desktop, probe: MockHardwareProbe())
        await model.loadHardware()
        XCTAssertNil(model.report, "nothing is made before the button")
        await model.makeReport()
        let report = try XCTUnwrap(model.report)
        let board = NSPasteboard.withUniqueName()
        model.copyReport(to: board)
        XCTAssertEqual(board.string(forType: .string), report)
        model.saveReport()
        model.saveReport()
        XCTAssertEqual(shown.count, 2)
        XCTAssertNotEqual(shown[0].lastPathComponent, shown[1].lastPathComponent, "the first file stays")
        XCTAssertEqual(try String(contentsOf: shown[0], encoding: .utf8), report)
        XCTAssertEqual(model.workRows(try XCTUnwrap(model.snapshot)).first?.title, "Processor")
    }
}
