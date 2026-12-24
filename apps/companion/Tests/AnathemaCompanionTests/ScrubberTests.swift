import XCTest
@testable import AnathemaCompanion

/// Made-up data that holds every kind of thing that must never leave the PC.
enum Planted {
    static let identity = Scrubber(users: ["jdoe", "Jane Quimby Doe"], computers: ["Janes-Mac-Pro", "Jane's Mac Pro"],
                                   serials: ["C02ZX9ABCDEF", "S4EVNF0M812345"], networks: ["Doe Family 5G"])

    /// None of these may be found, in any case, in anything the app makes for sharing.
    static let secrets = [
        "jdoe", "Jane", "Quimby", "Janes-Mac-Pro", "C02ZX9ABCDEF", "S4EVNF0M812345", "Doe Family", "OtherNet", "Cafe Guest",
        "a4:83:e7:12:9b:0c", "A4-83-E7-12-9B-0C", "a483e7129b0c", "192.168.1.42", "10.0.0.7", "fe80::1c2a:9ff:fe33:4455",
        "2001:0db8:85a3:0000:0000:8a2e:0370:7334", "/Users/", "/home/", "Tax Returns", "Backup of Bob", "bob@example.com",
        "5f0c1e2d-1111-2222-3333-944455556666", "WD-WCC4E1234567", "1234ABCD5678", "5002538e40a1b2c3", "maryk", "Kowalski", "4f9a2c7d8e1b3a5c",
    ]

    static let lines = """
    user jdoe logged in on Janes-Mac-Pro (Jane's Mac Pro) as Jane Quimby Doe
    open /Users/jdoe/Documents/Tax Returns/2026.pdf failed
    open "/Users/maryk/Desktop/x" and /home/kowalski/.config
    path \\/Users\\/jdoe\\/Library\\/Logs
    saved ~/Documents/Tax Returns/a.txt
    mounted /Volumes/Backup of Bob
    IOPlatformSerialNumber = "C02ZX9ABCDEF"
    Serial Number: WD-WCC4E1234567
    usb 1-1: SerialNumber: 1234ABCD5678
    disk S4EVNF0M812345 is /dev/disk/by-id/wwn-0x5002538e40a1b2c3
      12.3 Installer info  wifi: joining "Doe Family 5G"
      13.0 Installer warn  wifi: "OtherNet" did not answer in time.
      14.0 Kernel    info  wlan0: connected to 'Cafe Guest'
    SSID=OtherNet
      "SSID_STR" : "OtherNet",
    en0 a4:83:e7:12:9b:0c and A4-83-E7-12-9B-0C, enxa483e7129b0c, IOMACAddress <a483e7129b0c>
    address 192.168.1.42, router 10.0.0.7.
    v6 fe80::1c2a:9ff:fe33:4455%en0 and 2001:0db8:85a3:0000:0000:8a2e:0370:7334
    mail bob@example.com
    boot-uuid=5f0c1e2d-1111-2222-3333-944455556666
    "crashReporterKey":"4f9a2c7d8e1b3a5c4f9a2c7d8e1b3a5c4f9a2c7d"
    full name: Mary Kowalski
    host kowalski-pc.local
    """
}

final class ScrubberTests: XCTestCase {
    func assertNothingPlanted(_ text: String, file: StaticString = #filePath, line: UInt = #line) {
        for s in Planted.secrets {
            XCTAssertNil(text.range(of: s, options: .caseInsensitive), "\(s) is still in the text:\n\(text)", file: file, line: line)
        }
    }

    func testNothingPlantedSurvives() {
        assertNothingPlanted(Planted.identity.clean(Planted.lines))
    }

    /// The patterns alone, for a PC whose values could not be read.
    func testPatternsWorkWithoutKnownValues() {
        let out = Scrubber().clean(Planted.lines)
        for s in ["OtherNet", "Cafe Guest", "a4:83:e7", "a483e7129b0c", "192.168.1.42", "fe80::1c2a", "/Users/", "/home/",
                  "bob@example.com", "944455556666", "WD-WCC4E1234567", "1234ABCD5678", "5002538e40a1b2c3", "Mary Kowalski", "kowalski-pc"] {
            XCTAssertNil(out.range(of: s, options: .caseInsensitive), "\(s) is still in the text:\n\(out)")
        }
    }

