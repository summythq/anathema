import XCTest
import AnathemaKit
@testable import AnathemaCompanion

@MainActor
final class IdentityTests: XCTestCase {
    static let whole = IdentitySnapshots.sample
    static let lines = """
      Type:         Example1,1
      Serial:       EXAMPLE00001
      Board Serial: EXAMPLEBOARD00001
      SmUUID:       00112233-4455-6677-8899-AABBCCDDEEFF
      Apple ROM:    0A0B0C0D0E0F
    """
    static let keys = """
    <key>MLB</key><string>EXAMPLEBOARD00001</string>
    <key>ROM</key><data>CgsMDQ4P</data>
    <key>SystemProductName</key><string>Example1,1</string>
    <key>SystemSerialNumber</key><string>EXAMPLE00001</string>
    <key>SystemUUID</key><string>00112233-4455-6677-8899-aabbccddeeff</string>
    """

    func testPlainLinesAreSortedIntoTheFields() {
        XCTAssertEqual(MacIdentity.parse(Self.lines), Self.whole)
        XCTAssertEqual(MacIdentity.parse(Self.lines.replacingOccurrences(of: "\n", with: "\r\n")), Self.whole)
        XCTAssertTrue(Self.whole.isComplete)
        XCTAssertNil(Self.whole.problem)
    }

    func testPlatformInfoAsPlistTextWholeOrInPieces() {
        let section = "<key>PlatformInfo</key><dict><key>Automatic</key><true/><key>Generic</key><dict>\(Self.keys)</dict></dict>"
        let file = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>Kernel</key><dict/>\(section)</dict></plist>"
        for text in [file, section, "<dict>\(section)</dict>", "<dict>\(Self.keys)</dict>", Self.keys] {
            XCTAssertEqual(MacIdentity.parse(text), Self.whole, text)
        }
    }

    func testWhatTheLineForTerminalShows() {
        let shown = """
        Hardware:

            Hardware Overview:

              Model Name: Example
              Model Identifier: Example1,1
              Processor Name: Something
              Serial Number (system): EXAMPLE00001
              Hardware UUID: 00112233-4455-6677-8899-AABBCCDDEEFF

        4D1EDE05-38C7-4A6A-9CC6-4BCCA8B38C14:MLB\tEXAMPLEBOARD00001
        4D1EDE05-38C7-4A6A-9CC6-4BCCA8B38C14:ROM\t%0a%0b%0c%0d%0e%0f
        """
        XCTAssertEqual(MacIdentity.parse(shown), Self.whole)
        // bytes that are letters come as they are
        XCTAssertEqual(MacIdentity.tidy("%0aAB%0d%0e%0f", .rom), "0A41420D0E0F")
    }

    func testAHalfBlockSaysWhatIsMissing() {
        let m = IdentityModel(store: MockIdentityStore())
        m.enter()
        m.paste("Type: Example1,1\nSerial: EXAMPLE00001\nSmUUID: 00112233-4455-6677-8899-AABBCCDDEEFF")
        XCTAssertEqual(m.problem, "The board serial number and ROM are missing.")
        m.understood = true
        XCTAssertFalse(m.canUse)
        m.paste("hello")
        XCTAssertEqual(m.problem, MacIdentity.nothingFound)
        XCTAssertEqual(m.draft.serial, "EXAMPLE00001", "a wrong paste takes nothing away")
        m.paste("<key>broken")
        XCTAssertEqual(m.problem, MacIdentity.nothingFound)
        m.paste(nil)
        XCTAssertEqual(m.problem, MacIdentity.nothingFound)
        m.draft = Self.whole; m.draft.uuid = "0011"; m.edited()
        XCTAssertEqual(m.problem, "The hardware UUID doesn't look complete. Copy it again.")
    }

    func testOffUntilTheTickAndOnlyFromTheNextStart() async {
        let m = IdentityModel(store: MockIdentityStore())
        m.refresh(); XCTAssertEqual(m.state, .off)
        m.enter(); m.paste(Self.lines)
        XCTAssertFalse(m.canUse)
        await m.use(helper: MockHelper()); XCTAssertEqual(m.state, .entering)
        m.understood = true
        await m.use(helper: MockHelper())
        XCTAssertEqual(m.state, .restartToUse)
        XCTAssertTrue(m.draft.isEmpty, "the app forgets the values")
        await m.remove(helper: MockHelper())
        XCTAssertEqual(m.state, .off, "it was never used, so nothing needs a restart")
    }

