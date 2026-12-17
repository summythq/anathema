import CryptoKit
import XCTest
@testable import AnathemaKit

/// A feed with system releases and the `revoked` release, served from memory.
final class Feed: @unchecked Sendable {
    let key = Curve25519.Signing.PrivateKey()
    var versions = ["0.2.0"]
    var hasRevoked = true
    var served: [String: Data] = [:]
    var fetched: [String] = []
    var seen = 0

    static let base = "https://github.com/summythq/anathema/releases/download/revoked/"

    init() { publish(serial: 1) }

    static func list(serial: Int, system: [String] = [], app: [String] = []) -> String {
        func a(_ v: [String]) -> String { v.map { "\"\($0)\"" }.joined(separator: ",") }
        return #"{"format":1,"kind":"revoked","serial":\#(serial),"revoked":{"system":[\#(a(system))],"app":[\#(a(app))],"drivers":[]}}"#
    }
    func publish(serial: Int, system: [String] = [], app: [String] = []) { sign(Self.list(serial: serial, system: system, app: app)) }
    func sign(_ text: String) {
        served["revoked.json"] = Data(text.utf8)
        served["revoked.json.sig"] = Data(try! key.signature(for: Data(text.utf8)).base64EncodedString().utf8)
    }

    var json: String {
        var releases = versions.map { #"{"tag_name":"system-v\#($0)","html_url":"https://github.com/summythq/anathema/releases/tag/system-v\#($0)","assets":[]}"# }
        return "[\(releases.joined(separator: ","))]"
    }

    static var release: String {
        let assets = ["revoked.json", "revoked.json.sig"].map { #"{"name":"\#($0)","browser_download_url":"\#(base + $0)"}"# }.joined(separator: ",")
        return #"{"tag_name":"revoked","prerelease":true,"html_url":"https://github.com/summythq/anathema/releases/tag/revoked","assets":[\#(assets)]}"#
    }

    var transport: UpdateTransport {
        UpdateTransport { [self] r in
            let name = r.url!.lastPathComponent
            fetched.append(name)
            if name == "releases" { return (Data(json.utf8), 200) }
            if r.url!.path.hasSuffix("/releases/tags/revoked") { return hasRevoked ? (Data(Self.release.utf8), 200) : (Data(), 404) }
            guard let d = served[name] else { return (Data(), 404) }
            return (d, 200)
        }
    }

    var serials: SerialStore { SerialStore(load: { self.seen }, save: { self.seen = $0 }) }

    func checker(_ installed: String = "0.1.0", cache: URL? = nil, flavor: UpdateFlavor = .system) -> UpdateChecker {
        UpdateChecker(appVersion: installed, bundle: BundleInfo(installer: installed), transport: transport, cacheFile: cache,
                      flavor: flavor, key: key.publicKey.rawRepresentation, serials: serials)
    }
}

final class RevocationTests: XCTestCase {
    private func offered(_ outcome: UpdateChecker.Outcome) -> String? {
        if case .available(let u) = outcome { return u.version }
        return nil
    }

    func testTheListFormat() throws {
        let l = try RevocationList.parse(Data(Feed.list(serial: 3, system: ["0.2.0"], app: ["1.0.0"]).utf8))
        XCTAssertEqual(l.serial, 3)
        XCTAssertTrue(l.withdraws(SemVer(0, 2, 0), on: .system))
        XCTAssertFalse(l.withdraws(SemVer(0, 2, 0), on: .app))
        XCTAssertTrue(l.withdraws(SemVer(1, 0, 0), on: .app))
        XCTAssertFalse(l.withdraws(SemVer(1, 0, 0), on: .drivers))

        let good = Feed.list(serial: 1)
        for bad in [
            "x", "[]",
            good.replacingOccurrences(of: #""format":1"#, with: #""format":2"#),
            good.replacingOccurrences(of: #""kind":"revoked""#, with: #""kind":"app""#),
            good.replacingOccurrences(of: #""kind":"revoked","#, with: ""),
            good.replacingOccurrences(of: #""serial":1,"#, with: ""),
            Feed.list(serial: 0), Feed.list(serial: -1),
            good.replacingOccurrences(of: #""serial":1"#, with: #""serial":1.5"#),
            good.replacingOccurrences(of: #""serial":1"#, with: #""serial":"2""#),
            good.replacingOccurrences(of: #""serial":1"#, with: #""serial":true"#),
            good.replacingOccurrences(of: #""serial":1"#, with: #""serial":1e30"#),
            good.replacingOccurrences(of: #","drivers":[]"#, with: ""),
            good.replacingOccurrences(of: #""system":[]"#, with: #""system":"0.2.0""#),
            good.replacingOccurrences(of: #""drivers":[]"#, with: #""drivers":[2]"#),
            Feed.list(serial: 1, system: ["0.2"]), Feed.list(serial: 1, app: ["0.02.0"]), Feed.list(serial: 1, app: ["1.2.3-rc1"]),
        ] {
            XCTAssertThrowsError(try RevocationList.parse(Data(bad.utf8)), bad)
        }
    }

    func testACleanListLetsTheUpdateBeOfferedAndItsSerialIsKept() async {
        let f = Feed()
        f.publish(serial: 8, app: ["0.2.0"])
        let o = await f.checker().outcome()
        XCTAssertEqual(offered(o), "0.2.0")
        XCTAssertEqual(f.seen, 8)
    }

    func testNothingIsOfferedWithoutAGoodList() async {
        let cases: [(String, (Feed) -> Void)] = [
            ("no release", { $0.hasRevoked = false }),
            ("no list", { $0.served["revoked.json"] = nil }),
            ("no signature", { $0.served["revoked.json.sig"] = nil }),
            ("bad signature", { $0.served["revoked.json.sig"] = Data(Data(count: 64).base64EncodedString().utf8) }),
            ("another key", { $0.served["revoked.json.sig"] = Data(try! Curve25519.Signing.PrivateKey().signature(for: $0.served["revoked.json"]!).base64EncodedString().utf8) }),
            ("a manifest", { $0.sign(#"{"format":1,"version":"0.2.0","files":[]}"#) }),
            ("too large", { $0.sign(Feed.list(serial: 1) + String(repeating: " ", count: 1 << 20)) }),
            ("older than seen", { $0.seen = 2 }),
        ]
        for (why, break_) in cases {
            let f = Feed()
            break_(f)
            let before = f.seen
            let o = await f.checker().outcome()
            XCTAssertEqual(o, .failed, why)
            XCTAssertEqual(f.seen, before, why)
        }
    }

    func testAWithdrawnVersionGivesWayToTheNextOneThatIsNot() async {
        let f = Feed()
        f.versions = ["0.2.0", "0.3.0", "0.4.0"]
        f.publish(serial: 1, system: ["0.4.0"])
        let one = await f.checker().outcome()
        XCTAssertEqual(offered(one), "0.3.0")
        f.publish(serial: 2, system: ["0.2.0", "0.3.0", "0.4.0"])
        let none = await f.checker().outcome()
        XCTAssertEqual(none, .upToDate)
        f.publish(serial: 3, system: ["0.3.0", "0.4.0"])
        let installed = await f.checker("0.2.0").outcome()
        XCTAssertEqual(installed, .upToDate, "never an older one than what is installed")
    }

    func testWithNothingNewerNoListIsNeeded() async {
        let f = Feed()
        f.hasRevoked = false
        let o = await f.checker("0.2.0").outcome()
        XCTAssertEqual(o, .upToDate)
        XCTAssertEqual(f.fetched, ["releases"])
    }

    func testARememberedOfferIsCheckedAgain() async {
        let f = Feed()
        let cache = FileManager.default.temporaryDirectory.appendingPathComponent("rev-\(UUID().uuidString)/check.json")
        let first = await f.checker(cache: cache).outcome()
        XCTAssertEqual(offered(first), "0.2.0")
        f.publish(serial: 2, system: ["0.2.0"])
        let second = await f.checker(cache: cache).outcome()
        XCTAssertEqual(second, .upToDate)
    }

    func testTheInstallerIsNotAffected() async {
        let f = Feed()
        f.hasRevoked = false
        let json = #"[{"tag_name":"installer-v9.0.0","html_url":"https://github.com/summythq/anathema/releases/tag/installer-v9.0.0","assets":[]}]"#
        var c = f.checker(flavor: .installer)
        c.transport = UpdateTransport { _ in (Data(json.utf8), 200) }
        let o = await c.outcome()
        XCTAssertEqual(offered(o), "9.0.0")
    }

    func testClearanceBeforeApplying() async throws {
        let f = Feed()
        let signed = try await f.checker().clearance(for: "0.2.0")
        XCTAssertEqual(signed.raw, f.served["revoked.json"])
        XCTAssertEqual(signed.signature, f.served["revoked.json.sig"])
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("rev-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try signed.write(into: dir)
        XCTAssertEqual(try? Data(contentsOf: dir.appendingPathComponent("revoked.json")), f.served["revoked.json"])
        XCTAssertEqual(try? Data(contentsOf: dir.appendingPathComponent("revoked.json.sig")), f.served["revoked.json.sig"])

        func refusal() async -> RevocationError? {
            do { _ = try await f.checker().clearance(for: "0.2.0"); return nil } catch { return error as? RevocationError }
        }
        f.publish(serial: 2, system: ["0.2.0"])
        let withdrawn = await refusal()
        XCTAssertEqual(withdrawn, .withdrawn)
        XCTAssertEqual(withdrawn?.plain, "This update was withdrawn.")
        f.publish(serial: 1)
        let replay = await refusal()
        XCTAssertEqual(replay?.plain, "Anathema could not check whether this update was withdrawn. Try again later.")
        f.publish(serial: 3)
        f.served["revoked.json.sig"] = nil
        let missing = await refusal()
        XCTAssertNotNil(missing)
        XCTAssertNotEqual(missing, .withdrawn)
    }

    func testTheStoredSerialLivesInDefaults() {
        let d = UserDefaults(suiteName: "rev-\(UUID().uuidString)")!
        XCTAssertEqual(SerialStore.defaults(d).load(), 0)
        SerialStore.defaults(d).save(12)
        XCTAssertEqual(SerialStore.defaults(d).load(), 12)
    }

    func testAListIsNotAManifestAndAnUpdateCannotCarryOne() {
        XCTAssertThrowsError(try ManifestRules.parse(Data(Feed.list(serial: 1).utf8)))
        let sha = String(repeating: "0", count: 64)
        for name in ["revoked.json", "revoked.json.sig", "Revoked.JSON"] {
            let m = #"{"format":1,"version":"0.2.0","files":[{"name":"\#(name)","target":"esp:anathema/x.bin","component":"other","sha256":"\#(sha)","size":1}]}"#
            XCTAssertThrowsError(try ManifestRules.parse(Data(m.utf8)), name)
        }
    }
}
