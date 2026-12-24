import Foundation
import XCTest
@testable import AnathemaKit
@testable import AnathemaCompanion

@MainActor
final class DailyCheckTests: XCTestCase {
    /// One user on one Mac: a feed that can change, a clock that can be moved, the messages shown.
    @MainActor final class Desk {
        let prefs = Preferences(defaults: UserDefaults(suiteName: "t-\(UUID().uuidString)")!)
        let clock = TestClock(), feed = LockedCounter()
        var shown: [[String]] = []
        var works = true
        var down = false

        func check(app: String = "0.1.0", _ release: TestAppRelease?) async {
            let r = release ?? TestAppRelease()
            let lists = TestRevocations(key: r.key), feed = feed, clock = clock
            let transport = down ? UpdateTransport { _ in feed.hit("down"); throw URLError(.notConnectedToInternet) }
                : lists.transport(release == nil ? "[]" : r.feedJSON) { q in feed.hit(q.url!.absoluteString) }
            let checker = UpdateChecker(appVersion: app, bundle: BundleInfo(installer: app), transport: transport, now: { clock.now }, cacheFile: nil,
                                        flavor: .app, key: r.key.publicKey.rawRepresentation, serials: memorySerials())
            await DailyCheck(prefs: prefs, checkers: [(.app, checker)], now: { clock.now }, show: { [self] v in shown.append(v); return works }).run()
        }
    }

    func testOneRequestADayAndOneMessageAVersion() async {
        let d = Desk(), first = TestAppRelease(version: "0.2.0")
        await d.check(nil)
        XCTAssertEqual(d.shown, [])
        let requests = d.feed.count
        XCTAssertGreaterThan(requests, 0)
        d.clock.advance(23 * 3600)
        await d.check(first)
        XCTAssertEqual(d.feed.count, requests, "asked twice in one day")
        d.clock.advance(3600)
        await d.check(first)
        XCTAssertEqual(d.shown, [["0.2.0"]])
        for _ in 0..<3 { d.clock.advance(86_400); await d.check(first) }
        XCTAssertEqual(d.shown, [["0.2.0"]], "the same version came up again")
        d.clock.advance(86_400)
        await d.check(TestAppRelease(version: "0.3.0"))
        XCTAssertEqual(d.shown, [["0.2.0"], ["0.3.0"]])
    }

    func testTheSwitchStopsEveryRequest() async {
        let d = Desk()
        d.prefs.autoCheck = false
        for _ in 0..<5 { await d.check(TestAppRelease()); d.clock.advance(86_400) }
        XCTAssertEqual(d.feed.count, 0)
        XCTAssertEqual(d.shown, [])
    }

    func testAFailedCheckIsTriedAgainAfterSixHoursNotAtEveryStart() async {
        let d = Desk()
        d.down = true
        await d.check(nil)
        let once = d.feed.count
        d.clock.advance(5 * 3600)
        await d.check(nil)
        XCTAssertEqual(d.feed.count, once)
        d.clock.advance(3600)
        d.down = false
        await d.check(TestAppRelease(version: "0.2.0"))
        XCTAssertEqual(d.shown, [["0.2.0"]])
    }

    func testAMessageThatCouldNotBeShownComesAnotherDay() async {
        let d = Desk(), r = TestAppRelease(version: "0.2.0")
        d.works = false
        await d.check(r)
        d.works = true
        d.clock.advance(86_400)
        await d.check(r)
        d.clock.advance(86_400)
        await d.check(r)
        XCTAssertEqual(d.shown.count, 2)
    }

    func testAClockThatWasAheadDoesNotStopTheChecks() async {
        let d = Desk()
        d.prefs.noteCheck(at: d.clock.now.addingTimeInterval(400 * 86_400), failed: false)
        await d.check(nil)
        XCTAssertGreaterThan(d.feed.count, 0)
    }

    func testWhatTheUserSawInTheAppIsNotToldAgain() async {
        let d = Desk(), r = TestAppRelease(version: "0.2.0")
        d.prefs.tell(["app-0.2.0"])
        await d.check(r)
        XCTAssertEqual(d.shown, [])
        XCTAssertGreaterThan(d.feed.count, 0)
    }

    func testOpeningTheAppCountsAsTodaysCheck() async {
        let rig = AppUpdateTests().rig()
        XCTAssertTrue(rig.model.prefs.checkIsDue(at: rig.model.now()))
        await rig.model.checkForUpdates(manual: false)
        XCTAssertFalse(rig.model.prefs.checkIsDue(at: rig.model.now().addingTimeInterval(23 * 3600)))
        XCTAssertEqual(rig.model.offers, ["app-0.2.0"])
    }

    func testTheJobIsSetUpOnlyOnceTheAppHasChecked() async {
        let rig = AppUpdateTests().rig(), calls = Hits(), feed = rig.feed
        var j = job(calls)
        j.load = { _ in calls.add(feed.count > 0 ? "after the check" : "before the check") }
        rig.model.services?.checkJob = j
        await rig.model.launch()
        for _ in 0..<100 where calls.all.isEmpty { try? await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(calls.all, ["after the check"], "the job would ask and speak up while the app is being opened")
    }

    // MARK: the launchd job

    private func job(_ calls: Hits) -> CheckJob {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("job-\(UUID().uuidString)")
        return CheckJob(folder: dir.appendingPathComponent("LaunchAgents"), preinstalled: dir.appendingPathComponent("system.plist"),
                        load: { calls.add("load \($0["Label"] ?? "")") }, unload: { calls.add("unload \($0)") })
    }

    func testTheSwitchPutsTheJobInAndTakesItAway() throws {
        let calls = Hits(), j = job(calls)
        j.set(on: true)
        XCTAssertEqual(calls.all, ["load net.summyt.anathema.update-check"])
        let p = try XCTUnwrap(PropertyListSerialization.propertyList(from: Data(contentsOf: j.file), format: nil) as? [String: Any])
        XCTAssertEqual(p["ProgramArguments"] as? [String], ["/Applications/Anathema.app/Contents/MacOS/Anathema", "--check-updates"])
        XCTAssertNil(p["KeepAlive"], "nothing may stay running")
        j.set(on: true)
        XCTAssertEqual(calls.all.count, 1, "loaded again though nothing changed")
        j.set(on: false)
        XCTAssertFalse(FileManager.default.fileExists(atPath: j.file.path))
        XCTAssertEqual(calls.all.last, "unload net.summyt.anathema.update-check")
        j.set(on: false)
        XCTAssertEqual(calls.all.count, 2)
    }

    func testAnOldJobIsReplacedAndAPreinstalledOneIsEnough() throws {
        let calls = Hits(), j = job(calls)
        try FileManager.default.createDirectory(at: j.folder, withIntermediateDirectories: true)
        try Data("old".utf8).write(to: j.file)
        j.set(on: true)
        XCTAssertEqual(calls.all.count, 2)
        try Data("x".utf8).write(to: j.preinstalled)
        j.set(on: true)
        XCTAssertFalse(FileManager.default.fileExists(atPath: j.file.path), "two jobs would ask twice")
    }
}
