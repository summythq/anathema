import XCTest
import AnathemaKit
@testable import AnathemaUI
@testable import Anathema

@MainActor
final class UpdateModelTests: XCTestCase {
    func testBannerShowsOnlyWhenIdleAndNotDismissed() async {
        let m = Snapshots.model(mockUpdate: .succeed)
        XCTAssertFalse(m.showUpdateBanner)
        await m.checkForUpdate()
        XCTAssertEqual(m.availableUpdate?.version, "9.9.9")
        XCTAssertTrue(m.showUpdateBanner)
        m.buildState = .running
        XCTAssertFalse(m.showUpdateBanner, "held back during a build")
        m.buildState = .idle
        m.writeState = .running
        XCTAssertFalse(m.showUpdateBanner, "held back during a write")
        m.writeState = .waitingAdmin
        XCTAssertFalse(m.showUpdateBanner)
        m.writeState = .idle
        XCTAssertTrue(m.showUpdateBanner, "back once idle")
        m.dismissUpdate()
        XCTAssertFalse(m.showUpdateBanner)
        XCTAssertNotNil(m.availableUpdate, "Later only hides it until the next launch")
    }

    func testUpdateClickIsRefusedWhileBusy() async {
        let m = Snapshots.model(mockUpdate: .succeed)
        await m.checkForUpdate()
        m.buildState = .running
        await m.startUpdate()
        XCTAssertEqual(m.updateState, .idle)
        XCTAssertNotNil(m.availableUpdate)
        m.buildState = .idle
        m.writeState = .running
        await m.startUpdate()
        XCTAssertEqual(m.updateState, .idle)
        m.writeState = .idle
        await m.startUpdate()
        XCTAssertNil(m.availableUpdate, "the pretend update finished")
    }

    func testFailModeOpensThePageInsteadOfUpdating() async {
        let m = Snapshots.model(mockUpdate: .fail)
        await m.checkForUpdate()
        await m.startUpdate()
        XCTAssertEqual(m.updateState, .openedPage)
        XCTAssertNotNil(m.availableUpdate)
        XCTAssertEqual(UpdateBanner(state: .openedPage, update: {}, later: {}).message,
                       "We couldn\u{2019}t install the update here, so the download page is open in your browser.")
    }

    func testAtMostTwoChecksPerLaunch() async {
        let hits = Counter()
        let t = UpdateTransport { req in
            hits.hit()
            return (Data("[]".utf8), 200)
        }
        let checker = UpdateChecker(appVersion: "1.0.0", bundle: BundleInfo(installer: "1.0.0"), transport: t, cacheFile: nil)
        let m = InstallerModel(backend: MockCore(scenario: .ok, speed: 0),
                               compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                               limitsProvider: LimitsProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                               host: MockData.hostCPU, updateChecker: checker, appVersionLabel: "1.0.0")
        for _ in 0..<5 { await m.checkForUpdate() }
        XCTAssertEqual(hits.count, 2)
    }

    func testNoCheckerMeansNothingHappens() async {
        let m = Snapshots.model()
        await m.checkForUpdate()
        XCTAssertNil(m.availableUpdate)
        XCTAssertFalse(m.showUpdateBanner)
    }
}

final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var n = 0
    var count: Int { lock.lock(); defer { lock.unlock() }; return n }
    func hit() { lock.lock(); n += 1; lock.unlock() }
}
