import XCTest
@testable import AnathemaKit

final class ElevationTests: XCTestCase {
    /// Hostile words: spaces, quotes, dollars, backticks, a semicolon, a backslash, non ASCII.
    let nasty = ["plain", "with space", "it's", "say \"hi\"", "$HOME", "`id`", "a;b", "back\\slash", "caf\u{e9} \u{2603}", "$(id)"]

    func testShellQuoteRoundTripsThroughARealShell() throws {
        let dir = NSTemporaryDirectory() + "elev-\(UUID().uuidString)"
        try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(atPath: dir) }
        let out = dir + "/out"
        let cmd = Elevation.shellCommand(executable: "/usr/bin/printf", arguments: ["[%s]\n"] + nasty,
                                         eventsFile: out, stderrFile: dir + "/err", exitFile: dir + "/exit")
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/bin/sh")
        p.arguments = ["-c", cmd]
        try p.run(); p.waitUntilExit()
        XCTAssertEqual(try String(contentsOfFile: out, encoding: .utf8), nasty.map { "[\($0)]" }.joined(separator: "\n") + "\n")
        XCTAssertEqual(try String(contentsOfFile: dir + "/exit", encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines), "0")
    }

    func testWholeChainThroughOsascriptWithoutAPrompt() throws {
        let dir = NSTemporaryDirectory() + "elev-\(UUID().uuidString)"
        try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(atPath: dir) }
        let out = dir + "/out with space"
        let cmd = Elevation.shellCommand(executable: "/usr/bin/printf", arguments: ["[%s]\n"] + nasty,
                                         eventsFile: out, stderrFile: dir + "/err", exitFile: dir + "/exit")
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
        p.arguments = Elevation.osascriptArguments(shellCommand: cmd, administrator: false)
        try p.run(); p.waitUntilExit()
        XCTAssertEqual(p.terminationStatus, 0)
        XCTAssertEqual(try String(contentsOfFile: out, encoding: .utf8), nasty.map { "[\($0)]" }.joined(separator: "\n") + "\n")
    }

    func testAppleScriptLiteralEscapes() {
        XCTAssertEqual(Elevation.appleScriptLiteral("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"")
    }

    func testAdministratorScriptHasPromptAndPrivileges() {
        let args = Elevation.osascriptArguments(shellCommand: "true")
        XCTAssertEqual(args[0], "-e")
        XCTAssertTrue(args[1].hasSuffix("with administrator privileges"))
        XCTAssertTrue(args[1].contains(Texts.authorizationPrompt))
        XCTAssertFalse(Elevation.osascriptArguments(shellCommand: "true", administrator: false)[1].contains("administrator"))
    }

    func testWriteArguments() {
        let d = Drive(id: "disk4", model: "My Stick", size: 16_000_000_000, identity: "aa", confirm: "My Stick 0C41")
        XCTAssertEqual(Elevation.writeArguments(image: "/i mg", sha256: "ab", drive: d),
                       ["write", "--json", "--image", "/i mg", "--sha256", "ab", "--disk", "disk4", "--model", "My Stick",
                        "--size", "16000000000", "--identity", "aa", "--confirm", "My Stick 0C41"])
    }
}
