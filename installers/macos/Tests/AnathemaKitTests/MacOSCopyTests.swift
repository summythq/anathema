import XCTest
@testable import AnathemaKit

private let gb = 1_000_000_000

/// A helper that knows the macOS copy. It records every command.
private final class CopyRunner: FlashRunning, @unchecked Sendable {
    var calls: [[String]] = []
    var info: [FlashEvent] = [.macos(available: true, build: "26C62", download: 6 * gb, drive: 15 * gb)]
    var infoCode: Int32 = 0
    var drives: [Drive] = []
    /// The fetch of the copy: what it sends and how it ends. `hang` keeps it running until it is cancelled.
    var copy: [FlashEvent] = [.fetched(path: "/img", sha256: "ab", version: "1"), .step(id: "macos", title: "m"),
                              .progress(done: 1, total: 2, unit: "bytes"), .macosFetched(path: "/pack", bytes: 2), .done]
    var copyCode: Int32 = 0
    var hang = false
    var write: [FlashEvent] = [.next(steps: ["one"]), .done]
    var writeCode: Int32 = 0

    private func play(_ events: [FlashEvent], code: Int32 = 0, hang: Bool = false) -> FlashRun {
        let (stream, c) = AsyncStream.makeStream(of: FlashOutput.self)
        events.forEach { c.yield(.event($0)) }
        if !hang { c.yield(.exited(ExitInfo(code: code))); c.finish() }
        return FlashRun(outputs: stream, canCancel: true) {
            c.yield(.exited(ExitInfo(code: 15, cancelled: true)))
            c.finish()
        }
    }

    func run(_ arguments: [String]) -> FlashRun {
        calls.append(arguments)
        switch arguments.first {
        case "macos-info": return play(info, code: infoCode)
        case "disks": return play(drives.map { .disk($0) } + [.done])
        default:
            if arguments.contains("--macos") { return play(copy, code: copyCode, hang: hang) }
            return play([.fetched(path: "/img", sha256: "ab", version: "1")])
        }
    }

    func runElevated(_ arguments: [String]) -> FlashRun {
        calls.append(arguments)
        return play(write, code: writeCode)
    }
}

@MainActor
final class MacOSCopyTests: XCTestCase {
    let big = Drive(id: "disk4", model: "Big", size: 16 * gb, serial: "SN0C41", identity: "aa", confirm: "Big 0C41")
    let small = Drive(id: "disk5", model: "Small", size: 8 * gb, serial: "SN1A2B", identity: "bb", confirm: "Small 1A2B")
    private var runner = CopyRunner()

    private func atDrives() async -> FlashController {
        runner.drives = [big, small]
        let c = FlashController(runner: runner, cacheDirectory: "/c")
        await c.begin()
        await c.refreshDrives()
        return c
    }

    private func erase(_ c: FlashController) async {
        c.typedName = "Big 0C41"
        await c.erase()
    }

    func testUntickedPassesTodaysArguments() async {
        let c = await atDrives()
        XCTAssertFalse(c.wantsMacOS, "off by default")
        XCTAssertNotNil(c.macOS)
        await c.choose(big)
        await erase(c)
        XCTAssertEqual(c.stage, .done)
        XCTAssertEqual(runner.calls.filter { $0[0] == "fetch" }, [["fetch", "--json", "--cache", "/c"]])
        XCTAssertEqual(runner.calls.last, Elevation.writeArguments(image: "/img", sha256: "ab", drive: big))
        XCTAssertFalse(runner.calls.joined().contains("--macos"))
    }

    func testTickedFetchesTheCopyThenWritesIt() async {
        let c = await atDrives()
        c.setWantsMacOS(true)
        XCTAssertFalse(runner.calls.joined().contains("--macos"), "ticking alone downloads nothing")
        await c.choose(big)
        XCTAssertEqual(c.stage, .confirm)
        XCTAssertEqual(runner.calls.last, ["fetch", "--json", "--cache", "/c", "--macos"])
        await erase(c)
        XCTAssertEqual(c.stage, .done)
        XCTAssertEqual(runner.calls.last?.suffix(2), ["--macos", "/pack"])
    }

    func testUntickingAgainLeavesTheCopyOut() async {
        let c = await atDrives()
        c.setWantsMacOS(true)
        await c.choose(big)
        c.backToDrives()
        c.setWantsMacOS(false)
        await c.choose(big)
        await erase(c)
        XCTAssertEqual(runner.calls.last, Elevation.writeArguments(image: "/img", sha256: "ab", drive: big))
    }

    func testNotAvailable() async {
        runner.info = [.macos(available: false, build: "", download: 0, drive: 0)]
        let c = await atDrives()
        XCTAssertNil(c.macOS)
        c.setWantsMacOS(true)
        XCTAssertFalse(c.wantsMacOS)
    }

    func testOlderHelper() async {
        runner.info = []
        runner.infoCode = 2
        let c = await atDrives()
        XCTAssertNil(c.macOS)
        XCTAssertNil(c.failure)
        XCTAssertEqual(c.drives.count, 2)
    }

    func testSmallDriveIsUnusableOnlyWhileTicked() async {
        let c = await atDrives()
        XCTAssertFalse(c.tooSmall(small))
        c.setWantsMacOS(true)
        XCTAssertTrue(c.tooSmall(small))
        XCTAssertFalse(c.tooSmall(big))
        await c.choose(small)
        XCTAssertEqual(c.stage, .drives)
        XCTAssertNil(c.copyingFor)
        XCTAssertFalse(runner.calls.joined().contains("--macos"))
        c.setWantsMacOS(false)
        await c.choose(small)
        XCTAssertEqual(c.stage, .confirm)
    }

