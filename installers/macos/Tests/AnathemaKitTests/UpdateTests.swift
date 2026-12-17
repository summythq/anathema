import XCTest
@testable import AnathemaKit

final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var n = 0
    private var log: [String] = []
    var count: Int { lock.lock(); defer { lock.unlock() }; return n }
    var seen: [String] { lock.lock(); defer { lock.unlock() }; return log }
    func hit(_ s: String = "") { lock.lock(); n += 1; log.append(s); lock.unlock() }
}

final class SemVerTests: XCTestCase {
    func testParsingIsStrict() {
        XCTAssertEqual(SemVer("1.2.3"), SemVer(1, 2, 3))
        for bad in ["1.2", "1.2.3.4", "1.2.x", "v1.2.3", "1.2.3-rc1", "", "1..3", "-1.2.3", "1.2.\u{0663}"] { XCTAssertNil(SemVer(bad), bad) }
        XCTAssertEqual(SemVer(tag: "installer-v10.20.30"), SemVer(10, 20, 30))
        for bad in ["v1.2.3", "installer-1.2.3", "installer-v1.2", "installer-v1.2.3-rc1", "xinstaller-v1.2.3", "core-v1.2.3"] {
            XCTAssertNil(SemVer(tag: bad), bad)
        }
    }

    func testComparisonIsNumeric() {
        XCTAssertGreaterThan(SemVer("1.10.0")!, SemVer("1.9.0")!)
        XCTAssertGreaterThan(SemVer("2.0.0")!, SemVer("1.99.99")!)
        XCTAssertGreaterThan(SemVer("0.1.10")!, SemVer("0.1.9")!)
        XCTAssertEqual(SemVer("1.2.3")!, SemVer("1.2.3")!)
        XCTAssertFalse(SemVer("1.2.3")! < SemVer("1.2.3")!)
    }
}

final class UpdateLogicTests: XCTestCase {
    func r(_ tag: String, draft: Bool = false, pre: Bool = false) -> Release {
        Release(tag: tag, draft: draft, prerelease: pre, page: "https://github.com/summythq/anathema/releases/tag/\(tag)")
    }

    func testSelectionSkipsDraftsPrereleasesAndOddTags() {
        let list = [r("installer-v9.0.0", draft: true), r("installer-v8.0.0", pre: true), r("v7.0.0"), r("core-v6.0.0"),
                    r("installer-v5.0.0-rc1"), r("installer-v1.9.0"), r("installer-v1.10.0"), r("installer-v1.2.0")]
        XCTAssertEqual(UpdateLogic.newest(list)?.release.tag, "installer-v1.10.0")
        XCTAssertEqual(UpdateLogic.newest(list)?.version, SemVer(1, 10, 0))
        XCTAssertNil(UpdateLogic.newest([r("installer-v1.0.0", draft: true), r("v2.0.0")]))
        XCTAssertNil(UpdateLogic.newest([]))
    }

    func testSelectionDoesNotDependOnListOrder() {
        let a = [r("installer-v1.0.0"), r("installer-v1.1.0")]
        XCTAssertEqual(UpdateLogic.newest(a)?.version, UpdateLogic.newest(a.reversed())?.version)
    }

    func testSumsParsingAndVerification() throws {
        let h1 = String(repeating: "a", count: 64), h2 = String(repeating: "B", count: 64)
        let text = "\(h1)  Anathema-macos-1.2.3.zip\n\(h2) *Anathema-linux-1.2.3.tar.gz\nnot a line\nabc  short\n\n"
        let sums = UpdateLogic.parseSums(text)
        XCTAssertEqual(sums.count, 2)
        XCTAssertEqual(sums["Anathema-macos-1.2.3.zip"], h1)
        XCTAssertEqual(sums["Anathema-linux-1.2.3.tar.gz"], h2.lowercased())
        XCTAssertNoThrow(try UpdateLogic.verify(hash: h1.uppercased(), asset: "Anathema-macos-1.2.3.zip", sums: sums))
        XCTAssertThrowsError(try UpdateLogic.verify(hash: String(repeating: "c", count: 64), asset: "Anathema-macos-1.2.3.zip", sums: sums)) {
            XCTAssertEqual($0 as? UpdateLogic.SumError, .mismatch)
        }
        XCTAssertThrowsError(try UpdateLogic.verify(hash: h1, asset: "Anathema-macos-9.9.9.zip", sums: sums)) {
            XCTAssertEqual($0 as? UpdateLogic.SumError, .missingLine)
        }
    }

