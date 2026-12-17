import XCTest
@testable import AnathemaKit

final class ElevationTests: XCTestCase {
    static let nasty = [
        "plain", "with space", "it's", "double \"quote\"", "back\\slash", "$HOME `date` $(id)", "a;b && c | d",
        "tab\there", "new\nline", "ünï", "'''", "\"\\\"",
    ]

    private func sh(_ command: String) throws -> String {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/bin/sh")
        p.arguments = ["-c", command]
        let out = Pipe()
        p.standardOutput = out
        try p.run()
        let data = out.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        return String(decoding: data, as: UTF8.self)
    }

    func testShellQuoteRoundTrips() throws {
        for s in Self.nasty {
            XCTAssertEqual(try sh("printf %s \(Elevation.shellQuote(s))"), s, s)
        }
    }

    func testFullChainThroughOsascriptWithoutAdmin() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("ana quote's \"dir\" \(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let core = dir.appendingPathComponent("fake core")
        // Prints its arguments one per line to stdout, as the events file gets them.
        try "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done\nexit 7\n".write(to: core, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: core.path)

        let args = ["write-stick", "--disk", "disk4", "--out", dir.path + "/out dir's", "it's \"x\" \\ $y"]
        let output = dir.appendingPathComponent("root's out")
        let cmd = Elevation.shellCommand(core: core.path, arguments: args, outputDirectory: output.path, cleanupDelay: 3)

        let started = Date()
        XCTAssertEqual(try osascript(cmd), 0)
        XCTAssertLessThan(Date().timeIntervalSince(started), 3, "osascript does not wait for the cleanup")

        let got = try String(contentsOf: output.appendingPathComponent("events.jsonl"), encoding: .utf8)
        XCTAssertEqual(got, args.joined(separator: "\n") + "\n")
        XCTAssertEqual(try String(contentsOf: output.appendingPathComponent("exit"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines), "7")
        let mode = try FileManager.default.attributesOfItem(atPath: output.path)[.posixPermissions] as? Int
        XCTAssertEqual(mode, 0o755)
        for _ in 0..<100 where FileManager.default.fileExists(atPath: output.path) { Thread.sleep(forTimeInterval: 0.1) }
        XCTAssertFalse(FileManager.default.fileExists(atPath: output.path), "the folder is cleaned up")
    }

    func testAnExistingOutputFolderOrLinkStopsBeforeTheCoreRuns() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("ana-exists-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let ran = dir.appendingPathComponent("ran")
        let target = dir.appendingPathComponent("target")
        try FileManager.default.createDirectory(at: target, withIntermediateDirectories: true)
        let link = dir.appendingPathComponent("link")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: target)
        for output in [target, link] {
            let cmd = Elevation.shellCommand(core: "/usr/bin/touch", arguments: [ran.path], outputDirectory: output.path, cleanupDelay: 0)
            XCTAssertNotEqual(try osascript(cmd), 0)
            XCTAssertFalse(FileManager.default.fileExists(atPath: ran.path))
            XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: target.path), [])
        }
    }

    private func osascript(_ command: String) throws -> Int32 {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
        p.arguments = Elevation.osascriptArguments(shellCommand: command, administrator: false)
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        try p.run()
        p.waitUntilExit()
        return p.terminationStatus
    }

    func testAdminScriptShape() {
        let a = Elevation.osascriptArguments(shellCommand: "echo \"hi\"")
        XCTAssertEqual(a[0], "-e")
        XCTAssertEqual(a[1], #"do shell script "echo \"hi\"" with prompt "Anathema needs to write the installer to your USB drive." with administrator privileges"#)
        XCTAssertFalse(Elevation.osascriptArguments(shellCommand: "x", administrator: false)[1].contains("administrator"))
    }

    func testAppleScriptLiteralEscapes() {
        XCTAssertEqual(Elevation.appleScriptLiteral("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"")
    }

    func testDebugCoreNeverElevates() {
        let loc = CoreLocator.locate(environment: ["ANATHEMA_CORE": "/tmp/mock"], resources: nil, debug: true)
        XCTAssertEqual(loc?.url.path, "/tmp/mock")
        XCTAssertEqual(loc?.mayElevate, false)
        XCTAssertNil(CoreLocator.locate(environment: ["ANATHEMA_CORE": "/tmp/mock"], resources: nil, debug: false), "release ignores the variable")
    }
}
