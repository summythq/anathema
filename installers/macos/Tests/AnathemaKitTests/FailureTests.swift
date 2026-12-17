import XCTest
@testable import AnathemaKit

final class FailureTests: XCTestCase {
    static let codes = ["license", "space", "assets", "fetch", "args", "platform", "confirm", "disk", "system-disk",
                        "fixed-disk", "too-small", "admin", "failed", "network", "timeout", "drive-gone", "rt", "verify"]

    func testEveryCoreCodeHasAMessageAndAnAction() {
        for code in Self.codes {
            let f = FailureMessages.failure(code: code, text: "raw core text", hint: "raw hint")
            XCTAssertNotNil(FailureMessages.table[code], code)
            XCTAssertFalse(f.message.isEmpty, code)
            XCTAssertFalse(f.todo.isEmpty, code)
            XCTAssertFalse(f.action.label.isEmpty, code)
        }
        XCTAssertEqual(Set(FailureMessages.table.keys), Set(Self.codes), "the table has no codes the test does not know")
    }

    func testPlainTextHidesDeveloperWords() {
        let banned = ["exit code", "stderr", "kext", "core", "json", "qemu", "hwdb", "compat", "os error", "0x"]
        for (code, entry) in FailureMessages.table {
            for word in banned {
                XCTAssertFalse((entry.message + " " + entry.todo).lowercased().contains(word), "\(code): \(word)")
            }
        }
    }

    func testUnknownCodeFallsBackToSomethingWentWrongAndTryAgain() {
        for code in ["nope", "", nil] as [String?] {
            let f = FailureMessages.failure(code: code)
            XCTAssertEqual(f.message, "Something went wrong.")
            XCTAssertEqual(f.action, .tryAgain)
        }
    }

    func testRawTextExitCodeAndStderrAreOnlyInDetails() {
        let f = FailureMessages.failure(code: "failed", text: "step root: No space left on device (os error 28)",
                                        hint: "free some space", exitCode: 1, stderrTail: "boom\n")
        XCTAssertFalse(f.message.contains("os error"))
        XCTAssertFalse(f.todo.contains("os error"))
        for part in ["Code: failed", "No space left on device", "free some space", "Exit code: 1", "boom"] {
            XCTAssertTrue(f.details.contains(part), part)
        }
    }

    func testActionsAreTheRightOnes() {
        XCTAssertEqual(FailureMessages.failure(code: "too-small").action, .chooseAnotherStick)
        XCTAssertEqual(FailureMessages.failure(code: "system-disk").action, .chooseAnotherStick)
        XCTAssertEqual(FailureMessages.failure(code: "fetch").action, .tryAgain)
        XCTAssertEqual(FailureMessages.failure(code: "space").action, .goBack)
        XCTAssertEqual(ErrorAction.allLabels, ["Try again", "Choose another USB drive", "Go back", "Confirm again"])
    }

    func testRunSummaryTurnsCoreErrorsIntoWords() {
        var s = RunSummary()
        s.add(.event(.error(code: "fetch", text: "error sending request", hint: "check the network")))
        s.add(.exited(ExitInfo(code: 1, stderrTail: "tail")))
        let f = s.userFailure(.fetch(cache: "/tmp"))
        XCTAssertEqual(f?.action, .tryAgain)
        XCTAssertTrue(f?.details.contains("error sending request") == true)
        XCTAssertFalse(f?.message.contains("error sending") == true)

        var none = RunSummary()
        none.add(.exited(ExitInfo(code: 9, stderrTail: "")))
        XCTAssertEqual(none.userFailure(.disks)?.message, "Something went wrong.")

        var admin = RunSummary()
        admin.add(.exited(ExitInfo(code: 1, adminRefused: true)))
        XCTAssertEqual(admin.userFailure(.disks)?.action, .tryAgain)
    }
}

extension ErrorAction {
    static var allLabels: [String] { [ErrorAction.tryAgain, .chooseAnotherStick, .goBack, .confirmAgain].map(\.label) }
}

final class ProgressTextTests: XCTestCase {
    func testStepNamesAreMappedAndUnknownIdsSayWorking() {
        let expected = ["catalog": "Looking for macOS on Apple's servers\u{2026}", "license": "Checking Apple's license\u{2026}",
                        "download": "Downloading macOS from Apple\u{2026}", "checksum": "Checking the download\u{2026}",
                        "extract": "Unpacking macOS\u{2026}", "aot": "Preparing macOS for this PC\u{2026}",
                        "root": "Putting the system together\u{2026}", "apfs": "Writing the macOS volume\u{2026}",
                        "kernel": "Preparing the startup files\u{2026}", "esp": "Setting up the boot partition\u{2026}"]
        for (id, text) in expected { XCTAssertEqual(StepNames.title(id: id, core: "core words"), text, id) }
        XCTAssertEqual(StepNames.title(id: "mystery", core: "core words"), "Working\u{2026}")
        var a = Activity()
        a.apply(.step(id: "download", title: "Downloading macOS 27.3 from Apple"))
        XCTAssertEqual(a.currentTitle, "Downloading macOS from Apple\u{2026}")
    }

    func testEstimateWaitsTenSecondsThenRoundsToMinutes() {
        var e = ETAEstimator()
        e.add(fraction: 0.00, at: 0)
        e.add(fraction: 0.05, at: 5)
        XCTAssertNil(e.text(at: 5), "under 10 seconds of data")
        e.add(fraction: 0.10, at: 10)
        // 1% per second: 90 seconds left, which is 2 minutes when rounded
        XCTAssertEqual(e.text(at: 10), "about 2 minutes left")
        e.add(fraction: 0.30, at: 30)
        // still 1% per second: 70 seconds left
        XCTAssertEqual(e.text(at: 30), "about 1 minute left")
    }

    func testNoEstimateWithoutMovementAndItResetsPerStep() {
        var e = ETAEstimator()
        e.add(fraction: 0.2, at: 0); e.add(fraction: 0.2, at: 20)
        XCTAssertNil(e.text(at: 20), "no progress means no guess")
        e.reset()
        XCTAssertNil(e.text(at: 30))
    }

    func testLongWaitsRoundToWholeMinutes() {
        var e = ETAEstimator()
        e.add(fraction: 0.0, at: 0); e.add(fraction: 0.01, at: 12)
        XCTAssertEqual(e.text(at: 12), "about 20 minutes left")
    }
}

final class CheckRowTextTests: XCTestCase {
    func testChipsAreSpokenAsPhrases() {
        XCTAssertEqual([Verdict.works, .partly, .untested, .notYet].map(\.spokenLabel), ["works", "partly works", "untested", "not supported yet"])
    }

    func testIdsAreStrippedFromTheNameAndKeptForDetails() {
        let rows = EventStatusVerdicts().rows(for: [CheckResult(item: "network", name: "Intel I217-LM [8086:153a]", status: .unknown, detail: "")])
        XCTAssertEqual(rows[0].displayName, "Intel I217-LM")
        XCTAssertEqual(rows[0].technical, ["Device ID: 8086:153a"])
        XCTAssertFalse(rows[0].spokenSummary.contains("8086"))
    }

    func testRowIsOneSentenceForVoiceOver() {
        var row = CheckRow(item: "usb", name: "Intel xHCI [8086:8c31]", detail: "Works on this PC.", verdict: .partly, part: nil)
        row.technical = ["Device ID: 8086:8c31"]
        XCTAssertEqual(row.spokenSummary, "USB, Intel xHCI, Works on this PC.. partly works.")
    }
}
