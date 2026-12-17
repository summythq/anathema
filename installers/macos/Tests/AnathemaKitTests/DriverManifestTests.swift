import XCTest
@testable import AnathemaKit

/// Mirrors crates/anathema-update/tests/manifest.rs for drivers and the macOS build.
final class DriverManifestTests: XCTestCase {
    let sha = String(repeating: "0", count: 64)

    func drivers(_ match: String?, name: String = "Net.kext.tar", target: String = "esp:anathema/drivers/Net.kext.tar",
                 component: String = "kexts", extra: String = "") -> Data {
        let m = match.map { #","match":\#($0)"# } ?? ""
        return Data(#"{"format":1,"kind":"drivers","version":"1.0.0",\#(extra)"files":[{"name":"\#(name)","target":"\#(target)","component":"\#(component)","sha256":"\#(sha)","size":10\#(m)}]}"#.utf8)
    }

    func system(_ extra: String, file: String = "", target: String = "esp:anathema/xkc.bin") -> Data {
        Data(#"{"format":1,"version":"0.2.0",\#(extra)"files":[{"name":"xkc.bin","target":"\#(target)","component":"kexts","sha256":"\#(sha)","size":10\#(file)}]}"#.utf8)
    }

    func testADriversManifestParses() throws {
        let full = #"{"pci":[{"vendor":"10ec","device":"8125","subsystem":"1043:87d7"},{"vendor":"8086","device":"15f3"}],"acpi":["PNP0C50"],"usb":[{"vendor":"0bda","product":"8153"}],"cpu":{"vendor":"AuthenticAMD","features":["avx2"]}}"#
        let m = try ManifestRules.parse(drivers(full))
        XCTAssertEqual(m.kind, "drivers")
        let match = try XCTUnwrap(m.files[0].match)
        XCTAssertEqual(match.pci, [.init(vendor: "10ec", device: "8125", subsystem: "1043:87d7"), .init(vendor: "8086", device: "15f3")])
        XCTAssertEqual(match.acpi, ["PNP0C50"])
        XCTAssertEqual(match.usb, [.init(vendor: "0bda", product: "8153")])
        XCTAssertEqual(match.cpu, .init(vendor: "AuthenticAMD", features: ["avx2"]))
        for ok in [#"{"acpi":["PNP0C50"]}"#, #"{"cpu":{"vendor":"AuthenticAMD"}}"#, #"{"cpu":{"features":["avx2","sse4.2"]}}"#] {
            XCTAssertNoThrow(try ManifestRules.parse(drivers(ok)), ok)
        }
    }

    func testBadMatchObjectsAreRejected() {
        for bad in [
            "null", "{}", "[]", #""pci""#, #"{"sdio":["x"]}"#, #"{"pci":[{"vendor":"10ec","device":"8125"}],"extra":1}"#,
            #"{"pci":[]}"#, #"{"pci":{"vendor":"10ec","device":"8125"}}"#, #"{"pci":[{"vendor":"10ec"}]}"#,
            #"{"pci":[{"vendor":"10EC","device":"8125"}]}"#, #"{"pci":[{"vendor":"0x10ec","device":"8125"}]}"#,
            #"{"pci":[{"vendor":"10ec","device":"125"}]}"#, #"{"pci":[{"vendor":"10ec","device":"8125","subsystem":"1043"}]}"#,
            #"{"pci":[{"vendor":"10ec","device":"8125","subsystem":"1043:87D7"}]}"#,
            #"{"pci":[{"vendor":"10ec","device":"8125","class":"0200"}]}"#, #"{"pci":[["10ec","8125"]]}"#,
            #"{"acpi":[]}"#, #"{"acpi":[""]}"#, #"{"acpi":[1]}"#, #"{"acpi":["PNP 0C50"]}"#,
            #"{"usb":[{"vendor":"0bda"}]}"#, #"{"usb":[{"vendor":"0bda","device":"8153"}]}"#,
            #"{"cpu":{}}"#, #"{"cpu":{"vendor":""}}"#, #"{"cpu":{"features":[]}}"#, #"{"cpu":{"features":["AVX2"]}}"#,
            #"{"cpu":{"family":6}}"#, #"{"cpu":["AuthenticAMD"]}"#,
        ] {
            XCTAssertThrowsError(try ManifestRules.parse(drivers(bad)), bad)
        }
        XCTAssertThrowsError(try ManifestRules.parse(drivers(nil)))
    }

    func testDriverFilesHaveOneShape() {
        let m = #"{"acpi":["PNP0C50"]}"#
        for data in [
            drivers(m, name: "Net.kext", target: "esp:anathema/drivers/Net.kext"),
            drivers(m, name: ".Net.kext.tar", target: "esp:anathema/drivers/.Net.kext.tar"),
            drivers(m, name: ".kext.tar", target: "esp:anathema/drivers/.kext.tar"),
            drivers(m, target: "esp:anathema/Net.kext.tar"),
            drivers(m, target: "esp:anathema/drivers/Other.kext.tar"),
            drivers(m, component: "other"),
        ] {
            XCTAssertThrowsError(try ManifestRules.parse(data), String(decoding: data, as: UTF8.self))
        }
    }

    func testMatchBelongsToDriversOnly() {
        XCTAssertNoThrow(try ManifestRules.parse(system("")))
        XCTAssertThrowsError(try ManifestRules.parse(system("", file: #","match":{"acpi":["PNP0C50"]}"#)))
        XCTAssertThrowsError(try ManifestRules.parse(system("", target: "esp:anathema/drivers/x.kext.tar")))
    }

    func testMacOSBuildIsShapeCheckedAndOnlyForSystemUpdates() throws {
        let m = try ManifestRules.parse(system(#""macos":{"version":"27.3","build":"26C62"},"#))
        XCTAssertEqual(m.macos, MacOSBuild(version: "27.3", build: "26C62"))
        XCTAssertNil(try ManifestRules.parse(system("")).macos)
        for (v, b) in [("27", "27D5105a"), ("27.3.1", "26C5056a")] {
            XCTAssertNoThrow(try ManifestRules.parse(system(#""macos":{"version":"\#(v)","build":"\#(b)"},"#)))
        }
        for bad in [
            "{}", #""26C62""#, #"{"version":"27.3"}"#, #"{"build":"26C62"}"#, #"{"version":"27.3","build":"26C62","url":"x"}"#,
            #"{"version":"","build":"26C62"}"#, #"{"version":"27.","build":"26C62"}"#, #"{"version":"27.3.1.1","build":"26C62"}"#,
            #"{"version":"v27","build":"26C62"}"#, #"{"version":"27.3","build":""}"#, #"{"version":"27.3","build":"26c62"}"#,
            #"{"version":"27.3","build":"26C"}"#, #"{"version":"27.3","build":"C62"}"#, #"{"version":"27.3","build":"26C62\n"}"#,
            #"{"version":"27.3","build":"26C62ab"}"#,
        ] {
            XCTAssertThrowsError(try ManifestRules.parse(system(#""macos":\#(bad),"#)), bad)
        }
        let mac = #""macos":{"version":"27.3","build":"26C62"},"#
        XCTAssertThrowsError(try ManifestRules.parse(drivers(#"{"acpi":["PNP0C50"]}"#, extra: mac)))
        XCTAssertThrowsError(try ManifestRules.parse(Data(#"{"format":1,"kind":"app",\#(mac)"version":"0.2.0","files":[{"name":"Anathema.app.tar","target":"app:Anathema.app","component":"app","sha256":"\#(sha)","size":10}]}"#.utf8)))
    }
}
