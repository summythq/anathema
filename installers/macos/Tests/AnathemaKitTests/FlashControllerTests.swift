import CryptoKit
import XCTest
@testable import AnathemaKit

/// A runner that plays back canned events, for the cases the real helper cannot produce.
private final class ScriptedRunner: FlashRunning, @unchecked Sendable {
    var disksCalls: [[Drive]]
    var writes = 0
    /// while set, a list of the drives does not end: `letGo` ends it
    var holdDisks = false
    private var held: [() -> Void] = []
    func letGo() { held.forEach { $0() }; held = [] }
    init(disks: [[Drive]]) { disksCalls = disks }

    private func play(_ events: [FlashEvent], code: Int32 = 0, hold: Bool = false) -> FlashRun {
        let (stream, c) = AsyncStream.makeStream(of: FlashOutput.self)
        events.forEach { c.yield(.event($0)) }
        let end = { @Sendable in _ = c.yield(.exited(ExitInfo(code: code))); c.finish() }
        if hold { held.append(end) } else { end() }
        return FlashRun(outputs: stream, canCancel: true, cancel: {})
    }

    func run(_ arguments: [String]) -> FlashRun {
        switch arguments.first {
        case "fetch": return play([.fetched(path: "/img", sha256: "ab", version: "0.0.1")])
        case "disks":
            let drives = disksCalls.count > 1 ? disksCalls.removeFirst() : (disksCalls.first ?? [])
            return play(drives.map { .disk($0) } + [.done], hold: holdDisks)
        default: return play([])
        }
    }

    func runElevated(_ arguments: [String]) -> FlashRun {
        writes += 1
        return play([.step(id: "write", title: "w"), .next(steps: ["one"]), .done])
    }
}

@MainActor
final class FlashControllerScriptedTests: XCTestCase {
    let stick = Drive(id: "disk4", model: "Stick", size: 16_000_000_000, serial: "SN0C41", identity: "aa", confirm: "Stick 0C41")

    func testDriveWithOkFalseIsNeverShown() async {
        let bad = Drive(id: "disk0", model: "Internal SSD", size: 500_000_000_000, ok: false, why: "inside")
        let runner = ScriptedRunner(disks: [[bad, stick]])
        let c = FlashController(runner: runner, cacheDirectory: "/tmp/x")
        await c.begin()
        XCTAssertEqual(c.stage, .drives)
        await c.refreshDrives()
        XCTAssertEqual(c.drives, [stick])
        c.select(bad)
        XCTAssertEqual(c.stage, .drives, "a drive that is not ok cannot be selected")
    }

    func testDriveThatChangedBetweenListingAndConfirmingIsRefused() async {
        var changed = stick; changed.size = 8_000_000_000
        let runner = ScriptedRunner(disks: [[stick], [changed]])
        let c = FlashController(runner: runner, cacheDirectory: "/tmp/x")
        await c.begin()
        await c.refreshDrives()
        c.select(stick)
        c.typedName = "Stick 0C41"
        XCTAssertTrue(c.canErase)
        await c.erase()
        XCTAssertEqual(runner.writes, 0, "nothing may be written")
        XCTAssertEqual(c.stage, .drives)
        XCTAssertEqual(c.notice, Texts.driveChanged)
        XCTAssertNil(c.selected)
    }

    /// A double click on "Erase and write" while the drives are listed again: one writer, and no way to press twice.
    func testPressingEraseTwiceWritesOnce() async {
        let runner = ScriptedRunner(disks: [[stick]])
        let c = FlashController(runner: runner, cacheDirectory: "/tmp/x")
        await c.begin(); await c.refreshDrives()
        c.select(stick); c.typedName = "Stick 0C41"
        runner.holdDisks = true
        let first = Task { await c.erase() }
        while !c.checking { await Task.yield() }
        XCTAssertFalse(c.canErase)
        await c.erase()
        XCTAssertEqual(runner.writes, 0)
        runner.letGo()
        await first.value
        XCTAssertEqual(runner.writes, 1)
        XCTAssertEqual(c.stage, .done)
    }

