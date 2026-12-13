import XCTest
@testable import AnathemaKit

final class CompatTests: XCTestCase {
    func tempFile() -> URL { FileManager.default.temporaryDirectory.appendingPathComponent("ana-compat-\(UUID().uuidString).json") }

    func testBundledCopyDecodes() async {
        let p = CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil,
                               bundledFile: Bundle.module.url(forResource: "compat", withExtension: "json"))
        let data = await p.load()
        XCTAssertEqual(data?.notWorking.first, "No GPU acceleration")
        XCTAssertNotNil(data?.source)
    }

    func testOnlineWinsAndIsCached() async throws {
        let cache = tempFile()
        defer { try? FileManager.default.removeItem(at: cache) }
        let json = #"{"source":"online","not_working":["x"]}"#
        let p = CompatProvider(fetch: { _ in Data(json.utf8) }, cacheFile: cache, bundledFile: nil)
        let data = await p.load()
        XCTAssertEqual(data, CompatData(source: "online", notWorking: ["x"]))
        XCTAssertEqual(try String(contentsOf: cache, encoding: .utf8), json)
    }

    func testOfflineUsesCacheThenBundled() async throws {
        let cache = tempFile(), bundled = tempFile()
        defer { try? FileManager.default.removeItem(at: cache); try? FileManager.default.removeItem(at: bundled) }
        try #"{"source":"cache","not_working":[]}"#.write(to: cache, atomically: true, encoding: .utf8)
        try #"{"source":"bundled","not_working":[]}"#.write(to: bundled, atomically: true, encoding: .utf8)
        let offline: @Sendable (URL) async throws -> Data = { _ in throw URLError(.timedOut) }
        let a = await CompatProvider(fetch: offline, cacheFile: cache, bundledFile: bundled).load()
        XCTAssertEqual(a?.source, "cache")
        try FileManager.default.removeItem(at: cache)
        let b = await CompatProvider(fetch: offline, cacheFile: cache, bundledFile: bundled).load()
        XCTAssertEqual(b?.source, "bundled")
    }

    func testBadOnlineDataIsNotCached() async {
        let cache = tempFile()
        let p = CompatProvider(fetch: { _ in Data("<html>".utf8) }, cacheFile: cache, bundledFile: nil)
        let data = await p.load()
        XCTAssertNil(data)
        XCTAssertFalse(FileManager.default.fileExists(atPath: cache.path))
    }

    func testStubVerdictFollowsEventStatus() {
        let v = EventStatusVerdicts()
        for (s, want) in [(CheckStatus.supported, Verdict.works), (.partial, .partly), (.unsupported, .notYet), (.unknown, .unknown)] {
            XCTAssertEqual(v.verdict(for: CheckResult(item: "gpu", name: "", status: s, detail: "")), want)
        }
    }

    func testIssueURL() throws {
        let results = MockData.checks(bad: false)
        XCTAssertEqual(IssueURL.pciIDs(in: results), ["8086:8c31", "8086:153a", "8086:0412", "8086:2822", "8086:8c20"])
        let url = IssueURL.make(results: results, version: "0.1.0")
        let comps = try XCTUnwrap(URLComponents(url: url, resolvingAgainstBaseURL: false))
        XCTAssertEqual(comps.host, "github.com")
        XCTAssertEqual(comps.path, "/summythq/anathema/issues/new")
        let body = try XCTUnwrap(comps.queryItems?.first { $0.name == "body" }?.value)
        XCTAssertTrue(body.contains("8086:153a"))
        XCTAssertTrue(body.contains("Anathema installer 0.1.0"))
        XCTAssertTrue(body.contains("\n"))
        XCTAssertTrue(try XCTUnwrap(comps.queryItems?.first { $0.name == "title" }?.value).contains("i5-4570"))
        XCTAssertFalse(url.absoluteString.contains(" "))
        XCTAssertFalse(url.absoluteString.dropFirst(60).contains("["))
    }

    func testEncodeKeepsOnlyUnreserved() {
        XCTAssertEqual(IssueURL.encode("a b&c=d+é/#"), "a%20b%26c%3Dd%2B%C3%A9%2F%23")
        XCTAssertEqual(IssueURL.encode("AZaz09-._~"), "AZaz09-._~")
    }
}

final class MockCoreTests: XCTestCase {
    func run(_ cmd: CoreCommand, _ scenario: MockScenario = .ok, password: String? = nil) async -> (events: [CoreEvent], exit: ExitInfo?) {
        let run = MockCore(scenario: scenario, speed: 0).start(cmd, password: password)
        var events: [CoreEvent] = [], exit: ExitInfo?
        for await o in run.outputs {
            switch o {
            case .event(let e): events.append(e)
            case .exited(let i): exit = i
            }
        }
        return (events, exit)
    }

    func testCheckHasNineParts() async {
        let (events, exit) = await run(.check)
        XCTAssertEqual(exit?.code, 0)
        let parts = events.compactMap { e -> String? in if case .check(let c) = e { return c.item } else { return nil } }
        XCTAssertEqual(Set(parts), Set(CheckResult.partOrder))
        XCTAssertEqual(events.filter { if case .limitation = $0 { return true } else { return false } }.count, 6)
    }

    func testLicenseExit3() async {
        let (events, exit) = await run(.showLicense(cache: "C"))
        XCTAssertEqual(exit?.code, 3)
        XCTAssertTrue(events.contains { if case .license(_, let t) = $0 { return t.hasPrefix("SAMPLE LICENSE") } else { return false } })
    }

    func testNoDisksAndBadHardware() async {
        let (d, _) = await run(.disks, .noDisks)
        XCTAssertEqual(d, [.done])
        let (events, _) = await run(.check, .badHardware)
        let results = events.compactMap { e -> CheckResult? in if case .check(let c) = e { return c } else { return nil } }
        XCTAssertTrue(Safety.checkBlocksNext(results))
    }

    func testBuildScenarios() async {
        let ok = await run(.build(cache: "C", out: "O", user: "me", assets: nil), .ok, password: "abcd")
        XCTAssertEqual(ok.exit?.code, 0)
        XCTAssertTrue(ok.events.contains(.built(out: "O", user: "me")))
        let bad = await run(.build(cache: "C", out: "O", user: "me", assets: nil), .buildError, password: "abcd")
        XCTAssertEqual(bad.exit?.code, 1)
        let net = await run(.fetch(cache: "C"), .fetchNetwork)
        XCTAssertEqual(net.exit?.code, 1)
    }

    func testWriteScenarios() async {
        let ok = await run(.writeStick(disk: "disk4", out: "O", allowFixed: false))
        XCTAssertEqual(ok.exit?.code, 0)
        XCTAssertTrue(ok.events.contains { if case .next = $0 { return true } else { return false } })
        let admin = await run(.writeStick(disk: "disk4", out: "O", allowFixed: false), .admin)
        XCTAssertEqual(admin.exit?.code, 1)
        let err = await run(.writeStick(disk: "disk4", out: "O", allowFixed: false), .writeError)
        XCTAssertEqual(err.exit?.code, 1)
    }

    func testNextStepsText() {
        let normal = Texts.nextSteps(storageUnsupported: false)
        XCTAssertEqual(normal.count, 5)
        XCTAssertTrue(normal[2].contains("F12"))
        XCTAssertTrue(Texts.nextSteps(storageUnsupported: true)[1].contains("AHCI"))
    }
}
