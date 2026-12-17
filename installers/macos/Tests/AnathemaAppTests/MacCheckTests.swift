import XCTest
import AnathemaKit
@testable import Anathema

@MainActor
final class MacCheckTests: XCTestCase {
    /// Stands in for the real core on a Mac: it warns, and its own processor is unsupported.
    final class MacCore: CoreBackend {
        let paths = AppPaths(cache: "/mock/cache", out: "/mock/out")
        let isMock = true
        let assetsPath: String? = nil
        func freeBytes(atOrAbove path: String) -> Int64? { nil }
        func doneEspExists(out: String) -> Bool { false }
        func start(_ command: CoreCommand, password: String?) -> CoreRun {
            let stream = AsyncStream<CoreOutput> { c in
                c.yield(.event(.warn(text: "this is a Mac")))
                c.yield(.event(.check(CheckResult(item: "cpu", name: "Apple M3", status: .unsupported, detail: ""))))
                c.yield(.exited(ExitInfo(code: 0)))
                c.finish()
            }
            return CoreRun(outputs: stream, canCancel: false) {}
        }
    }

    func testTheMacsOwnProcessorDoesNotBlockNext() async {
        let m = InstallerModel(backend: MacCore(), compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil, bundledFile: nil))
        m.screen = .check
        await m.runCheck()
        XCTAssertTrue(m.checkedThisMac)
        XCTAssertTrue(m.skipCheck)
        XCTAssertTrue(m.canAdvance)
    }
}