    func testDecision() {
        let app = SemVer(1, 2, 0)
        let bundle = BundleInfo(installer: "1.2.0", core: "c1", assets: "a1")
        func m(_ inst: String, _ core: String = "c1", _ assets: String = "a1") -> InstallerManifest { .init(installer: inst, core: core, assets: assets) }
        // newer installer
        XCTAssertTrue(UpdateLogic.shouldOffer(app: app, bundle: bundle, tag: SemVer(1, 3, 0), manifest: m("1.3.0")))
        XCTAssertTrue(UpdateLogic.shouldOffer(app: app, bundle: bundle, tag: SemVer(1, 10, 0), manifest: m("1.10.0")))
        // nothing new
        XCTAssertFalse(UpdateLogic.shouldOffer(app: app, bundle: bundle, tag: SemVer(1, 2, 0), manifest: m("1.2.0")))
        XCTAssertFalse(UpdateLogic.shouldOffer(app: app, bundle: bundle, tag: SemVer(1, 1, 0), manifest: m("1.1.0")))
        // same version, new core or assets
        XCTAssertTrue(UpdateLogic.shouldOffer(app: app, bundle: bundle, tag: SemVer(1, 2, 0), manifest: m("1.2.0", "c2")))
        XCTAssertTrue(UpdateLogic.shouldOffer(app: app, bundle: bundle, tag: SemVer(1, 2, 0), manifest: m("1.2.0", "c1", "a2")))
        // an older release with different content is not an update
        XCTAssertFalse(UpdateLogic.shouldOffer(app: app, bundle: bundle, tag: SemVer(1, 1, 0), manifest: m("1.1.0", "c0", "a0")))
        // a version we do not know never counts as different
        let unknown = BundleInfo(installer: "1.2.0")
        XCTAssertFalse(UpdateLogic.shouldOffer(app: app, bundle: unknown, tag: SemVer(1, 2, 0), manifest: m("1.2.0", "c9", "a9")))
        // no manifest: the tag decides
        XCTAssertTrue(UpdateLogic.shouldOffer(app: app, bundle: bundle, tag: SemVer(1, 2, 1), manifest: nil))
        XCTAssertFalse(UpdateLogic.shouldOffer(app: app, bundle: bundle, tag: SemVer(1, 2, 0), manifest: nil))
    }

    func testOnlyGitHubHttpsLinksAreFollowed() {
        XCTAssertNotNil(UpdateLogic.isTrusted("https://github.com/summythq/anathema/releases/download/x/y.zip"))
        XCTAssertNotNil(UpdateLogic.isTrusted("https://objects.githubusercontent.com/a"))
        for bad in ["http://github.com/x", "https://evil.example/github.com", "https://github.com.evil.example/x", "file:///etc/passwd", "ftp://github.com/x", ""] {
            XCTAssertNil(UpdateLogic.isTrusted(bad), bad)
        }
    }