    func testGoingBackWhileTheDrivesAreListedAgainWritesNothing() async {
        let runner = ScriptedRunner(disks: [[stick]])
        let c = FlashController(runner: runner, cacheDirectory: "/tmp/x")
        await c.begin(); await c.refreshDrives()
        c.select(stick); c.typedName = "Stick 0C41"
        runner.holdDisks = true
        let first = Task { await c.erase() }
        while !c.checking { await Task.yield() }
        c.backToDrives()
        runner.letGo()
        await first.value
        XCTAssertEqual(runner.writes, 0)
        XCTAssertEqual(c.stage, .drives)
        XCTAssertFalse(c.checking)
    }

    func testDriveThatIsGoneIsRefused() async {
        let runner = ScriptedRunner(disks: [[stick], []])
        let c = FlashController(runner: runner, cacheDirectory: "/tmp/x")
        await c.begin(); await c.refreshDrives()
        c.select(stick); c.typedName = "Stick 0C41"
        await c.erase()
        XCTAssertEqual(runner.writes, 0)
        XCTAssertEqual(c.stage, .drives)
    }

    func testEraseNeedsTheExactName() async {
        let runner = ScriptedRunner(disks: [[stick]])
        let c = FlashController(runner: runner, cacheDirectory: "/tmp/x")
        await c.begin(); await c.refreshDrives()
        c.select(stick)
        c.typedName = "stick 0c41"
        XCTAssertFalse(c.canErase)
        await c.erase()
        XCTAssertEqual(runner.writes, 0)
        c.typedName = "Stick 0C41"
        await c.erase()
        XCTAssertEqual(runner.writes, 1)
        XCTAssertEqual(c.stage, .done)
        XCTAssertEqual(c.nextSteps, ["one"])
    }
}

/// The real `anathema-flash` (a debug build, so it has the test hooks) against a fake drive that is a plain file.
@MainActor
final class FlashControllerRealHelperTests: XCTestCase {
    static func helperPath() -> String? {
        if let p = ProcessInfo.processInfo.environment["ANATHEMA_FLASH"], !p.isEmpty { return p }
        // .../installers/macos/Tests/AnathemaKitTests/File.swift -> repository root
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { url.deleteLastPathComponent() }
        let p = url.appendingPathComponent("target/debug/anathema-flash").path
        return FileManager.default.isExecutableFile(atPath: p) ? p : nil
    }

    struct Release { var dir: String; var key: String; var rawSha: String; var rawBytes: Int; var fileSha: String }

