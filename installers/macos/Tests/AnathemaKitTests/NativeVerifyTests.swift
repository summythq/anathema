import XCTest
@testable import AnathemaKit

final class NativeVerifyTests: XCTestCase {
    func temp() -> URL {
        let u = FileManager.default.temporaryDirectory.appendingPathComponent("nv-\(UUID().uuidString)")
        try! FileManager.default.createDirectory(at: u, withIntermediateDirectories: true)
        return u
    }

    func testSHA256OfFileAndData() throws {
        let d = temp(); defer { try? FileManager.default.removeItem(at: d) }
        let f = d.appendingPathComponent("x")
        try Data("abc".utf8).write(to: f)
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        XCTAssertEqual(try FileHash.sha256Hex(of: f), abc)
        XCTAssertEqual(FileHash.sha256Hex(of: Data("abc".utf8)), abc)
        // bigger than one read chunk
        let big = Data(repeating: 7, count: (1 << 20) * 2 + 5)
        try big.write(to: f)
        XCTAssertEqual(try FileHash.sha256Hex(of: f), FileHash.sha256Hex(of: big))
        XCTAssertThrowsError(try FileHash.sha256Hex(of: d.appendingPathComponent("missing")))
    }

    /// A tiny app bundle whose executable is a copy of a system tool. Signing it ad hoc is test setup only.
    func makeApp(in dir: URL, name: String = "Tiny.app") throws -> URL {
        let app = dir.appendingPathComponent(name)
        let macos = app.appendingPathComponent("Contents/MacOS")
        try FileManager.default.createDirectory(at: macos, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: URL(fileURLWithPath: "/usr/bin/true"), to: macos.appendingPathComponent("Tiny"))
        let plist = #"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>test.tiny</string><key>CFBundleExecutable</key><string>Tiny</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>"#
        try Data(plist.utf8).write(to: app.appendingPathComponent("Contents/Info.plist"))
        return app
    }

    func adHocSign(_ app: URL) throws {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/codesign")
        p.arguments = ["--force", "--sign", "-", app.path]
        p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice
        try p.run(); p.waitUntilExit()
        XCTAssertEqual(p.terminationStatus, 0)
    }

    func testUnsignedIsInvalidAndAdHocIsValidWithoutATeam() throws {
        let d = temp(); defer { try? FileManager.default.removeItem(at: d) }
        let app = try makeApp(in: d)
        XCTAssertFalse(CodeSignature.isValid(app))
        try adHocSign(app)
        XCTAssertTrue(CodeSignature.isValid(app))
        XCTAssertNil(CodeSignature.teamID(app), "ad hoc code has no Team ID")
    }

    func testTamperingBreaksTheSignature() throws {
        let d = temp(); defer { try? FileManager.default.removeItem(at: d) }
        let app = try makeApp(in: d)
        try adHocSign(app)
        XCTAssertTrue(CodeSignature.isValid(app))
        try Data("changed".utf8).write(to: app.appendingPathComponent("Contents/Resources-extra"))
        try Data("<!-- altered -->".utf8).write(to: app.appendingPathComponent("Contents/Info.plist"), options: .atomic)
        XCTAssertFalse(CodeSignature.isValid(app))
    }

    func testMissingPathIsInvalid() {
        XCTAssertFalse(CodeSignature.isValid(URL(fileURLWithPath: "/nope/Nope.app")))
        XCTAssertNil(CodeSignature.teamID(URL(fileURLWithPath: "/nope/Nope.app")))
    }

    func testCheckAcceptsValidNewAppWhenRunningHasNoTeam() throws {
        let d = temp(); defer { try? FileManager.default.removeItem(at: d) }
        let a = try makeApp(in: d, name: "A.app"), b = try makeApp(in: d, name: "B.app")
        try adHocSign(a); try adHocSign(b)
        XCTAssertEqual(CodeSignature.check(newApp: b, runningApp: a), .ok)
        let unsigned = try makeApp(in: d, name: "C.app")
        XCTAssertEqual(CodeSignature.check(newApp: unsigned, runningApp: a), .invalid)
    }

    func testAppleSignedCodeReadsWithoutTeamAndIsValid() {
        let safari = URL(fileURLWithPath: "/System/Applications/Calculator.app")
        if FileManager.default.fileExists(atPath: safari.path) {
            XCTAssertTrue(CodeSignature.isValid(safari))
            XCTAssertNil(CodeSignature.teamID(safari))
        }
    }
}