    func testAssetNameAndBundleInfo() throws {
        XCTAssertEqual(UpdateLogic.assetName(version: "1.2.3"), "Anathema-macos-1.2.3.zip")
        let f = FileManager.default.temporaryDirectory.appendingPathComponent("bundle-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: f) }
        try Data(#"{"installer":"1.2.3","core":"c","assets":"a"}"#.utf8).write(to: f)
        XCTAssertEqual(BundleInfo.load(from: f, fallbackInstaller: "0"), BundleInfo(installer: "1.2.3", core: "c", assets: "a"))
        XCTAssertEqual(BundleInfo.load(from: nil, fallbackInstaller: "0.1.0"), BundleInfo(installer: "0.1.0"))
        XCTAssertEqual(BundleInfo.load(from: URL(fileURLWithPath: "/nope"), fallbackInstaller: "0.1.0").core, "unknown")
    }

    func testGate() {
        XCTAssertTrue(UpdateGate.showBanner(available: true, later: false, busy: false))
        XCTAssertFalse(UpdateGate.showBanner(available: false, later: false, busy: false))
        XCTAssertFalse(UpdateGate.showBanner(available: true, later: true, busy: false))
        XCTAssertFalse(UpdateGate.showBanner(available: true, later: false, busy: true))
        XCTAssertFalse(UpdateGate.canStart(busy: true, working: false))
        XCTAssertFalse(UpdateGate.canStart(busy: false, working: true))
        XCTAssertTrue(UpdateGate.canStart(busy: false, working: false))
    }
}

final class UpdateCheckerTests: XCTestCase {
    func releasesJSON(_ tag: String = "installer-v1.3.0") -> String {
        """
        [{"tag_name":"\(tag)","draft":false,"prerelease":false,"html_url":"https://github.com/summythq/anathema/releases/tag/\(tag)",
          "assets":[{"name":"Anathema-macos-1.3.0.zip","browser_download_url":"https://github.com/summythq/anathema/releases/download/\(tag)/Anathema-macos-1.3.0.zip"},
                    {"name":"SHA256SUMS","browser_download_url":"https://github.com/summythq/anathema/releases/download/\(tag)/SHA256SUMS"},
                    {"name":"installer-manifest.json","browser_download_url":"https://github.com/summythq/anathema/releases/download/\(tag)/installer-manifest.json"}]}]
        """
    }
    let manifestJSON = #"{"installer":"1.3.0","core":"c1","assets":"a1","notes":"hi"}"#

    func transport(counter: Counter = Counter(), releases: String? = nil, manifest: String? = nil, status: Int = 200) -> UpdateTransport {
        let rel = releases ?? releasesJSON(), man = manifest ?? manifestJSON
        return UpdateTransport { req in
            counter.hit(req.url?.lastPathComponent ?? "")
            XCTAssertEqual(req.timeoutInterval, 5)
            if req.url?.path.hasSuffix("/releases") == true {
                XCTAssertTrue(req.value(forHTTPHeaderField: "User-Agent")?.hasPrefix("Anathema-Installer/1.2") == true)
                XCTAssertEqual(req.value(forHTTPHeaderField: "Accept"), "application/vnd.github+json")
                XCTAssertNil(req.value(forHTTPHeaderField: "Authorization"))
                return (Data(rel.utf8), status)
            }
            return (Data(man.utf8), status)
        }
    }

    func checker(_ t: UpdateTransport, cache: URL? = nil, now: @escaping @Sendable () -> Date = { Date() }) -> UpdateChecker {
        UpdateChecker(appVersion: "1.2.0", bundle: BundleInfo(installer: "1.2.0", core: "c1", assets: "a1"), transport: t, now: now, cacheFile: cache)
    }

    func tempCache() -> URL { FileManager.default.temporaryDirectory.appendingPathComponent("upd-\(UUID().uuidString)/check.json") }

    func testFindsANewerRelease() async {
        let u = await checker(transport()).check()
        XCTAssertEqual(u?.version, "1.3.0")
        XCTAssertEqual(u?.assetName, "Anathema-macos-1.3.0.zip")
        XCTAssertNotNil(u?.assetURL); XCTAssertNotNil(u?.sumsURL)
        XCTAssertEqual(u?.notes, "hi")
        XCTAssertEqual(u?.page.absoluteString, "https://github.com/summythq/anathema/releases/tag/installer-v1.3.0")
    }

    func testNothingToOfferWhenCurrentOrOlder() async {
        let current = await checker(transport(releases: releasesJSON("installer-v1.2.0"), manifest: #"{"installer":"1.2.0","core":"c1","assets":"a1"}"#)).check()
        XCTAssertNil(current)
        let older = await checker(transport(releases: releasesJSON("installer-v1.1.0"), manifest: #"{"installer":"1.1.0","core":"c1","assets":"a1"}"#)).check()
        XCTAssertNil(older)
    }

    func testNewCoreInTheSameVersionIsOffered() async {
        let u = await checker(transport(releases: releasesJSON("installer-v1.2.0"), manifest: #"{"installer":"1.2.0","core":"c2","assets":"a1"}"#)).check()
        XCTAssertEqual(u?.version, "1.2.0")
    }

    func testEveryKindOfFailureIsSilent() async {
        let boom = UpdateTransport { _ in throw URLError(.notConnectedToInternet) }
        let slow = UpdateTransport { _ in throw URLError(.timedOut) }
        let cases: [UpdateTransport] = [
            boom, slow,
            transport(status: 403), transport(status: 500), transport(status: 404),
            transport(releases: "not json"), transport(releases: "{}"), transport(releases: "[]"),
            transport(releases: #"[{"tag_name":"installer-v9.0.0","draft":true}]"#),
            UpdateTransport { _ in (Data(), 200) },
        ]
        for t in cases {
            let u = await checker(t).check()
            XCTAssertNil(u)
        }
    }

    func testABadManifestDoesNotBlockAnOfferByTag() async {
        let u = await checker(transport(manifest: "garbage")).check()
        XCTAssertEqual(u?.version, "1.3.0")
    }

    func testUntrustedLinksAreDropped() async {
        let rel = #"[{"tag_name":"installer-v1.3.0","html_url":"https://evil.example/x","assets":[]}]"#
        let u = await checker(transport(releases: rel)).check()
        XCTAssertNil(u)
    }

    func testAnAppWithoutAVersionNeverOffersAnything() async {
        let c = UpdateChecker(appVersion: "dev", bundle: BundleInfo(installer: "dev"), transport: transport(), cacheFile: nil)
        let u = await c.check()
        XCTAssertNil(u)
    }

    func testCacheLastsSixHours() async {
        let cache = tempCache(); defer { try? FileManager.default.removeItem(at: cache.deletingLastPathComponent()) }
        let hits = Counter()
        let clock = Counter()   // counts seconds
        let now: @Sendable () -> Date = { Date(timeIntervalSince1970: 1_000_000 + Double(clock.count)) }
        let c = checker(transport(counter: hits), cache: cache, now: now)
        let first = await c.check()
        XCTAssertNotNil(first)
        let afterFirst = hits.count
        XCTAssertGreaterThan(afterFirst, 0)
        let second = await c.check()
        XCTAssertEqual(second, first)
        XCTAssertEqual(hits.count, afterFirst, "answered from the cache")
        // five hours and 59 minutes later: still cached
        for _ in 0..<(6 * 3600 - 60) { clock.hit() }
        _ = await c.check()
        XCTAssertEqual(hits.count, afterFirst)
        // past six hours: asks again
        for _ in 0..<120 { clock.hit() }
        _ = await c.check()
        XCTAssertGreaterThan(hits.count, afterFirst)
    }

    func testCacheIsPerAppVersionAndNothingIsCachedOnErrors() async {
        let cache = tempCache(); defer { try? FileManager.default.removeItem(at: cache.deletingLastPathComponent()) }
        let hits = Counter()
        _ = await checker(transport(counter: hits), cache: cache).check()
        let other = UpdateChecker(appVersion: "1.2.1", bundle: BundleInfo(installer: "1.2.1", core: "c1", assets: "a1"),
                                  transport: transport(counter: hits), cacheFile: cache)
        let before = hits.count
        _ = await other.check()
        XCTAssertGreaterThan(hits.count, before, "a different app version ignores the cache")

        let cache2 = tempCache(); defer { try? FileManager.default.removeItem(at: cache2.deletingLastPathComponent()) }
        let bad = UpdateTransport { _ in throw URLError(.cannotConnectToHost) }
        _ = await checker(bad, cache: cache2).check()
        XCTAssertFalse(FileManager.default.fileExists(atPath: cache2.path))
    }

    func testMockUpdateReplaysACannedRelease() async {
        let u = await MockUpdate.checker().check()
        XCTAssertEqual(u?.version, "9.9.9")
        XCTAssertEqual(u?.notes, "A canned release for testing.")
    }
}

final class SystemFlavorTests: XCTestCase {
    func rel(_ tag: String, pre: Bool = false) -> Release {
        Release(tag: tag, prerelease: pre, page: "https://github.com/summythq/anathema/releases/tag/\(tag)", body: "Notes for \(tag)")
    }

    func testPrefixSelectsOnlyItsOwnTags() {
        let list = [rel("installer-v5.0.0"), rel("system-v1.2.0"), rel("system-v1.10.0"), rel("system-v2.0.0", pre: true), rel("system-1.0.0")]
        XCTAssertEqual(UpdateLogic.newest(list, prefix: "system-v")?.release.tag, "system-v1.10.0")
        XCTAssertEqual(UpdateLogic.newest(list)?.release.tag, "installer-v5.0.0", "the default is still the installer")
        XCTAssertEqual(SemVer(tag: "system-v3.2.1", prefix: "system-v"), SemVer(3, 2, 1))
        XCTAssertNil(SemVer(tag: "installer-v3.2.1", prefix: "system-v"))
    }

    func testFlavorsNameTheirAssets() {
        XCTAssertEqual(UpdateFlavor.installer.assetName(version: "1.2.3"), "Anathema-macos-1.2.3.zip")
        XCTAssertEqual(UpdateFlavor.system.assetName(version: "1.2.3"), "Anathema-system-1.2.3.zip")
        XCTAssertNil(UpdateFlavor.system.manifestName)
    }

    func testSystemCheckerDecidesByTagAndUsesTheReleaseNotes() async {
        let json = """
        [{"tag_name":"system-v1.1.0","html_url":"https://github.com/summythq/anathema/releases/tag/system-v1.1.0","body":"Fixes the loader.",
          "assets":[{"name":"Anathema-system-1.1.0.zip","browser_download_url":"https://github.com/summythq/anathema/releases/download/system-v1.1.0/Anathema-system-1.1.0.zip"}]},
         {"tag_name":"installer-v9.0.0","html_url":"https://github.com/summythq/anathema/releases/tag/installer-v9.0.0","assets":[]},
         \(Feed.release)]
        """
        let revoked = Feed()
        let hits = Counter()
        let t = UpdateTransport { req in
            let name = req.url?.lastPathComponent ?? ""
            hits.hit(name)
            if name == "revoked" { return (Data(Feed.release.utf8), 200) }
            return (revoked.served[name] ?? Data(json.utf8), 200)
        }
        func checker(_ v: String) -> UpdateChecker {
            UpdateChecker(appVersion: v, bundle: BundleInfo(installer: v), transport: t, cacheFile: nil, flavor: .system,
                          key: revoked.key.publicKey.rawRepresentation, serials: revoked.serials)
        }
        let newer = await checker("1.0.0").check()
        XCTAssertEqual(newer?.version, "1.1.0")
        XCTAssertEqual(newer?.notes, "Fixes the loader.")
        XCTAssertEqual(newer?.assetName, "Anathema-system-1.1.0.zip")
        XCTAssertEqual(hits.seen, ["releases", "revoked", "revoked.json", "revoked.json.sig"], "no manifest is fetched for the system flavor")
        let same = await checker("1.1.0").check()
        XCTAssertNil(same)
        let ahead = await checker("1.2.0").check()
        XCTAssertNil(ahead)
    }
}
