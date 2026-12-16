import XCTest
@testable import AnathemaKit

final class LimitsTests: XCTestCase {
    func d(_ s: String) -> Data { Data(s.utf8) }
    var bundled: URL { Bundle.module.url(forResource: "limits", withExtension: "json")! }
    func tempFile() -> URL { FileManager.default.temporaryDirectory.appendingPathComponent("ana-limits-\(UUID().uuidString).json") }

    func testUrlConstant() {
        XCTAssertEqual(LimitsSource.url.absoluteString, "https://raw.githubusercontent.com/summythq/anathema-hwdb/agent/hwdb-rust/data/limits.json")
    }

    func testStringArray() {
        XCTAssertEqual(LimitsParser.parse(d(#"["No GPU", " ", "Say is `silent`"]"#)),
                       [LimitItem(text: "No GPU"), LimitItem(text: "Say is silent")])
    }

    func testObjectArrayWithAnyTextKeyAndNote() {
        let j = #"[{"text":"A","detail":"more"},{"title":"B","note":"n"},{"summary":"C"},{"other":"x"}]"#
        XCTAssertEqual(LimitsParser.parse(d(j)),
                       [LimitItem(text: "A", detail: "more"), LimitItem(text: "B", detail: "n"), LimitItem(text: "C")])
    }

    func testWrappedArray() {
        XCTAssertEqual(LimitsParser.parse(d(#"{"schema":1,"limits":["A"]}"#)), [LimitItem(text: "A")])
    }

    func testGarbageIsRejected() {
        for bad in ["", "nope", "{}", "[]", "[1,2]", #"{"limits":"x"}"#] { XCTAssertNil(LimitsParser.parse(d(bad)), bad) }
    }

    func testBundledHasTheSixPlaceholders() throws {
        XCTAssertEqual(LimitsParser.parse(try Data(contentsOf: bundled))?.count, 6)
    }

    func testOnlineWinsAndIsCachedThenOfflineUsesCacheThenBundled() async {
        let cache = tempFile(); defer { try? FileManager.default.removeItem(at: cache) }
        let online = LimitsProvider(fetch: { url in
            XCTAssertEqual(url, LimitsSource.url); return Data(#"["Live one"]"#.utf8)
        }, cacheFile: cache, bundledFile: bundled)
        let a = await online.load()
        XCTAssertEqual(a, [LimitItem(text: "Live one")])
        let offline: @Sendable (URL) async throws -> Data = { _ in throw URLError(.notConnectedToInternet) }
        let b = await LimitsProvider(fetch: offline, cacheFile: cache, bundledFile: bundled).load()
        XCTAssertEqual(b, a)
        try? FileManager.default.removeItem(at: cache)
        let c = await LimitsProvider(fetch: offline, cacheFile: cache, bundledFile: bundled).load()
        XCTAssertEqual(c.count, 6)
    }

    func testBadOnlineDataIsNotCachedOrUsed() async {
        let cache = tempFile(); defer { try? FileManager.default.removeItem(at: cache) }
        let p = LimitsProvider(fetch: { _ in Data("not json".utf8) }, cacheFile: cache, bundledFile: bundled)
        let r = await p.load()
        XCTAssertEqual(r.count, 6)
        XCTAssertFalse(FileManager.default.fileExists(atPath: cache.path))
    }
}