    func testWhatDevelopersNeedStays() {
        let text = """
        Anathema 1.2.0, macOS 27.3 (26C62), loader 1.2.0, drivers 2026.12.1
        8086:153a (subsystem 1028:05a4), class 020000
        driver: net.summyt.anathema.fb (AnathemaFB)
        2026-12-23 12:34:56.789 +0100 started
        panic: IOService::start(IOPCIDevice*) + 0x1a2, IOFB::add(AbCd::de)
        address 0xffffff8000200000 serial=3 -v anfb=1
        "symbol":"nw_network_join","imageOffset":4096
        Anathema could not read the serial console
        """
        let me = Scrubber(users: ["anathema", "al"], computers: ["mac"], serials: [], networks: [])
        XCTAssertEqual(me.clean(text), text)
    }

    func testShortNamesAreOnlyCutOutAsWholeWords() {
        let me = Scrubber(users: ["Al"])
        XCTAssertEqual(me.clean("Al failed, also al"), "[name] failed, also al")
    }

    /// The root helper cleans the logs first, with the same rules in Rust. Its tests read these lines too.
    func testTheLinesTheHelpersTestsUse() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../crates/anathema-update/tests/fixtures/private.json").standardized
        let o = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
        let known = try XCTUnwrap(o["known"] as? [String: [String]])
        let me = Scrubber(users: known["users"] ?? [], computers: known["computers"] ?? [], serials: ["S4EVNF0M812345"])
        let out = me.clean(try XCTUnwrap(o["lines"] as? String))
        for s in try XCTUnwrap(o["secrets"] as? [String]) {
            XCTAssertNil(out.range(of: s, options: .caseInsensitive), "\(s) is still in:\n\(out)")
        }
        for line in try XCTUnwrap(o["keep"] as? [String]) {
            XCTAssertEqual(Scrubber(users: ["anathema", "al"], computers: ["mac"]).clean(line), line)
        }
    }

    func testCrashFileNamesLoseTheComputerName() {
        let me = Scrubber()
        XCTAssertEqual(me.cleanName("Kernel_2026-12-09-224012_Janes-Mac-Pro.panic"), "Kernel_2026-12-09-224012.panic")
        XCTAssertEqual(me.cleanName("Finder-2026-12-10-091500.ips"), "Finder-2026-12-10-091500.ips")
    }
}

/// The values of an optional Mac identity, which its own page shows: none of them goes into a report or a log.
final class MacIdentityPrivacyTests: XCTestCase {
    private let secrets = ["C02MADEUP123", "C02123456789ABCDE", "7A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9", "a1b2c3d4e5f6", "a1:b2:c3:d4:e5:f6",
                           "a1 b2 c3", "obLD1OX2", "%a1%b2"]
    private let text = """
    "IOPlatformSerialNumber" = "C02MADEUP123"
    serial-number: C02MADEUP123
    SystemSerialNumber=C02MADEUP123
    4D1EDE05-38C7-4A6A-9CC6-4BCCA8B38C14:MLB = C02123456789ABCDE
    MLB C02123456789ABCDE
    BoardSerialNumber: C02123456789ABCDE
    board serial C02123456789ABCDE
    "IOPlatformUUID" = "7A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9"
    4D1EDE05-38C7-4A6A-9CC6-4BCCA8B38C14:ROM = <a1b2c3d4e5f6>
    ROM: a1b2c3d4e5f6
    ROM=a1:b2:c3:d4:e5:f6
    ROM <a1b2 c3d4 e5f6>
    """

    private func check(_ out: String) {
        for s in secrets { XCTAssertNil(out.range(of: s, options: .caseInsensitive), "\(s) is still in:\n\(out)") }
    }

    func testPatternsCatchThemWithoutKnownValues() {
        check(Scrubber().clean(text))
    }

    func testKnownValuesAreCutOutInEverySpelling() {
        let rom = RealHardwareProbe.spellings(Data([0xa1, 0xb2, 0xc3, 0xd4, 0xe5, 0xf6]))
        let me = Scrubber(serials: rom + ["C02MADEUP123"])
        check(me.clean("seen \(rom.joined(separator: " and ")) and c02madeup123"))
    }

    /// The identity file on the boot partition and the request that writes it, should either ever get into a log.
    func testTheIdentityFileAndRequest() {
        let out = Scrubber().clean("""
        model=iMacPro1,1
        serial=C02MADEUP123
        board-serial=C02123456789ABCDE
        uuid=7A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9
        rom=abcdefabcdef
        check=ok
        {"action":"set-identity","identity":{"serial":"C02MADEUP123","board_serial":"C02123456789ABCDE","uuid":"7A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9","rom":"abcdefabcdef"}}
        """)
        check(out)
        XCTAssertFalse(out.contains("abcdefabcdef"), out)
    }

    func testAnOptionRomIsNotAnIdentity() {
        let line = "pci 0000:01:00.0: ROM [mem 0xfc000000-0xfc07ffff pref], Boot ROM: disabled"
        XCTAssertEqual(Scrubber().clean(line), line)
    }
}
