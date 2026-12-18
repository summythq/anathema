import XCTest
@testable import AnathemaKit

final class CommandTests: XCTestCase {
    func testArguments() {
        XCTAssertEqual(CoreCommand.check.arguments, ["check"])
        XCTAssertEqual(CoreCommand.disks.arguments, ["disks"])
        XCTAssertEqual(CoreCommand.showLicense(cache: "C").arguments, ["fetch", "--cache", "C"])
        XCTAssertEqual(CoreCommand.fetch(cache: "C").arguments, ["fetch", "--accept-license", "--cache", "C"])
        XCTAssertEqual(CoreCommand.build(cache: "C", out: "O", user: "me", assets: nil).arguments,
                       ["build", "--cache", "C", "--out", "O", "--user", "me", "--password-stdin"])
        XCTAssertEqual(CoreCommand.build(cache: "C", out: "O", user: "me", assets: "/A").arguments.suffix(2), ["--assets", "/A"])
        XCTAssertEqual(CoreCommand.writeStick(disk: "disk4", out: "O", allowFixed: false).arguments,
                       ["write-stick", "--disk", "disk4", "--confirm", "disk4", "--out", "O"])
        XCTAssertEqual(CoreCommand.writeStick(disk: "disk1", out: "O", allowFixed: true).arguments.last, "--allow-fixed")
        XCTAssertEqual(CoreCommand.report(out: "O", zip: "Z").arguments, ["report", "--out", "O", "--zip", "Z"])
    }

    func testPasswordNeverInArguments() {
        let c = CoreCommand.build(cache: "C", out: "O", user: "me", assets: nil)
        XCTAssertTrue(c.needsPassword)
        XCTAssertFalse(CoreCommand.fetch(cache: "C").needsPassword)
        XCTAssertFalse(c.arguments.contains("--test-autologin"))
    }

    func testExpectedExit() {
        XCTAssertTrue(CoreCommand.showLicense(cache: "C").isExpected(exit: 3))
        XCTAssertFalse(CoreCommand.fetch(cache: "C").isExpected(exit: 3))
        XCTAssertTrue(CoreCommand.fetch(cache: "C").isExpected(exit: 0))
        XCTAssertFalse(CoreCommand.check.isExpected(exit: 1))
    }

    func testStandardPaths() {
        let p = AppPaths.standard
        XCTAssertTrue(p.cache.hasSuffix("/Library/Caches/Anathema"))
        XCTAssertTrue(p.out.hasSuffix("/Library/Application Support/Anathema/out"))
    }

    func testRunSummary() {
        var s = RunSummary()
        s.add(.event(.error(code: "failed", text: "boom", hint: "try again")))
        s.add(.exited(ExitInfo(code: 1, stderrTail: "x")))
        XCTAssertFalse(s.succeeded(.check))
        XCTAssertEqual(s.failure(.check)?.text, "boom")
        XCTAssertEqual(s.failure(.check)?.hint, "try again")

        var noError = RunSummary()
        noError.add(.exited(ExitInfo(code: 9, stderrTail: "tail text\n")))
        XCTAssertEqual(noError.failure(.check)?.text, "The core stopped with exit code 9.")
        XCTAssertEqual(noError.failure(.check)?.hint, "tail text")

        var lic = RunSummary()
        lic.add(.event(.error(code: "license", text: "t", hint: "h")))
        lic.add(.exited(ExitInfo(code: 3)))
        XCTAssertTrue(lic.succeeded(.showLicense(cache: "C")))
        XCTAssertNil(lic.failure(.showLicense(cache: "C")))

        var admin = RunSummary()
        admin.add(.exited(ExitInfo(code: 1, adminRefused: true)))
        XCTAssertEqual(admin.failure(.writeStick(disk: "d", out: "o", allowFixed: false))?.text, "Administrator access is needed to write the USB drive")

        var cancelled = RunSummary()
        cancelled.add(.exited(ExitInfo(code: 143, cancelled: true)))
        XCTAssertNil(cancelled.failure(.check))
        XCTAssertFalse(cancelled.succeeded(.check))
    }
}

final class ActivityTests: XCTestCase {
    func testStepsProgressAndText() {
        var a = Activity()
        a.apply(.step(id: "one", title: "One"))
        a.apply(.progress(done: 5_000_000_000, total: 10_000_000_000, unit: "bytes"))
        XCTAssertEqual(a.fraction, 0.5)
        XCTAssertEqual(a.progressText, "5 GB of 10 GB")
        a.apply(.step(id: "two", title: "Two"))
        XCTAssertNil(a.progress, "progress belongs to the latest step")
        XCTAssertEqual(a.steps.map(\.done), [true, false])
        a.apply(.progress(done: 3, total: 214, unit: "binaries"))
        XCTAssertEqual(a.progressText, "3 of 214 programs")
        a.apply(.warn(text: "w")); a.apply(.warn(text: "w"))
        XCTAssertEqual(a.warnings, ["w"])
        a.finish()
        XCTAssertTrue(a.steps.allSatisfy(\.done))
    }
}
