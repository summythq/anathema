import AppKit
import CryptoKit
import XCTest
import AnathemaKit
import AnathemaUI
@testable import AnathemaCompanion

/// A signed app release served from memory, next to a system release in the same feed.
final class TestAppRelease: @unchecked Sendable {
    let key = Curve25519.Signing.PrivateKey()
    let version: String
    var served: [String: Data] = [:]
    let hits = Hits()

    init(version: String = "0.2.0", kind: String? = "app", minFrom: String = "0.1.0") {
        self.version = version
        let tar = Data((0..<120_000).map { UInt8($0 % 251) })
        let sha = SHA256.hash(data: tar).map { String(format: "%02x", $0) }.joined()
        let k = kind.map { #""kind":"\#($0)","# } ?? ""
        let manifest = Data(#"{"format":1,\#(k)"version":"\#(version)","released":"2026-12-16","notes":"App fixes.","min_from":"\#(minFrom)","files":[{"name":"Anathema.app.tar","target":"app:Anathema.app","component":"app","sha256":"\#(sha)","size":\#(tar.count)}]}"#.utf8)
        served = ["Anathema.app.tar": tar, "manifest.json": manifest,
                  "manifest.json.sig": Data(try! key.signature(for: manifest).base64EncodedString().utf8)]
    }

    var feedJSON: String {
        let a = served.keys.sorted().map { #"{"name":"\#($0)","browser_download_url":"https://github.com/summythq/anathema/releases/download/app-v\#(version)/\#($0)"}"# }.joined(separator: ",")
        return #"[{"tag_name":"system-v7.0.0","html_url":"https://github.com/summythq/anathema/releases/tag/system-v7.0.0","assets":[]},"#
            + #"{"tag_name":"app-v\#(version)","html_url":"https://github.com/summythq/anathema/releases/tag/app-v\#(version)","body":"App fixes.","assets":[\#(a)]}]"#
    }

    var transport: DownloadTransport {
        DownloadTransport { [self] url in
            hits.add(url.lastPathComponent)
            guard let d = served[url.lastPathComponent] else { return (404, AsyncThrowingStream { $0.finish() }) }
            return (200, AsyncThrowingStream { c in c.yield(d); c.finish() })
        }
    }
}

struct FakeSwitcher: AppSwitcher {
    var works = true
    let calls = Hits()
    func openNewInstance() async -> Bool { calls.add("open"); return works }
    @MainActor func quit() { calls.add("quit") }
}

@MainActor
final class AppUpdateTests: XCTestCase {
    struct Rig {
        var model: CompanionModel
        var release: TestAppRelease
        var helper: FakeHelper
        var switcher: FakeSwitcher
        var feed: LockedCounter
        var dir: URL
        var revocations: TestRevocations
        var requests: URL { dir.appendingPathComponent("requests") }
        func requestFiles() -> [URL] {
            ((try? FileManager.default.contentsOfDirectory(at: requests, includingPropertiesForKeys: nil, options: .skipsHiddenFiles)) ?? [])
        }
    }

    func paths(_ dir: URL) -> HelperPaths {
        HelperPaths(requests: dir.appendingPathComponent("requests"), status: dir.appendingPathComponent("status.json"),
                    installJSON: dir.appendingPathComponent("install.json"), preinstalledDaemon: dir.appendingPathComponent("x.plist"))
    }

    func rig(app: String = "0.1.0", release: TestAppRelease = TestAppRelease(), helper: FakeHelper = FakeHelper(),
             switcher: FakeSwitcher = FakeSwitcher(), autoCheck: Bool = true,
             script: @escaping @Sendable (Date, Int) -> HelperStatus? = { at, n in
                 n < 2 ? HelperStatus(state: .working, action: .applyApp, step: "write", progress: 0.4, at: at)
                       : HelperStatus(state: .relaunch, action: .applyApp, progress: 1, at: at)
             },
             wait: (@Sendable (TimeInterval) async -> Void)? = nil) -> Rig {
        let clock = TestClock()
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("app-\(UUID().uuidString)")
        let polls = Box(0)
        let channel = HelperChannel(paths: paths(dir), now: { clock.now }, sleep: { clock.advance($0) },
                                    readStatus: { _, at in let n = polls.value; polls.mutate { $0 += 1 }; return script(at, n) })
        var services = UpdateServices(helper: helper, restarter: FakeRestarter(works: true),
                                      stager: UpdateStager(transport: release.transport, key: release.key.publicKey.rawRepresentation),
                                      channel: channel, cacheRoot: dir.appendingPathComponent("updates"))
        services.app = switcher
        if let wait { services.wait = wait }
        let feed = LockedCounter(), revocations = TestRevocations(key: release.key)
        let checker = UpdateChecker(appVersion: app, bundle: BundleInfo(installer: app),
                                    transport: revocations.transport(release.feedJSON) { r in feed.hit(r.url!.absoluteString) },
                                    now: { clock.now }, cacheFile: nil, flavor: .app,
                                    key: release.key.publicKey.rawRepresentation, serials: memorySerials())
        let defaults = UserDefaults(suiteName: "t-\(UUID().uuidString)")!
        defaults.set(autoCheck, forKey: Preferences.autoCheckKey)
        let model = CompanionModel(appVersion: app, provider: FixedInfo(install: InstallInfo(system: "9.0.0")),
                                   compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                                   checker: nil, appChecker: checker, prefs: Preferences(defaults: defaults),
                                   now: { clock.now }, services: services)
        return Rig(model: model, release: release, helper: helper, switcher: switcher, feed: feed, dir: dir, revocations: revocations)
    }

    // MARK: releases and manifests

    func testAppAndSystemTagsAreNeverMistakenForEachOther() {
        let releases = ["system-v9.0.0", "app-v0.2.0", "installer-v8.0.0", "app-v0.1.5"].map { Release(tag: $0, page: "p") }
        XCTAssertEqual(UpdateLogic.newest(releases, prefix: UpdateFlavor.app.tagPrefix)?.release.tag, "app-v0.2.0")
        XCTAssertEqual(UpdateLogic.newest(releases, prefix: UpdateFlavor.system.tagPrefix)?.release.tag, "system-v9.0.0")
        XCTAssertNil(SemVer(tag: "app-v1.0.0", prefix: "system-v"))
        XCTAssertNil(SemVer(tag: "system-v1.0.0", prefix: "app-v"))
    }

    func testTheManifestRulesMirrorTheHelpers() throws {
        let sha = String(repeating: "0", count: 64)
        let file = #"{"name":"Anathema.app.tar","target":"app:Anathema.app","component":"app","sha256":"\#(sha)","size":10}"#
        func parse(_ kind: String, _ files: String) throws -> UpdateManifest {
            try ManifestRules.parse(Data(#"{"format":1,\#(kind)"version":"0.2.0","files":[\#(files)]}"#.utf8))
        }
        let app = #""kind":"app","#
        XCTAssertEqual(try parse(app, file).kind, "app")
        let system = #"{"name":"xkc.bin","target":"esp:anathema/xkc.bin","component":"kexts","sha256":"\#(sha)","size":10}"#
        XCTAssertNil(try parse("", system).kind)
        XCTAssertNil(try parse(#""kind":null,"#, system).kind)
        for (kind, files) in [
            ("", file), (app, system), (app, file + "," + file), (app, ""),
            (app, file.replacingOccurrences(of: "Anathema.app.tar", with: "Other.tar")),
            (app, file.replacingOccurrences(of: "app:Anathema.app", with: "app:Other.app")),
            (app, file.replacingOccurrences(of: #""component":"app""#, with: #""component":"other""#)),
            ("", system.replacingOccurrences(of: "kexts", with: "app")),
            (#""kind":"system","#, system), (#""kind":"","#, file), (#""kind":1,"#, file),
        ] {
            XCTAssertThrowsError(try parse(kind, files), "\(kind) \(files)")
        }
    }

    // MARK: checking

    func testAWithdrawnAppVersionIsNeitherOfferedNorApplied() async {
        let r = rig()
        r.revocations.publish(serial: 2, app: ["0.2.0"])
        await r.model.checkForAppUpdate(manual: true)
        XCTAssertEqual(r.model.appStatus, .upToDate)

        let q = rig()
        await q.model.checkForAppUpdate(manual: true)
        q.revocations.publish(serial: 2, app: ["0.2.0"])
        await q.model.installAppUpdate()
        guard case .failed(let f) = q.model.appInstall else { return XCTFail("\(q.model.appInstall)") }
        XCTAssertEqual(f.message, "This update was withdrawn.")
        XCTAssertEqual(q.requestFiles().count, 0)
        XCTAssertEqual(q.model.appStatus, .unchecked)
    }

    func testAnAppUpdateNeedsTheListAndCarriesIt() async throws {
        let r = rig()
        await r.model.checkForAppUpdate(manual: true)
        r.revocations.take()
        await r.model.installAppUpdate()
        guard case .failed(let f) = r.model.appInstall else { return XCTFail("\(r.model.appInstall)") }
        XCTAssertEqual(f.message, "Anathema could not check whether this update was withdrawn. Try again later.")
        XCTAssertEqual(r.requestFiles().count, 0)

        r.revocations.publish(serial: 1)
        await r.model.tryAppUpdateAgain()
        let staged = r.dir.appendingPathComponent("updates/app-0.2.0")
        XCTAssertEqual(try? Data(contentsOf: staged.appendingPathComponent("revoked.json")), r.revocations["revoked.json"])
        XCTAssertEqual(try? Data(contentsOf: staged.appendingPathComponent("revoked.json.sig")), r.revocations["revoked.json.sig"])
        XCTAssertEqual(r.requestFiles().count, 1)
    }

    func testTheHelpersRefusalOfAWithdrawnAppIsTheMainText() async {
        for why in ["This update was withdrawn.", "Anathema could not check whether this update was withdrawn. Try again later."] {
            let r = rig(script: { at, _ in HelperStatus(state: .failed, action: .applyApp, message: why, progress: 0, at: at) })
            await r.model.checkForAppUpdate(manual: true)
            await r.model.installAppUpdate()
            guard case .failed(let f) = r.model.appInstall else { return XCTFail("\(r.model.appInstall)") }
            XCTAssertEqual(f.message, why)
        }
    }

    func testTheCheckOffersTheNewestAppReleaseAndDownloadsNothing() async {
        let r = rig()
        await r.model.checkForAppUpdate(manual: true)
        guard case .available(let u) = r.model.appStatus else { return XCTFail("\(r.model.appStatus)") }
        XCTAssertEqual(u.version, "0.2.0")
        XCTAssertEqual(u.notes, "App fixes.")
        XCTAssertEqual(r.release.hits.all, [], "nothing is downloaded before the button")
    }

    func testLaunchRespectsTheSwitch() async {
        let off = rig(autoCheck: false)
        await off.model.launch()
        XCTAssertEqual(off.feed.count, 0)
        XCTAssertEqual(off.model.appStatus, .unchecked)
        let on = rig()
        await on.model.launch()
        XCTAssertEqual(on.feed.count, 1)
        guard case .available = on.model.appStatus else { return XCTFail("\(on.model.appStatus)") }
    }

    func testCheckNowAlsoChecksTheApp() async {
        let r = rig(app: "0.2.0")
        await r.model.checkForUpdates(manual: true)
        XCTAssertEqual(r.model.appStatus, .upToDate, "the system release does not count for the app")
    }

    // MARK: installing

    func testDownloadVerifyRequestThenOpenTheNewAppAndQuit() async throws {
        let r = rig()
        await r.model.checkForAppUpdate(manual: true)
        await r.model.installAppUpdate()
        XCTAssertEqual(r.model.appInstall, .relaunching)
        XCTAssertEqual(r.switcher.calls.all, ["open", "quit"])
        XCTAssertEqual(r.helper.prepared, 1)
        let files = r.requestFiles()
        XCTAssertEqual(files.count, 1)
        let staged = r.dir.appendingPathComponent("updates/app-0.2.0").path
        XCTAssertEqual(String(decoding: try Data(contentsOf: files[0]), as: UTF8.self), #"{"action":"apply-app","staged":"\#(staged)"}"#)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: staged).sorted(), ["Anathema.app.tar", "manifest.json", "manifest.json.sig", "revoked.json", "revoked.json.sig"])
    }

    func testAFailedStatusShowsItsMessageAndTheAppStays() async {
        let r = rig(script: { at, _ in HelperStatus(state: .failed, action: .applyApp, message: "The new app failed its self check.", at: at) })
        await r.model.checkForAppUpdate(manual: true)
        await r.model.installAppUpdate()
        guard case .failed(let f) = r.model.appInstall else { return XCTFail("\(r.model.appInstall)") }
        XCTAssertEqual(f.message, "The app could not be updated.")
        XCTAssertTrue(f.details.contains("self check"), f.details)
        XCTAssertEqual(r.switcher.calls.all, [])
    }

    func testAnOldSystemStatusIsNotTakenForTheApp() async {
        let r = rig(script: { at, n in
            n < 2 ? HelperStatus(state: .done, action: .apply, progress: 1, at: at) : HelperStatus(state: .relaunch, action: .applyApp, at: at)
        })
        await r.model.checkForAppUpdate(manual: true)
        await r.model.installAppUpdate()
        XCTAssertEqual(r.model.appInstall, .relaunching)
    }

    func testIfTheNewAppCannotBeOpenedThisOneStaysAndSaysSo() async {
        let r = rig(switcher: FakeSwitcher(works: false))
        await r.model.checkForAppUpdate(manual: true)
        await r.model.installAppUpdate()
        guard case .failed(let f) = r.model.appInstall else { return XCTFail("\(r.model.appInstall)") }
        XCTAssertEqual(f.message, "The new version of the app could not be opened.")
        XCTAssertEqual(f.todo, "Your previous version will be put back in about two minutes.")
        XCTAssertEqual(r.switcher.calls.all, ["open"], "no quit")
    }

    func testNoSecondTryWhileTheHelperIsPuttingTheAppBack() async {
        let waited = Box<[TimeInterval]>([])
        let gate = AsyncStream<Void>.makeStream()
        let r = rig(switcher: FakeSwitcher(works: false), wait: { s in
            waited.mutate { $0.append(s) }
            for await _ in gate.stream {}
        })
        await r.model.checkForAppUpdate(manual: true)
        await r.model.installAppUpdate()
        XCTAssertTrue(r.model.appRetryHeld)
        let failed = r.model.appInstall
        await r.model.tryAppUpdateAgain()
        await r.model.checkForUpdates(manual: true)
        await r.model.installAppUpdate()
        XCTAssertEqual(r.model.appInstall, failed)
        XCTAssertEqual(r.requestFiles().count, 1)
        gate.continuation.finish()
        for _ in 0..<200 where r.model.appRetryHeld { try? await Task.sleep(nanoseconds: 5_000_000) }
        XCTAssertFalse(r.model.appRetryHeld)
        XCTAssertEqual(waited.value, [120])
    }

    // MARK: what happened while the app was closed

    nonisolated static let boot = Date(timeIntervalSince1970: 1_800_000_000)

    /// Launches with this status.json, as `runs` separate starts of the app. Automatic checks are off.
    func launched(_ status: String, install: InstallInfo = InstallInfo(system: "0.1.0"), runs: Int = 1) async throws -> [CompanionModel] {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("note-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try Data(status.utf8).write(to: dir.appendingPathComponent("status.json"))
        var services = UpdateServices(helper: FakeHelper(), restarter: FakeRestarter(works: true), stager: UpdateStager(),
                                      channel: HelperChannel(paths: paths(dir)), cacheRoot: dir)
        services.bootTime = { Self.boot }
        let suite = "t-\(UUID().uuidString)"
        var models: [CompanionModel] = []
        for _ in 0..<runs {
            let defaults = UserDefaults(suiteName: suite)!
            defaults.set(false, forKey: Preferences.autoCheckKey)
            let m = CompanionModel(appVersion: "0.1.0", provider: FixedInfo(install: install),
                                   compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                                   checker: nil, prefs: Preferences(defaults: defaults), services: services)
            await m.launch()
            models.append(m)
        }
        return models
    }

    func statusJSON(_ state: String, _ action: String, _ version: String, _ message: String, after: TimeInterval = 60) -> String {
        #"{"state":"\#(state)","action":"\#(action)","version":"\#(version)","message":"\#(message)","at":"\#(RFC3339.string(Self.boot.addingTimeInterval(after)))"}"#
    }

    func testAnAppThatDidNotStartIsToldOnce() async throws {
        let m = try await launched(statusJSON("failed", "apply-app", "0.2.0", "The new version of the app did not start, so the previous one was put back."), runs: 2)
        XCTAssertEqual(m[0].section, .updates)
        XCTAssertEqual(m[0].notice, "The app was not updated. Version 0.2.0 did not start, so your previous version was put back.")
        XCTAssertEqual(m[1].section, .thisMac)
        XCTAssertNil(m[1].notice)
    }

    func testAnyOtherAppFailureShowsTheHelpersWords() async throws {
        for message in ["The app update was interrupted, so nothing was changed.",
                        "The new version of the app did not start, and the previous one could not be put back."] {
            let m = try await launched(statusJSON("failed", "apply-app", "0.2.0", message))
            XCTAssertEqual(m[0].notice, message)
        }
    }

    func testASystemUpdateTheLoaderUndidIsTold() async throws {
        let m = try await launched(statusJSON("rolled-back", "rollback", "0.2.0", "Update 0.2.0 did not start, so Anathema went back to 0.1.0."), runs: 2)
        XCTAssertEqual(m[0].section, .updates)
        XCTAssertEqual(m[0].notice, "The last update did not start, so Anathema went back to version 0.1.0 or 0.1.1.")
        XCTAssertNil(m[1].notice)
        let undo = try await launched(statusJSON("rolled-back", "rollback", "0.1.0", "Went back to version 0.1.0. Restart to use it."))
        XCTAssertNil(undo[0].notice, "an undo the user asked for")
        XCTAssertEqual(undo[0].section, .thisMac)
    }

    func testAFinishedUpdateStillAsksForTheRestart() async throws {
        let m = try await launched(statusJSON("done", "apply", "0.2.0", "Update 0.2.0 is installed. Restart to use it."), runs: 2)
        XCTAssertEqual(m.map(\.install), [.installed(version: "0.2.0"), .installed(version: "0.2.0")])
        let restarted = try await launched(statusJSON("done", "apply", "0.2.0", "x", after: -60))
        XCTAssertEqual(restarted[0].install, .idle)
        let app = try await launched(statusJSON("done", "apply-app", "0.2.0", "x"))
        XCTAssertEqual(app[0].install, .idle)
        XCTAssertNotNil(UpdateServices.systemBootTime())
    }

    func testClosingTheWindowDoesNotQuitDuringAnUpdate() {
        let r = rig()
        AppContext.model = r.model
        let delegate = AppDelegate()
        func quits() -> Bool { delegate.applicationShouldTerminateAfterLastWindowClosed(NSApplication.shared) }
        XCTAssertTrue(quits())
        r.model.install = .verifying
        XCTAssertFalse(quits())
        r.model.install = .idle
        r.model.appInstall = .relaunching
        XCTAssertFalse(quits())
    }

    func testTheMarkerIsWrittenOnlyOnceTheFirstScreenHasLoaded() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("mark-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir.appendingPathComponent("requests"), withIntermediateDirectories: true)
        try Data(#"{"version":"0.2.0"}"#.utf8).write(to: dir.appendingPathComponent("app-pending.json"))
        let marker = dir.appendingPathComponent("requests/.launched")
        struct Watching: SystemInfoProvider {
            var marker: URL
            var early: Box<Bool>
            func read() -> SystemInfo { early.mutate { $0 = FileManager.default.fileExists(atPath: marker.path) }; return .empty }
        }
        let early = Box(true)
        let services = UpdateServices(helper: FakeHelper(), restarter: FakeRestarter(works: true), stager: UpdateStager(),
                                      channel: HelperChannel(paths: paths(dir)), cacheRoot: dir)
        let m = CompanionModel(appVersion: "0.2.0", provider: Watching(marker: marker, early: early),
                               compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                               checker: nil, prefs: Preferences(defaults: UserDefaults(suiteName: "t-\(UUID().uuidString)")!), services: services)
        await m.launch()
        XCTAssertFalse(early.value, "not before the screen is there")
        XCTAssertTrue(FileManager.default.fileExists(atPath: marker.path))
    }

    func testABadDownloadOrAWrongKindNeverReachesTheHelper() async {
        let tampered = TestAppRelease()
        tampered.served["Anathema.app.tar"]![5] ^= 1
        for release in [tampered, TestAppRelease(kind: nil), TestAppRelease(minFrom: "0.1.5")] {
            let r = rig(release: release)
            await r.model.checkForAppUpdate(manual: true)
            await r.model.installAppUpdate()
            guard case .failed = r.model.appInstall else { XCTFail("\(r.model.appInstall)"); continue }
            XCTAssertEqual(r.requestFiles().count, 0)
        }
    }

    func testApprovalIsAskedForBeforeAnythingIsDownloaded() async {
        let r = rig(helper: FakeHelper(.needsApproval))
        await r.model.checkForAppUpdate(manual: true)
        await r.model.installAppUpdate()
        XCTAssertEqual(r.model.appInstall, .needsApproval)
        XCTAssertEqual(r.release.hits.all, [])
        r.helper.answer = .ready
        await r.model.installAppUpdate()
        XCTAssertEqual(r.model.appInstall, .relaunching)
    }

    func testOnlyOneUpdateRunsAtATime() async {
        let r = rig()
        await r.model.checkForAppUpdate(manual: true)
        r.model.install = .verifying
        await r.model.installAppUpdate()
        XCTAssertEqual(r.model.appInstall, .idle)
        XCTAssertEqual(r.helper.prepared, 0)
        r.model.install = .idle
        r.model.appInstall = .verifying
        r.model.update = .available(AvailableUpdate(version: "9.1.0", page: URL(string: "https://github.com/x")!, assetName: "a", assetURL: nil, sumsURL: nil))
        await r.model.installUpdate()
        XCTAssertEqual(r.model.install, .idle)
        XCTAssertEqual(r.helper.prepared, 0)
    }

    // MARK: the new app says it started

    func testLaunchWritesTheMarkerWhenThePendingUpdateIsThisVersion() async throws {
        for (pending, expected) in [(#"{"version":"0.2.0","previous":"0.1.0"}"#, "0.2.0" as String?),
                                    (#"{"version":"0.3.0","previous":"0.1.0"}"#, nil), ("junk", nil), (nil, nil)] {
            let r = rig(app: "0.2.0", autoCheck: false)
            try FileManager.default.createDirectory(at: r.requests, withIntermediateDirectories: true)
            if let pending { try Data(pending.utf8).write(to: r.dir.appendingPathComponent("app-pending.json")) }
            await r.model.launch()
            let marker = try? String(contentsOf: r.requests.appendingPathComponent(".launched"), encoding: .utf8)
            XCTAssertEqual(marker, expected, pending ?? "no file")
            XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: r.requests.path), expected == nil ? [] : [".launched"])
        }
    }

    func testTheSystemPathsAreTheHelpers() {
        XCTAssertEqual(HelperPaths.system.appPending.path, "/Library/Anathema/Updates/app-pending.json")
        XCTAssertEqual(HelperPaths.system.launchedMarker.path, "/Library/Anathema/Updates/requests/.launched")
    }

    func testAServiceWhoseHelperIsNotInstalledIsNeverRegistered() {
        let missing = FileManager.default.temporaryDirectory.appendingPathComponent("missing-\(UUID().uuidString)")
        XCTAssertEqual(SMAppServiceHelper(preinstalled: missing, installed: missing).prepare(),
                       .unavailable("the installer service is not installed on this Mac"))
    }

    func testTheSelfCheckFindsTheBundledFontsAndData() {
        XCTAssertTrue(SelfCheck.run())
        XCTAssertTrue(AppFonts.allLoaded)
    }

    func testTheRealBuildKeepsTheTwoChecksApart() async {
        let feed = TestAppRelease(version: "1.5.0").feedJSON
        let m = CompanionBuild.make(mock: nil, defaults: UserDefaults(suiteName: "t-\(UUID().uuidString)")!,
                                    network: UpdateTransport { _ in (Data(feed.utf8), 200) }, version: "1.0.0",
                                    paths: paths(FileManager.default.temporaryDirectory.appendingPathComponent("none-\(UUID().uuidString)")))
        XCTAssertEqual(m.appChecker?.flavor, .app)
        XCTAssertEqual(m.checker?.flavor, .system)
        XCTAssertNotEqual(m.appChecker?.cacheFile, m.checker?.cacheFile)
    }

    /// The helper takes programs only beside a kext collection (crates/anathema-update/src/manifest.rs): the same here.
    func testSystemProgramsNeedAKextCollection() throws {
        let sha = String(repeating: "a", count: 64)
        func file(_ name: String, _ target: String, _ component: String) -> String {
            #"{"name":"\#(name)","target":"\#(target)","component":"\#(component)","sha256":"\#(sha)","size":10}"#
        }
        func parse(_ files: String..., kind: String = "") throws -> Int {
            try ManifestRules.parse(Data(#"{"format":1,\#(kind)"version":"0.3.0","files":[\#(files.joined(separator: ","))]}"#.utf8)).files.count
        }
        let collection = file("xkc.bin", "esp:anathema/xkc.bin", "kexts")
        XCTAssertEqual(try parse(collection, file("programs.tar", "programs:programs.tar", "programs")), 2)
        XCTAssertThrowsError(try parse(file("programs.tar", "programs:programs.tar", "programs")))
        XCTAssertThrowsError(try parse(collection, file("programs.tar", "programs:programs.tar", "other")))
        XCTAssertThrowsError(try parse(collection, file("other.tar", "programs:programs.tar", "programs")))
        XCTAssertThrowsError(try parse(collection, file("other.bin", "esp:anathema/other.bin", "programs")))
    }
}