    func testStates() {
        func r(_ on: Bool?, _ s: String) -> IdentityResult { IdentityResult(request: "a", ok: true, on: on, session: s) }
        func s(_ res: IdentityResult?, _ st: StartedWith) -> IdentityModel.State { IdentityModel.state(result: res, started: st, session: "now") }
        XCTAssertEqual(s(nil, .off), .off)
        XCTAssertEqual(s(r(true, "now"), .off), .restartToUse)
        XCTAssertEqual(s(r(true, "now"), .on), .restartToUse)
        XCTAssertEqual(s(r(true, "before"), .on), .active)
        XCTAssertEqual(s(r(false, "now"), .on), .restartToRemove)
        XCTAssertEqual(s(r(false, "before"), .off), .off)
        XCTAssertEqual(s(r(true, "before"), .damaged), .damaged)
        XCTAssertEqual(s(r(true, "before"), .off), .damaged, "saved, but this start didn't use it")
        XCTAssertEqual(s(nil, .damaged), .damaged)
    }

    func testARefusalAndSilenceSayWhatToDo() async {
        struct Refusing: IdentityStore {
            var answers = true
            func result() -> IdentityResult? { answers ? IdentityResult(request: "x", ok: false, on: false, session: "") : nil }
            func startedWith() -> StartedWith { .off }
            func session() -> String { "now" }
            func send(_: MacIdentity?) throws -> String { "x" }
        }
        for answers in [true, false] {
            let m = IdentityModel(store: Refusing(answers: answers)); m.wait = { _ in }
            m.enter(); m.draft = Self.whole; m.understood = true
            await m.use(helper: MockHelper())
            XCTAssertEqual(m.state, .entering)
            XCTAssertNotNil(m.failure)
            XCTAssertEqual(m.draft, Self.whole, "kept, to try again")
        }
    }

    /// The request is the one place the values are written to on the normal disk, until the helper takes it.
    func testTheRequestIsForThisAccountAndTheHelperAlone() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("identity-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let paths = HelperPaths(requests: dir.appendingPathComponent("requests"), status: dir.appendingPathComponent("status.json"),
                                installJSON: dir.appendingPathComponent("i"), preinstalledDaemon: dir.appendingPathComponent("d"))
        let name = try RealIdentityStore(paths: paths).send(Self.whole)
        let file = paths.requests.appendingPathComponent(name)
        XCTAssertEqual(try FileManager.default.attributesOfItem(atPath: file.path)[.posixPermissions] as? Int, 0o600)
        let v = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
        XCTAssertEqual(v["action"] as? String, "set-identity")
        XCTAssertEqual(v["identity"] as? [String: String], ["model": "Example1,1", "serial": "EXAMPLE00001", "board_serial": "EXAMPLEBOARD00001",
                                                            "uuid": "00112233-4455-6677-8899-AABBCCDDEEFF", "rom": "0A0B0C0D0E0F"])
        let clear = try RealIdentityStore(paths: paths).send(nil)
        XCTAssertEqual(try String(contentsOf: paths.requests.appendingPathComponent(clear), encoding: .utf8), #"{"action":"clear-identity"}"#)
    }

    /// Every way the values can be written down here, through the cleaner every report and log goes through.
    func testNoValueReachesAReport() {
        let i = Self.whole
        let text = """
        model=\(i.model)
        serial=\(i.serial)
        board-serial=\(i.boardSerial)
        uuid=\(i.uuid)
        rom=\(i.rom)
        {"action":"set-identity","identity":{"board_serial":"\(i.boardSerial)","rom":"\(i.rom)","serial":"\(i.serial)","uuid":"\(i.uuid)"}}
        \(Self.lines)
        4D1EDE05-38C7-4A6A-9CC6-4BCCA8B38C14:MLB\t\(i.boardSerial)
        4D1EDE05-38C7-4A6A-9CC6-4BCCA8B38C14:ROM\t%0a%0b%0c%0d%0e%0f
        "anathema-mlb" = <"\(i.boardSerial)">
        """
        let clean = Scrubber().clean(text)
        for v in [i.serial, i.boardSerial, i.uuid, i.rom, "%0a%0b"] { XCTAssertFalse(clean.contains(v), "\(v) in:\n\(clean)") }
    }
}
