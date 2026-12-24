import CryptoKit
import XCTest
import AnathemaKit
@testable import AnathemaCompanion

final class Hits: @unchecked Sendable {
    private let lock = NSLock(); private var items: [String] = []
    func add(_ s: String) { lock.lock(); items.append(s); lock.unlock() }
    var all: [String] { lock.lock(); defer { lock.unlock() }; return items }
}

final class Box<T>: @unchecked Sendable {
    private let lock = NSLock(); private var v: T
    init(_ v: T) { self.v = v }
    var value: T { lock.lock(); defer { lock.unlock() }; return v }
    func mutate(_ f: (inout T) -> Void) { lock.lock(); f(&v); lock.unlock() }
}

/// A signed release served from memory.
final class TestRelease: @unchecked Sendable {
    let key: Curve25519.Signing.PrivateKey
    let version: String
    var served: [String: Data] = [:]
    let hits = Hits()
    var onOpen: (@Sendable (String) async -> Void)?

    init(version: String = "0.2.0", minFrom: String = "0.1.0", key: Curve25519.Signing.PrivateKey = .init()) {
        self.key = key
        self.version = version
        let loader = Data(repeating: 1, count: 70_000), kexts = Data((0..<150_000).map { UInt8($0 % 253) })
        func hex(_ d: Data) -> String { SHA256.hash(data: d).map { String(format: "%02x", $0) }.joined() }
        let manifest = Data(#"{"format":1,"version":"\#(version)","released":"2026-12-15","notes":"Fixes.","min_from":"\#(minFrom)","files":[{"name":"BOOTX64.EFI","target":"esp:EFI/BOOT/BOOTX64.EFI","sha256":"\#(hex(loader))","size":\#(loader.count),"component":"loader"},{"name":"xkc.bin","target":"esp:anathema/xkc.bin","sha256":"\#(hex(kexts))","size":\#(kexts.count),"component":"kexts"}]}"#.utf8)
        served = ["BOOTX64.EFI": loader, "xkc.bin": kexts, "manifest.json": manifest,
                  "manifest.json.sig": Data(try! key.signature(for: manifest).base64EncodedString().utf8)]
    }

    var assets: [ReleaseAsset] { served.keys.sorted().map { ReleaseAsset(name: $0, url: "https://github.com/summythq/anathema/releases/download/system-v\(version)/\($0)") } }

    var feedJSON: String {
        let a = assets.map { #"{"name":"\#($0.name)","browser_download_url":"\#($0.url)"}"# }.joined(separator: ",")
        return #"[{"tag_name":"system-v\#(version)","html_url":"https://github.com/summythq/anathema/releases/tag/system-v\#(version)","body":"b","assets":[\#(a)]}]"#
    }

    var transport: DownloadTransport {
        DownloadTransport { [self] url in
            let name = url.lastPathComponent
            hits.add(name)
            await onOpen?(name)
            guard let d = served[name] else { return (404, AsyncThrowingStream { $0.finish() }) }
            return (200, AsyncThrowingStream { c in
                var i = 0
                while i < d.count { c.yield(d.subdata(in: i..<min(d.count, i + 40_000))); i += 40_000 }
                c.finish()
            })
        }
    }
}

final class FakeHelper: UpdateHelper, @unchecked Sendable {
    private let lock = NSLock()
    private var _answer: HelperAvailability
    private(set) var prepared = 0, opened = 0
    var onPrepare: (@Sendable () -> Void)?
    init(_ a: HelperAvailability = .ready) { _answer = a }
    var answer: HelperAvailability { get { lock.lock(); defer { lock.unlock() }; return _answer } set { lock.lock(); _answer = newValue; lock.unlock() } }
    func prepare() -> HelperAvailability { lock.lock(); prepared += 1; lock.unlock(); onPrepare?(); return answer }
    func openApprovalSettings() { lock.lock(); opened += 1; lock.unlock() }
}

struct FakeRestarter: Restarter { var works: Bool; func restart() -> Bool { works } }

final class TestClock: @unchecked Sendable {
    private let lock = NSLock(); private var t = Date(timeIntervalSince1970: 1_800_000_000); private(set) var sleeps = 0
    var now: Date { lock.lock(); defer { lock.unlock() }; return t }
    func advance(_ s: TimeInterval) { lock.lock(); t = t.addingTimeInterval(s); sleeps += 1; lock.unlock() }
}

struct FixedInfo: SystemInfoProvider {
    var install: InstallInfo?
    func read() -> SystemInfo { var s = SystemInfo.empty; s.install = install; return s }
}

@MainActor
final class InstallFlowTests: XCTestCase {
    struct Rig {
        var model: CompanionModel
        var release: TestRelease
        var helper: FakeHelper
        var clock: TestClock
        var dir: URL
        var revocations: TestRevocations
        var requests: URL { dir.appendingPathComponent("requests") }
        func requestFiles() -> [URL] {
            ((try? FileManager.default.contentsOfDirectory(at: requests, includingPropertiesForKeys: nil)) ?? []).sorted { $0.lastPathComponent < $1.lastPathComponent }
        }
    }

    /// `script` is asked for the status on every poll, with the action and the time of the request.
    func rig(version: String = "0.2.0", minFrom: String = "0.1.0", install: InstallInfo? = InstallInfo(system: "0.1.0"),
             helper: FakeHelper = FakeHelper(), restart: Bool = true, onPoll: (@Sendable () async -> Void)? = nil,
             script: @escaping @Sendable (HelperAction, Date, Int) -> HelperStatus? = { a, at, n in
                 n < 2 ? HelperStatus(state: .working, action: a, step: "copy", progress: 0.4, at: at)
                       : HelperStatus(state: a == .rollback ? .rolledBack : .done, action: a, progress: 1, at: at)
             }) async -> Rig {
        let release = TestRelease(version: version, minFrom: minFrom)
        let clock = TestClock()
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("flow-\(UUID().uuidString)")
        let paths = HelperPaths(requests: dir.appendingPathComponent("requests"), status: dir.appendingPathComponent("status.json"),
                                installJSON: dir.appendingPathComponent("install.json"), preinstalledDaemon: dir.appendingPathComponent("x.plist"))
        let polls = Box(0)
        let channel = HelperChannel(paths: paths, now: { clock.now }, sleep: { await onPoll?(); clock.advance($0) },
                                    readStatus: { a, at in let n = polls.value; polls.mutate { $0 += 1 }; return script(a, at, n) })
        let services = UpdateServices(helper: helper, restarter: FakeRestarter(works: restart),
                                      stager: UpdateStager(transport: release.transport, key: release.key.publicKey.rawRepresentation),
                                      channel: channel, cacheRoot: dir.appendingPathComponent("updates"))
        let revocations = TestRevocations(key: release.key)
        let checker = UpdateChecker(appVersion: install?.system ?? "0.1.0", bundle: BundleInfo(installer: "0.1.0"),
                                    transport: revocations.transport(release.feedJSON), now: { clock.now }, cacheFile: nil, flavor: .system,
                                    key: release.key.publicKey.rawRepresentation, serials: memorySerials())
        let model = CompanionModel(appVersion: "0.1.0", provider: FixedInfo(install: install),
                                   compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                                   checker: checker, prefs: Preferences(defaults: UserDefaults(suiteName: "t-\(UUID().uuidString)")!),
                                   now: { clock.now }, services: services)
        await model.loadHardware()
        return Rig(model: model, release: release, helper: helper, clock: clock, dir: dir, revocations: revocations)
    }

    func testCheckReadsTheSignedManifestForSizeAndNotes() async {
        let r = await rig()
        await r.model.checkForUpdates(manual: true)
        guard case .available(let u) = r.model.update else { return XCTFail("\(r.model.update)") }
        XCTAssertEqual(u.version, "0.2.0")
        XCTAssertEqual(r.model.manifest?.totalSize, 220_000)
        XCTAssertEqual(r.model.manifest?.notes, "Fixes.")
        XCTAssertEqual(r.model.lastChecked, r.clock.now)
        XCTAssertEqual(r.release.hits.all, ["manifest.json", "manifest.json.sig"], "no file is downloaded before the click")
        XCTAssertEqual(r.model.install, .idle)
    }

    func testAvailableToDownloadingToVerifyingToInstallingToDone() async throws {
        let r = await rig()
        await r.model.checkForUpdates(manual: true)
        let seen = Box<[InstallPhase]>([])
        let model = r.model
        r.release.onOpen = { _ in let p = await MainActor.run { model.install }; seen.mutate { $0.append(p) } }
        await model.installUpdate()
        let phases = seen.value
        XCTAssertEqual(phases.first, .verifying, "the manifest is verified first")
        XCTAssertTrue(phases.contains(.downloading(done: 0, total: 220_000)) || phases.contains { if case .downloading = $0 { return true }; return false })
        XCTAssertEqual(model.install, .installed(version: "0.2.0"))
        XCTAssertEqual(r.helper.prepared, 1)
        // exactly one request, with the format the helper expects, pointing at the verified staging folder
        let files = r.requestFiles()
        XCTAssertEqual(files.count, 1)
        let staged = r.dir.appendingPathComponent("updates/0.2.0").path
        XCTAssertEqual(String(decoding: try Data(contentsOf: files[0]), as: UTF8.self), #"{"action":"apply","staged":"\#(staged)"}"#)
        XCTAssertTrue(FileManager.default.fileExists(atPath: staged + "/xkc.bin"))
        XCTAssertGreaterThan(r.clock.sleeps, 1, "the status was polled")
    }

    func testTheStagedFolderCarriesAListFetchedRightBeforeTheRequest() async throws {
        let r = await rig()
        await r.model.checkForUpdates(manual: true)
        let revocations = r.revocations
        // published while the files download, after the offer was made
        r.release.onOpen = { name in if name == "xkc.bin" { revocations.publish(serial: 2) } }
        await r.model.installUpdate()
        XCTAssertEqual(r.model.install, .installed(version: "0.2.0"))
        let staged = r.dir.appendingPathComponent("updates/0.2.0")
        XCTAssertEqual(try? Data(contentsOf: staged.appendingPathComponent("revoked.json")), revocations["revoked.json"])
        XCTAssertEqual(try? Data(contentsOf: staged.appendingPathComponent("revoked.json.sig")), revocations["revoked.json.sig"])
    }

    func testAnUpdateWithdrawnAfterTheOfferIsNotApplied() async {
        let r = await rig()
        await r.model.checkForUpdates(manual: true)
        r.revocations.publish(serial: 2, system: ["0.2.0"])
        await r.model.installUpdate()
        guard case .failed(let f) = r.model.install else { return XCTFail("\(r.model.install)") }
        XCTAssertEqual(f.message, "This update was withdrawn.")
        XCTAssertEqual(r.requestFiles().count, 0)
        XCTAssertEqual(r.model.update, .unchecked, "the offer is gone")
        await r.model.tryAgain()
        XCTAssertEqual(r.model.update, .upToDate)
    }

    func testWithoutTheListNothingIsApplied() async {
        let r = await rig()
        await r.model.checkForUpdates(manual: true)
        r.revocations.take()
        await r.model.installUpdate()
        guard case .failed(let f) = r.model.install else { return XCTFail("\(r.model.install)") }
        XCTAssertEqual(f.message, "Anathema could not check whether this update was withdrawn. Try again later.")
        XCTAssertEqual(r.requestFiles().count, 0)
        await r.model.checkForUpdates(manual: true)
        XCTAssertEqual(r.model.update, .couldNotCheck)
    }

    func testInstallingShowsTheHelpersStepAndProgress() async {
        let seen = Box<[InstallPhase]>([])
        let holder = Box<CompanionModel?>(nil)
        let r = await rig(onPoll: {
            let p = await MainActor.run { holder.value?.install }
            if let p { seen.mutate { $0.append(p) } }
        }, script: { a, at, n in
            n < 3 ? HelperStatus(state: .working, action: a, step: n == 0 ? "copy" : "swap", progress: n == 0 ? 0.25 : 0.8, at: at)
                  : HelperStatus(state: .done, action: a, progress: 1, at: at)
        })
        holder.mutate { $0 = r.model }
        await r.model.checkForUpdates(manual: true)
        await r.model.installUpdate()
        XCTAssertTrue(seen.value.contains(.installing(step: "copy", progress: 0.25)), "\(seen.value)")
        XCTAssertTrue(seen.value.contains(.installing(step: "swap", progress: 0.8)))
        XCTAssertEqual(r.model.install, .installed(version: "0.2.0"))
    }

    func testABadFileStopsBeforeAnyRequestIsWritten() async {
        let r = await rig()
        r.release.served["xkc.bin"]![10] ^= 1
        await r.model.checkForUpdates(manual: true)
        await r.model.installUpdate()
        guard case .failed(let f) = r.model.install else { return XCTFail("\(r.model.install)") }
        XCTAssertTrue(f.message.contains("did not match"), f.message)
        XCTAssertTrue(f.details.contains("xkc.bin"))
        XCTAssertEqual(f.retry, .apply)
        XCTAssertEqual(r.requestFiles().count, 0, "the helper never heard about it")
    }

    func testABadSignatureIsShownAtCheckTimeAndNothingElseIsDownloaded() async {
        let r = await rig()
        r.release.served["manifest.json.sig"] = Data(Data(count: 64).base64EncodedString().utf8)
        await r.model.checkForUpdates(manual: true)
        guard case .failed(let f) = r.model.install else { return XCTFail("\(r.model.install)") }
        XCTAssertTrue(f.message.contains("could not be verified"))
        XCTAssertNil(r.model.manifest)
        XCTAssertEqual(r.release.hits.all, ["manifest.json", "manifest.json.sig"])
        // a launch check stays quiet about it
        let q = await rig()
        q.release.served["manifest.json.sig"] = Data("%%".utf8)
        await q.model.checkForUpdates(manual: false)
        XCTAssertEqual(q.model.install, .idle)
    }

    func testAnUpdateThatNeedsANewerSystemFirstSaysSo() async {
        let r = await rig(minFrom: "0.1.5")
        await r.model.checkForUpdates(manual: true)
        guard case .failed(let f) = r.model.install else { return XCTFail("\(r.model.install)") }
        XCTAssertEqual(f.message, "This update needs Anathema 0.1.5 or newer first.")
    }

    func testApprovalIsAskedForFirstAndInstallingContinuesAfterwards() async {
        let helper = FakeHelper(.needsApproval)
        let r = await rig(helper: helper)
        await r.model.checkForUpdates(manual: true)
        await r.model.installUpdate()
        XCTAssertEqual(r.model.install, .needsApproval)
        XCTAssertEqual(r.release.hits.all, ["manifest.json", "manifest.json.sig"], "nothing is downloaded before the helper is approved")
        r.model.openApprovalSettings()
        XCTAssertEqual(helper.opened, 1)
        helper.answer = .ready
        await r.model.installUpdate()
        XCTAssertEqual(r.model.install, .installed(version: "0.2.0"))
    }

    func testAMissingHelperIsAPlainFailure() async {
        let r = await rig(helper: FakeHelper(.unavailable("not found")))
        await r.model.checkForUpdates(manual: true)
        await r.model.installUpdate()
        guard case .failed(let f) = r.model.install else { return XCTFail("\(r.model.install)") }
        XCTAssertEqual(f.details, "not found")
        XCTAssertEqual(f.message, "Anathema could not start the update.")
    }

    func testTheHelperFailingShowsItsMessageUnderDetailsAndTryAgainWorks() async {
        let attempts = Box(0)
        let r = await rig(script: { a, at, _ in
            attempts.value == 0
                ? HelperStatus(state: .failed, action: a, message: "ESP is full", step: "copy", progress: 0.4, at: at)
                : HelperStatus(state: .done, action: a, progress: 1, at: at)
        })
        await r.model.checkForUpdates(manual: true)
        await r.model.installUpdate()
        guard case .failed(let f) = r.model.install else { return XCTFail("\(r.model.install)") }
        XCTAssertEqual(f.message, "ESP is full", "the helper's reason is the main text")
        XCTAssertEqual(f.todo, "If it keeps happening, tell us in Report.")
        XCTAssertTrue(f.details.contains("ESP is full") && f.details.contains("step: copy"), f.details)
        attempts.mutate { $0 += 1 }
        await r.model.tryAgain()
        XCTAssertEqual(r.model.install, .installed(version: "0.2.0"))
        XCTAssertEqual(r.requestFiles().count, 2, "a second request for the second attempt")
    }

    func testNoAnswerFromTheHelperTimesOutWithAClearMessage() async {
        let r = await rig(script: { _, _, _ in nil })
        await r.model.checkForUpdates(manual: true)
        await r.model.installUpdate()
        guard case .failed(let f) = r.model.install else { return XCTFail("\(r.model.install)") }
        XCTAssertEqual(f.message, "Anathema could not start the update.")
        XCTAssertGreaterThanOrEqual(r.clock.sleeps, 1200)
    }

    func testAnOldStatusFromAnEarlierJobIsNotTakenForThisOne() async {
        let r = await rig(script: { a, at, n in
            n < 3 ? HelperStatus(state: .done, action: a, progress: 1, at: at.addingTimeInterval(-86_400))
                  : HelperStatus(state: .done, action: a, progress: 1, at: at)
        })
        await r.model.checkForUpdates(manual: true)
        await r.model.installUpdate()
        XCTAssertEqual(r.model.install, .installed(version: "0.2.0"))
        XCTAssertGreaterThanOrEqual(r.clock.sleeps, 3)
    }

    func testUndoSendsARollbackRequestAndShowsTheSameProgress() async throws {
        let withPrevious = InstallInfo(system: "0.2.0", previous: .init(system: "0.1.0"))
        let r = await rig(install: withPrevious)
        XCTAssertTrue(r.model.canUndo)
        XCTAssertEqual(r.model.undoVersion, "0.1.0 or 0.1.1")
        await r.model.undoLastUpdate()
        XCTAssertEqual(r.model.install, .rolledBack)
        let files = r.requestFiles()
        XCTAssertEqual(files.count, 1)
        XCTAssertEqual(String(decoding: try Data(contentsOf: files[0]), as: UTF8.self), #"{"action":"rollback"}"#)
        XCTAssertEqual(r.helper.prepared, 1)
    }

    func testUndoFailureOffersTryAgainForTheUndo() async {
        let r = await rig(install: InstallInfo(system: "0.2.0", previous: .init(system: "0.1.0")),
                          script: { a, at, _ in HelperStatus(state: .failed, action: a, message: "no .prev", step: "swap", at: at) })
        await r.model.undoLastUpdate()
        guard case .failed(let f) = r.model.install else { return XCTFail("\(r.model.install)") }
        XCTAssertEqual(f.retry, .rollback)
        XCTAssertEqual(f.message, "no .prev")
        XCTAssertEqual(CompanionModel.helperFailure(HelperStatus(state: .failed), retry: .rollback).message,
                       "The previous version could not be put back.", "when the helper gives no reason")
    }

    func testUndoOnlyExistsWhenThereIsSomethingToUndo() async {
        let none = await rig(install: InstallInfo(system: "0.1.0"))
        XCTAssertFalse(none.model.canUndo)
        let no = await rig(install: nil)
        XCTAssertFalse(no.model.canUndo)
        let some = await rig(install: InstallInfo(system: "0.2.0", previous: .init(system: "0.1.0")))
        some.model.install = .verifying
        XCTAssertFalse(some.model.canUndo, "not while something else is running")
    }

    func testRestartAsksMacOSAndSaysSoWhenItRefuses() async {
        let ok = await rig(restart: true)
        ok.model.restartNow(); XCTAssertFalse(ok.model.restartFailed)
        let no = await rig(restart: false)
        no.model.restartNow(); XCTAssertTrue(no.model.restartFailed)
    }

    func testAnUpdateCannotStartWhileOneIsRunning() async {
        let r = await rig()
        await r.model.checkForUpdates(manual: true)
        r.model.install = .downloading(done: 1, total: 2)
        await r.model.installUpdate()
        XCTAssertEqual(r.model.install, .downloading(done: 1, total: 2))
        XCTAssertEqual(r.helper.prepared, 0)
    }
}

@MainActor
final class MockAndDashboardTests: XCTestCase {
    func defaults() -> UserDefaults { UserDefaults(suiteName: "t-\(UUID().uuidString)")! }

    func testEveryMockVariantExists() {
        for name in ["none", "available", "fail", "installing", "installed", "failed", "undo"] { XCTAssertNotNil(MockUpdateVariant(rawValue: name), name) }
        let m = CompanionBuild.make(mock: .installing, defaults: defaults()); XCTAssertEqual(m.install, .installing(step: "copy", progress: 0.55))
        let i = CompanionBuild.make(mock: .installed, defaults: defaults()); XCTAssertEqual(i.install, .installed(version: "1.1.0"))
        let f = CompanionBuild.make(mock: .failed, defaults: defaults()); XCTAssertEqual(f.install, .failed(MockUpdates.sampleFailure))
        XCTAssertEqual(CompanionBuild.make(mock: .available, defaults: defaults()).install, .idle)
    }

    func testMockModeRunsTheWholePipelineWithItsOwnKey() async throws {
        let m = CompanionBuild.make(mock: .available, defaults: defaults())
        await m.loadHardware()
        await m.checkForUpdates(manual: true)
        XCTAssertEqual(m.manifest?.totalSize, 3_580_000)
        await m.installUpdate()
        XCTAssertEqual(m.install, .installed(version: "1.1.0"))
    }

    func testMockUndoVariantOffersTheUndo() async {
        let m = CompanionBuild.make(mock: .undo, defaults: defaults())
        await m.loadHardware()
        XCTAssertTrue(m.canUndo)
        let normal = CompanionBuild.make(mock: .available, defaults: defaults())
        await normal.loadHardware()
        XCTAssertFalse(normal.canUndo)
    }

    func testTheRealBuildAsksTheOverrideFeedAndTakesItsVersionFromInstallJSON() async throws {
        let d = defaults()
        d.set("http://10.0.2.2:8000/releases.json", forKey: SystemUpdate.feedOverrideKey)
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("real-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let paths = HelperPaths(requests: dir.appendingPathComponent("r"), status: dir.appendingPathComponent("s"),
                                installJSON: dir.appendingPathComponent("install.json"), preinstalledDaemon: dir.appendingPathComponent("p"))
        try Data(#"{"format":1,"system":"0.5.0","build":"abc1234","built":"2026-12-14","components":{"loader":"0.5.0","kexts":"0.4.0"},"previous":null,"updated":null}"#.utf8).write(to: paths.installJSON)
        let seen = Hits()
        let feed = #"[{"tag_name":"system-v0.5.0","html_url":"http://10.0.2.2:8000/x","assets":[]}]"#
        let m = CompanionBuild.make(mock: nil, defaults: d, network: UpdateTransport { r in seen.add(r.url!.absoluteString); return (Data(feed.utf8), 200) },
                                    version: "9.9.9", paths: paths)
        await m.loadHardware()
        await m.checkForUpdates(manual: true)
        XCTAssertEqual(seen.all, Array(repeating: "http://10.0.2.2:8000/releases.json", count: 2), "the system and the app check")
        XCTAssertEqual(m.update, .upToDate, "0.5.0 is installed, whatever the app's own version says")
        XCTAssertEqual(m.info.install?.system, "0.5.0")
        XCTAssertEqual(m.info.loader, "0.5.0"); XCTAssertEqual(m.info.drivers, "0.4.0")
    }

    func testDashboardRowsWithAndWithoutInstallJSON() {
        var info = MockSystemInfo(hasPrevious: true).read()
        let rows = info.versionRows(locale: Locale(identifier: "en_US"))
        XCTAssertEqual(rows.map(\.title), ["System", "Loader", "Drivers", "macOS", "Last update"])
        XCTAssertEqual(rows[0].value, "1.0.0 (a1b2c3d)")
        XCTAssertEqual(rows[1].value, "1.2.0"); XCTAssertEqual(rows[2].value, "2026.12.1")
        XCTAssertEqual(rows[3].value, "27.3 (27D5105a)")
        XCTAssertEqual(rows[4].value, "December 15, 2026")
        XCTAssertEqual(MockSystemInfo().read().versionRows().last?.value, "Not updated yet")
        info.install = nil
        XCTAssertEqual(info.versionRows().map(\.title), ["Startup", "Drivers", "System files"], "the bundle facts as before")
    }

    func testTheRealReaderPrefersInstallJSONAndFallsBackToTheBundle() throws {
        let f = FileManager.default.temporaryDirectory.appendingPathComponent("install-\(UUID().uuidString).json")
        try Data(#"{"format":1,"system":"0.2.0","build":"zzz","components":{"loader":"L","kexts":"K"},"previous":null,"updated":null}"#.utf8).write(to: f)
        let bundle = BundleFacts(loader: "bl", drivers: "bd", core: "bc")
        let with = RealSystemInfo(bundle: bundle, installFile: f).read()
        XCTAssertEqual(with.install?.system, "0.2.0"); XCTAssertEqual(with.loader, "L"); XCTAssertEqual(with.drivers, "K"); XCTAssertEqual(with.core, "bc")
        let without = RealSystemInfo(bundle: bundle, installFile: f.appendingPathExtension("missing")).read()
        XCTAssertNil(without.install); XCTAssertEqual(without.loader, "bl"); XCTAssertEqual(without.drivers, "bd")
    }

    func testPlainWords() {
        XCTAssertEqual(UpdateText.step("copy"), "Copying the files")
        XCTAssertEqual(UpdateText.step(nil), "Working")
        XCTAssertEqual(UpdateText.released("2026-12-15", locale: Locale(identifier: "en_US")), "December 15, 2026")
        XCTAssertEqual(UpdateText.released("soon"), "soon")
    }

    func testTheInfoPlistAllowsLocalNetworkingOnly() throws {
        let plist = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Info.plist")
        let d = try XCTUnwrap(NSDictionary(contentsOf: plist))
        let ats = try XCTUnwrap(d["NSAppTransportSecurity"] as? [String: Any])
        XCTAssertEqual(ats["NSAllowsLocalNetworking"] as? Bool, true)
        XCTAssertNil(ats["NSAllowsArbitraryLoads"])
    }

    func testTheLaunchDaemonPlistIsWhatTheHelperExpects() throws {
        let plist = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("LaunchDaemons/net.summyt.anathema.updater.plist")
        let d = try XCTUnwrap(NSDictionary(contentsOf: plist) as? [String: Any])
        XCTAssertEqual(d["Label"] as? String, "net.summyt.anathema.updater")
        // never from inside /Applications, which admins can write to
        XCTAssertNil(d["BundleProgram"])
        XCTAssertEqual(d["ProgramArguments"] as? [String], ["/Library/Anathema/anathema-update-helper"])
        XCTAssertEqual(HelperPaths.system.installedHelper.path, "/Library/Anathema/anathema-update-helper")
        XCTAssertEqual(d["AssociatedBundleIdentifiers"] as? [String], ["net.summyt.anathema"])
        XCTAssertEqual(d["QueueDirectories"] as? [String], ["/Library/Anathema/Updates/requests"])
        XCTAssertEqual(d["RunAtLoad"] as? Bool, true)
        XCTAssertEqual(d["StandardErrorPath"] as? String, "/Library/Logs/Anathema/updater.err")
    }
}

/// A release that needs an earlier one first must not hide that earlier one.
final class InBetweenUpdateTests: XCTestCase {
    private func offered(installed: String, _ releases: [TestRelease], key: Curve25519.Signing.PrivateKey) async -> String? {
        let one = releases.map { String($0.feedJSON.dropFirst().dropLast()) }.joined(separator: ",")
        let revocations = TestRevocations(key: key).transport("[\(one)]")
        let transport = UpdateTransport { r in
            let url = r.url!
            if let release = releases.first(where: { url.path.contains("/system-v\($0.version)/") }) {
                guard let d = release.served[url.lastPathComponent] else { return (Data(), 404) }
                return (d, 200)
            }
            return try await revocations.get(r)
        }
        let checker = UpdateChecker(appVersion: installed, bundle: BundleInfo(installer: installed), transport: transport, cacheFile: nil,
                                    flavor: .system, key: key.publicKey.rawRepresentation, serials: memorySerials())
        return await checker.check()?.version
    }

    func testTheUpdateThatFitsIsOffered() async {
        let key = Curve25519.Signing.PrivateKey()
        let two = TestRelease(version: "0.2.0", minFrom: "0.1.0", key: key)
        let three = TestRelease(version: "0.3.0", minFrom: "0.2.0", key: key)
        let first = await offered(installed: "0.1.0", [two, three], key: key)
        XCTAssertEqual(first, "0.2.0")
        let second = await offered(installed: "0.2.0", [two, three], key: key)
        XCTAssertEqual(second, "0.3.0")
        let none = await offered(installed: "0.3.0", [two, three], key: key)
        XCTAssertNil(none)
        // nothing in between: the newest, and installing it says what it needs
        let alone = await offered(installed: "0.1.0", [three], key: key)
        XCTAssertEqual(alone, "0.3.0")
    }

    func testAManifestWithoutAGoodSignatureDecidesNothing() async {
        let key = Curve25519.Signing.PrivateKey()
        let two = TestRelease(version: "0.2.0", minFrom: "0.1.0", key: key)
        let forged = TestRelease(version: "0.3.0", minFrom: "0.2.0")
        let v = await offered(installed: "0.1.0", [two, forged], key: key)
        XCTAssertEqual(v, "0.3.0", "as before: the check when installing refuses it")
    }
}
