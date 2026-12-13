import XCTest
@testable import AnathemaKit

final class CoreRunnerTests: XCTestCase {
    var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("ana-runner-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDown() { try? FileManager.default.removeItem(at: dir) }

    func script(_ body: String) throws -> String {
        let url = dir.appendingPathComponent("core-\(UUID().uuidString)")
        try ("#!/bin/sh\n" + body + "\n").write(to: url, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
        return url.path
    }

    func collect(_ run: CoreRun) async -> (events: [CoreEvent], exit: ExitInfo?) {
        var events: [CoreEvent] = [], exit: ExitInfo?
        for await o in run.outputs {
            switch o {
            case .event(let e): events.append(e)
            case .exited(let i): exit = i
            }
        }
        return (events, exit)
    }

    func testStreamsEventsDropsJunkAndReportsExit() async throws {
        let core = try script(#"""
        echo '{"event":"step","id":"a","title":"A"}'
        echo 'not json'
        echo '{"event":"mystery"}'
        echo '{"event":"done"}'
        echo 'warning on stderr' >&2
        exit 3
        """#)
        let (events, exit) = await collect(CoreRunner.spawnDirect(executable: core, arguments: [], stdinText: nil))
        XCTAssertEqual(events, [.step(id: "a", title: "A"), .done])
        XCTAssertEqual(exit?.code, 3)
        XCTAssertTrue(exit?.stderrTail.contains("warning on stderr") == true)
    }

    func testPasswordGoesToStdinThenClosed() async throws {
        let out = dir.appendingPathComponent("stdin.txt").path
        let core = try script("cat > '\(out)'; echo '{\"event\":\"done\"}'")
        let (events, exit) = await collect(CoreRunner.spawnDirect(executable: core, arguments: ["--password-stdin"], stdinText: "s3cret pw"))
        XCTAssertEqual(exit?.code, 0)
        XCTAssertEqual(events, [.done], "cat only ends if stdin was closed")
        XCTAssertEqual(try String(contentsOfFile: out, encoding: .utf8), "s3cret pw\n")
    }

    func testArgumentsArePassedUnchanged() async throws {
        let out = dir.appendingPathComponent("args.txt").path
        let core = try script("for a in \"$@\"; do printf '%s\\n' \"$a\" >> '\(out)'; done")
        _ = await collect(CoreRunner.spawnDirect(executable: core, arguments: ["x y", "it's"], stdinText: nil))
        XCTAssertEqual(try String(contentsOfFile: out, encoding: .utf8), "x y\nit's\n")
    }

    func testCancelKillsTheProcessGroup() async throws {
        let pidFile = dir.appendingPathComponent("child.pid").path
        let core = try script("sleep 60 &\necho $! > '\(pidFile)'\necho '{\"event\":\"log\",\"level\":\"info\",\"text\":\"up\"}'\nwait")
        let run = CoreRunner.spawnDirect(executable: core, arguments: [], stdinText: nil)
        var exit: ExitInfo?
        for await o in run.outputs {
            if case .event = o { run.cancel() }
            if case .exited(let i) = o { exit = i }
        }
        XCTAssertEqual(exit?.cancelled, true)
        let child = pid_t(try String(contentsOfFile: pidFile, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines))!
        var alive = true
        for _ in 0..<40 where alive {
            alive = kill(child, 0) == 0
            if alive { try await Task.sleep(nanoseconds: 100_000_000) }
        }
        XCTAssertFalse(alive, "the child of the core must die with it")
    }

    func testMissingExecutable() async {
        let (_, exit) = await collect(CoreRunner.spawnDirect(executable: "/nonexistent/core", arguments: [], stdinText: nil))
        XCTAssertEqual(exit?.code, 127)
    }
}