    func makeRelease(helper: String, in tmp: String) throws -> Release {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: helper)
        p.arguments = ["test-release", "--out", tmp + "/rel", "--version", "0.0.1", "--mb", "8"]
        let pipe = Pipe()
        p.standardOutput = pipe
        try p.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        let o = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        return Release(dir: try XCTUnwrap(o["dir"] as? String), key: try XCTUnwrap(o["test_key"] as? String),
                       rawSha: try XCTUnwrap(o["raw_sha256"] as? String), rawBytes: try XCTUnwrap(o["raw_bytes"] as? Int),
                       fileSha: try XCTUnwrap(o["file_sha256"] as? String))
    }

    func testFetchDisksWriteThroughTheController() async throws {
        guard let helper = Self.helperPath() else {
            throw XCTSkip("anathema-flash not found: build it (cargo build -p anathema-flash) or set ANATHEMA_FLASH")
        }
        let tmp = NSTemporaryDirectory() + "flash-test-\(UUID().uuidString)"
        try FileManager.default.createDirectory(atPath: tmp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(atPath: tmp) }
        let release = try makeRelease(helper: helper, in: tmp)
        let fake = tmp + "/drive.img"
        FileManager.default.createFile(atPath: fake, contents: nil)

        var env = ProcessInfo.processInfo.environment
        env["ANATHEMA_FLASH_TEST_KEY"] = release.key
        env["ANATHEMA_FLASH_FAKE_DISK"] = fake
        env["ANATHEMA_FLASH_BASE"] = release.dir
        env["ANATHEMA_FLASH_VERSION"] = "0.0.1"
        let flasher = Flasher(executable: helper, environment: env)
        let c = FlashController(runner: flasher, cacheDirectory: tmp + "/cache")

        await c.begin()
        XCTAssertNil(c.failure?.details)
        XCTAssertEqual(c.stage, .drives)
        // the fetched digest is the one of the downloaded (compressed) file
        XCTAssertEqual(c.image?.sha256, release.fileSha)
        XCTAssertFalse(c.fetchActivity.steps.isEmpty)

        await c.refreshDrives()
        let drive = try XCTUnwrap(c.drives.first)
        XCTAssertEqual(drive.id, "testfile")
        c.select(drive)
        XCTAssertFalse(c.canErase)
        c.typedName = drive.confirm
        XCTAssertTrue(c.canErase)
        await c.erase()
        XCTAssertNil(c.failure?.details)
        XCTAssertEqual(c.stage, .done)
        XCTAssertFalse(c.nextSteps.isEmpty)

        let written = try Data(contentsOf: URL(fileURLWithPath: fake))
        XCTAssertEqual(written.count, release.rawBytes)
        XCTAssertEqual(SHA256.hash(data: written).map { String(format: "%02x", $0) }.joined(), release.rawSha)
    }

    func testAutorunWritesTheFileAndSucceeds() async throws {
        guard let helper = Self.helperPath() else { throw XCTSkip("anathema-flash not found") }
        let tmp = NSTemporaryDirectory() + "flash-test-\(UUID().uuidString)"
        try FileManager.default.createDirectory(atPath: tmp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(atPath: tmp) }
        let release = try makeRelease(helper: helper, in: tmp)
        let fake = tmp + "/drive.img"
        FileManager.default.createFile(atPath: fake, contents: nil)
        var env = ProcessInfo.processInfo.environment
        env["ANATHEMA_FLASH_TEST_KEY"] = release.key
        env["ANATHEMA_FLASH_FAKE_DISK"] = fake
        env["ANATHEMA_FLASH_BASE"] = release.dir
        env["ANATHEMA_FLASH_VERSION"] = "0.0.1"
        let c = FlashController(runner: Flasher(executable: helper, environment: env), cacheDirectory: tmp + "/cache")
        var lines: [String] = []
        let code = await c.autorun { lines.append($0) }
        XCTAssertEqual(code, 0, lines.joined(separator: "\n"))
        XCTAssertTrue(lines.contains { $0.hasPrefix("1. ") })
        let written = try Data(contentsOf: URL(fileURLWithPath: fake))
        XCTAssertEqual(SHA256.hash(data: written).map { String(format: "%02x", $0) }.joined(), release.rawSha)
    }

    func testAutorunFailsWithoutAnInstaller() async throws {
        guard let helper = Self.helperPath() else { throw XCTSkip("anathema-flash not found") }
        let tmp = NSTemporaryDirectory() + "flash-test-\(UUID().uuidString)"
        try FileManager.default.createDirectory(atPath: tmp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(atPath: tmp) }
        var env = ProcessInfo.processInfo.environment
        env["ANATHEMA_FLASH_BASE"] = tmp + "/nothing-here"
        env["ANATHEMA_FLASH_VERSION"] = "0.0.1"
        env["ANATHEMA_FLASH_FAKE_DISK"] = tmp + "/d"
        let c = FlashController(runner: Flasher(executable: helper, environment: env), cacheDirectory: tmp + "/cache")
        let code = await c.autorun { _ in }
        XCTAssertEqual(code, 1)
    }
}

final class FlasherLocateTests: XCTestCase {
    func testFindsNextToTheExecutableThenHelpersThenEnv() throws {
        let fm = FileManager.default
        let root = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("loc-\(UUID().uuidString)")
        let macos = root.appendingPathComponent("Contents/MacOS"), helpers = root.appendingPathComponent("Contents/Helpers")
        try fm.createDirectory(at: macos, withIntermediateDirectories: true)
        try fm.createDirectory(at: helpers, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        func touch(_ u: URL) { fm.createFile(atPath: u.path, contents: Data("#!/bin/sh\n".utf8), attributes: [.posixPermissions: 0o755]) }

        XCTAssertNil(Flasher.locate(executableDirectory: macos, environment: [:]))
        let env = root.appendingPathComponent("envflash"); touch(env)
        XCTAssertEqual(Flasher.locate(executableDirectory: macos, environment: ["ANATHEMA_FLASH": env.path]), env.path)
        touch(helpers.appendingPathComponent("anathema-flash"))
        XCTAssertEqual(Flasher.locate(executableDirectory: macos, environment: ["ANATHEMA_FLASH": env.path]),
                       helpers.appendingPathComponent("anathema-flash").path)
        touch(macos.appendingPathComponent("anathema-flash"))
        XCTAssertEqual(Flasher.locate(executableDirectory: macos, environment: [:]), macos.appendingPathComponent("anathema-flash").path)
    }
}
