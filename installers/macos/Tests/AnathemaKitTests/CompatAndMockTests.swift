import XCTest
@testable import AnathemaKit

final class MockCoreTests: XCTestCase {
    func run(_ cmd: CoreCommand, _ scenario: MockScenario = .ok, password: String? = nil) async -> (events: [CoreEvent], exit: ExitInfo?) {
        let run = MockCore(scenario: scenario, speed: 0).start(cmd, password: password)
        var events: [CoreEvent] = [], exit: ExitInfo?
        for await o in run.outputs {
            switch o {
            case .event(let e): events.append(e)
            case .exited(let i): exit = i
            }
        }
        return (events, exit)
    }

    func testCheckHasNineParts() async {
        let (events, exit) = await run(.check)
        XCTAssertEqual(exit?.code, 0)
        let parts = events.compactMap { e -> String? in if case .check(let c) = e { return c.item } else { return nil } }
        XCTAssertEqual(Set(parts), Set(CheckResult.partOrder))
        XCTAssertEqual(events.filter { if case .limitation = $0 { return true } else { return false } }.count, 6)
    }

    func testLicenseExit3() async {
        let (events, exit) = await run(.showLicense(cache: "C"))
        XCTAssertEqual(exit?.code, 3)
        XCTAssertTrue(events.contains { if case .license(_, let t) = $0 { return t.hasPrefix("SAMPLE LICENSE") } else { return false } })
    }

    func testNoDisksAndBadHardware() async {
        let (d, _) = await run(.disks, .noDisks)
        XCTAssertEqual(d, [.done])
        let (events, _) = await run(.check, .badHardware)
        let results = events.compactMap { e -> CheckResult? in if case .check(let c) = e { return c } else { return nil } }
        XCTAssertTrue(Safety.checkBlocksNext(EventStatusVerdicts().rows(for: results)))
    }

    func testBuildScenarios() async {
        let ok = await run(.build(cache: "C", out: "O", user: "me", assets: nil), .ok, password: "abcd")
        XCTAssertEqual(ok.exit?.code, 0)
        XCTAssertTrue(ok.events.contains(.built(out: "O", user: "me")))
        let bad = await run(.build(cache: "C", out: "O", user: "me", assets: nil), .buildError, password: "abcd")
        XCTAssertEqual(bad.exit?.code, 1)
        let net = await run(.fetch(cache: "C"), .fetchNetwork)
        XCTAssertEqual(net.exit?.code, 1)
    }

    func testWriteScenarios() async {
        let ok = await run(.writeStick(disk: "disk4", out: "O", allowFixed: false))
        XCTAssertEqual(ok.exit?.code, 0)
        XCTAssertTrue(ok.events.contains { if case .next = $0 { return true } else { return false } })
        let admin = await run(.writeStick(disk: "disk4", out: "O", allowFixed: false), .admin)
        XCTAssertEqual(admin.exit?.code, 1)
        let err = await run(.writeStick(disk: "disk4", out: "O", allowFixed: false), .writeError)
        XCTAssertEqual(err.exit?.code, 1)
    }

    func testNextStepsText() {
        let normal = Texts.nextSteps(storageUnsupported: false)
        XCTAssertEqual(normal.count, 5)
        XCTAssertTrue(normal[2].contains("F12"))
        XCTAssertTrue(Texts.nextSteps(storageUnsupported: true)[1].contains("AHCI"))
    }
}
