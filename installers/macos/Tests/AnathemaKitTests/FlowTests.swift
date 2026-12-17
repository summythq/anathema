import XCTest
@testable import AnathemaKit

final class FlowTests: XCTestCase {
    func testScreenOrder() {
        XCTAssertEqual(Screen.allCases.map(\.title), ["Welcome", "Check this PC", "License", "Account",
                                                       "Download & build", "Choose a USB drive", "Confirm", "Write & verify", "Done"])
        XCTAssertEqual(Screen.welcome.next, .check)
        XCTAssertEqual(Screen.write.next, .done)
        XCTAssertNil(Screen.done.next)
        XCTAssertNil(Screen.welcome.previous)
    }

    func testCheckGate() {
        var c = FlowContext()
        XCTAssertFalse(Flow.canAdvance(from: .check, c), "blocked while the check runs")
        c.checkFinished = true
        c.checkRows = EventStatusVerdicts().rows(for: MockData.checks(bad: false))
        XCTAssertTrue(Flow.canAdvance(from: .check, c))
        c.checkRows = EventStatusVerdicts().rows(for: MockData.checks(bad: true))
        XCTAssertFalse(Flow.canAdvance(from: .check, c))
        c.skipCheck = true
        XCTAssertTrue(Flow.canAdvance(from: .check, c))
    }

    func testLicenseGateAndNoDefault() {
        var c = FlowContext()
        XCTAssertFalse(Flow.canAdvance(from: .license, c))
        c.licenseLoaded = true
        XCTAssertTrue(Flow.canAdvance(from: .license, c))
        XCTAssertEqual(Flow.nextLabel(.license), "Agree")
        XCTAssertEqual(Flow.nextLabel(.welcome), "Begin")
        XCTAssertEqual(Flow.nextLabel(.account), "Download & build")
        XCTAssertEqual(Flow.nextLabel(.build), "Choose a USB drive")
        XCTAssertEqual(Flow.nextLabel(.check), "Next")
        XCTAssertFalse(Flow.hasDefaultButton(.license))
        XCTAssertFalse(Flow.hasDefaultButton(.confirm))
        XCTAssertTrue(Flow.hasDefaultButton(.welcome))
    }

    func testAccountGate() {
        var c = FlowContext()
        c.username = "aiyan"; c.password = "abcd"; c.passwordAgain = "abcd"
        XCTAssertFalse(Flow.canAdvance(from: .account, c), "needs the space check")
        c.spaceOK = true
        XCTAssertTrue(Flow.canAdvance(from: .account, c))
        c.passwordAgain = "abc"
        XCTAssertFalse(Flow.canAdvance(from: .account, c))
        c.passwordAgain = "abcd"; c.username = "1x"
        XCTAssertFalse(Flow.canAdvance(from: .account, c))
    }

    func testStickAndConfirmGate() {
        var c = FlowContext()
        XCTAssertFalse(Flow.canAdvance(from: .stick, c))
        let usb = MockData.disks[2]
        c.selectedDisk = usb
        XCTAssertTrue(Flow.canAdvance(from: .stick, c))
        c.selectedDisk = MockData.disks[1]
        XCTAssertFalse(Flow.canAdvance(from: .stick, c), "fixed disk without the advanced toggle")
        c.showFixed = true
        XCTAssertTrue(Flow.canAdvance(from: .stick, c))

        c.selectedDisk = usb
        XCTAssertFalse(Flow.canAdvance(from: .confirm, c))
        c.typedName = "SanDisk Ultra"
        XCTAssertFalse(Flow.canAdvance(from: .confirm, c), "backup box not ticked")
        c.backupTicked = true
        XCTAssertTrue(Flow.canAdvance(from: .confirm, c))
        c.typedName = "SanDisk"
        XCTAssertFalse(Flow.canAdvance(from: .confirm, c))
    }

    func testBackRules() {
        XCTAssertFalse(Flow.canGoBack(from: .welcome, running: false))
        XCTAssertTrue(Flow.canGoBack(from: .check, running: false))
        XCTAssertFalse(Flow.canGoBack(from: .build, running: true))
        XCTAssertFalse(Flow.canGoBack(from: .write, running: false))
        XCTAssertFalse(Flow.canGoBack(from: .done, running: false))
    }

    func testBuildAndWriteGates() {
        var c = FlowContext()
        XCTAssertFalse(Flow.canAdvance(from: .build, c))
        c.buildFinished = true
        XCTAssertTrue(Flow.canAdvance(from: .build, c))
        XCTAssertFalse(Flow.canAdvance(from: .write, c))
        c.writeFinished = true
        XCTAssertTrue(Flow.canAdvance(from: .write, c))
    }
}
