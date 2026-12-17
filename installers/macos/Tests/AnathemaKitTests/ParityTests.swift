import XCTest
@testable import AnathemaKit

final class ParityTests: XCTestCase {
    func testRowsThatReadTheSameBecomeOneWithEveryId() {
        let checks = ["8086:a170", "1002:ab00", "10de:0fbc"].map {
            CheckResult(item: "audio", name: "HD Audio [\($0)]", status: .unsupported, detail: "no sound")
        } + [CheckResult(item: "storage", name: "AHCI [8086:a102]", status: .supported, detail: "")]
        let rows = CheckRow.grouped(EventStatusVerdicts().rows(for: checks))
        XCTAssertEqual(rows.map(\.count), [3, 1])
        XCTAssertEqual(rows[0].technical, ["Device ID: 8086:a170", "Device ID: 1002:ab00", "Device ID: 10de:0fbc"])
        XCTAssertTrue(rows[0].spokenSummary.contains("3 of them"))
    }

    func testRowsWithAnotherVerdictStayApart() {
        let checks = [CheckResult(item: "storage", name: "A", status: .supported, detail: ""),
                      CheckResult(item: "storage", name: "A", status: .unsupported, detail: "")]
        XCTAssertEqual(CheckRow.grouped(EventStatusVerdicts().rows(for: checks)).count, 2)
    }

    func testTheBuildNeverSaysItIsWritingTheUSBDrive() {
        var a = Activity(imageOnly: true)
        for id in ["write", "verify"] {
            a.apply(.step(id: id, title: "x"))
            XCTAssertFalse(a.currentTitle!.contains("USB"), id)
        }
        for id in ["source", "seal"] { XCTAssertNotEqual(StepNames.title(id: id, core: "x"), Texts.working) }
    }

    func testTheCompilerCheckFailsWithoutADeveloperFolder() {
        XCTAssertFalse(Safety.compilerInstalled(xcodeSelect: "/usr/bin/false"))
        XCTAssertFalse(Safety.compilerInstalled(xcodeSelect: "/nonexistent"))
    }
}