    func testProgressOrder() async {
        runner.write = [("write", 0), ("readback", 0), ("write-macos", 0), ("readback-macos", 0), ("table", 0)]
            .map { .step(id: $0.0, title: "x") } + [.done]
        let c = await atDrives()
        c.setWantsMacOS(true)
        await c.choose(big)
        XCTAssertEqual(c.copyActivity.steps.map(\.title), ["Downloading macOS\u{2026}"])
        await erase(c)
        XCTAssertEqual(c.writeActivity.steps.map(\.title), [
            "Writing the USB drive\u{2026}", "Reading the USB drive back\u{2026}", "Copying macOS to the drive\u{2026}",
            "Checking the copy\u{2026}", "Finishing the drive\u{2026}",
        ])
        XCTAssertTrue(c.writeActivity.steps.allSatisfy(\.done))
    }

    func testCancelThenRetryOfTheDownload() async {
        runner.hang = true
        runner.copy = [.step(id: "macos", title: "m")]
        let c = await atDrives()
        c.setWantsMacOS(true)
        let first = Task { await c.choose(big) }
        while c.copyingFor == nil { await Task.yield() }
        c.cancelCopy()
        await first.value
        XCTAssertEqual(c.stage, .drives)
        XCTAssertNil(c.copyingFor)
        XCTAssertNil(c.copyFailure)
        XCTAssertTrue(c.wantsMacOS)

        runner.hang = false
        runner.copy = [.step(id: "macos", title: "m"), .error(code: "macos-fetch", text: "No connection.", hint: "Try again.")]
        runner.copyCode = 1
        await c.choose(big)
        XCTAssertEqual(c.copyFailure?.message, "No connection.")
        XCTAssertEqual(c.copyFailure?.todo, "Try again.")

        runner.copy = [.macosFetched(path: "/pack", bytes: 2), .done]
        runner.copyCode = 0
        await c.fetchCopy(for: big)
        XCTAssertNil(c.copyFailure)
        XCTAssertEqual(c.stage, .confirm)
        XCTAssertEqual(runner.calls.filter { $0.contains("--macos") }.count, 3)
    }

    func testCopyFailureShowsTheHelpersWordsThenRetries() async {
        runner.write = [.step(id: "write-macos", title: "w"),
                        .error(code: "macos", text: "The copy of macOS failed.", hint: "The drive is still a good installer.")]
        runner.writeCode = 1
        let c = await atDrives()
        c.setWantsMacOS(true)
        await c.choose(big)
        await erase(c)
        XCTAssertTrue(c.copyWriteFailed)
        XCTAssertEqual(c.failure?.message, "The copy of macOS failed.")
        XCTAssertEqual(c.failure?.todo, "The drive is still a good installer.")

        await c.performFailureAction()
        XCTAssertEqual(c.stage, .confirm)
        runner.write = [.done]
        runner.writeCode = 0
        await erase(c)
        XCTAssertEqual(c.stage, .done)
        XCTAssertFalse(c.copyWriteFailed)
        XCTAssertEqual(runner.calls.last?.suffix(2), ["--macos", "/pack"])
    }

    /// Only the code `macos` says the drive is still a good installer, whichever step it came after.
    func testOtherCodesDuringTheCopyDoNotCallTheDriveGood() async {
        for code in ["macos-table", "io", "disk-gone"] {
            runner = CopyRunner()
            runner.write = [.step(id: "table", title: "t"), .error(code: code, text: "No.", hint: "Again.")]
            runner.writeCode = 1
            let c = await atDrives()
            c.setWantsMacOS(true)
            await c.choose(big)
            await erase(c)
            XCTAssertFalse(c.copyWriteFailed, code)
            // the helper's own words, as in the other apps
            XCTAssertEqual(c.failure?.message, "No.", code)
            XCTAssertEqual(c.failure?.todo, "Again.", code)
        }
    }

    func testARefusedPackIsDownloadedAgain() async {
        runner.write = [.step(id: "verify-image", title: "v"), .error(code: "macos-pack", text: "Bad.", hint: "Again.")]
        runner.writeCode = 1
        let c = await atDrives()
        c.setWantsMacOS(true)
        await c.choose(big)
        await erase(c)
        await c.performFailureAction()
        XCTAssertEqual(c.stage, .drives)
        await c.choose(big)
        XCTAssertEqual(runner.calls.filter { $0 == ["fetch", "--json", "--cache", "/c", "--macos"] }.count, 2)
    }

    func testEventsAndSizes() {
        XCTAssertEqual(EventParser.parse(line: #"{"event":"macos","available":true,"build":"26C62","download":5,"drive":9}"#),
                       .macos(available: true, build: "26C62", download: 5, drive: 9))
        XCTAssertEqual(EventParser.parse(line: #"{"event":"macos-fetched","path":"/p","bytes":3}"#), .macosFetched(path: "/p", bytes: 3))
        XCTAssertEqual(Safety.soldSize(8_100_000_000), "16 GB")
        XCTAssertEqual(Safety.soldSize(15_500_000_000), "16 GB")
        XCTAssertEqual(Safety.soldSize(15_600_000_000), "32 GB")
        XCTAssertEqual(Safety.roundSize(6_400_000_000), "6 GB")
        XCTAssertEqual(Safety.roundSize(900_000_000), "900 MB")
    }
}
