import XCTest
import AnathemaKit
import AnathemaUI
@testable import AnathemaCompanion

private func le(_ v: UInt32) -> Data { Data([UInt8(v & 0xff), UInt8((v >> 8) & 0xff), UInt8((v >> 16) & 0xff), UInt8((v >> 24) & 0xff)]) }

private func dev(_ vendor: UInt32, _ device: UInt32, cls: UInt32, model: String? = nil) -> [String: Any] {
    var d: [String: Any] = ["vendor-id": le(vendor), "device-id": le(device), "class-code": le(cls)]
    if let model { d["model"] = Data((model + "\0").utf8) }
    return d
}

@MainActor
final class HardwareParsingTests: XCTestCase {
    /// A made-up registry dump in the shape IOKit returns: little endian Data for ids.
    let fixture: [[String: Any]] = [
        dev(0x8086, 0x153a, cls: 0x020000, model: "Ethernet Connection I217-LM"),
        dev(0x8086, 0x0412, cls: 0x030000),
        dev(0x8086, 0x8c20, cls: 0x040300),
        dev(0x8086, 0x8c31, cls: 0x0c0330),
        dev(0x8086, 0x2822, cls: 0x010400),
        dev(0x8086, 0x8c10, cls: 0x060400),            // a PCI bridge: not a part we show
        dev(0x8086, 0x153a, cls: 0x020000),            // the same device seen twice
        ["vendor-id": "not data", "device-id": le(1)],   // garbage is skipped
        ["device-id": le(1)],
    ]

    func testLittleEndianIds() {
        XCTAssertEqual(HardwareParsing.littleEndian(Data([0x86, 0x80, 0, 0])), 0x8086)
        XCTAssertEqual(HardwareParsing.littleEndian(Data([0x00, 0x03, 0x02, 0x00])), 0x020300)
        XCTAssertNil(HardwareParsing.littleEndian(Data([1])))
        XCTAssertNil(HardwareParsing.littleEndian("x"))
    }

    func testParsingTheFixture() {
        let devices = HardwareParsing.parse(fixture)
        XCTAssertEqual(devices.map(\.id), ["8086:153a", "8086:0412", "8086:8c20", "8086:8c31", "8086:2822", "8086:8c10"])
        XCTAssertEqual(devices[0].classCode, 0x020000)
        XCTAssertEqual(devices[0].model, "Ethernet Connection I217-LM")
        XCTAssertEqual(devices[3].classCode, 0x0c0330)
    }

    func testClassesMapToTheInstallersItems() {
        XCTAssertEqual(HardwareParsing.item(forClass: 0x010601), "storage")
        XCTAssertEqual(HardwareParsing.item(forClass: 0x020000), "network")
        XCTAssertEqual(HardwareParsing.item(forClass: 0x030000), "gpu")
        XCTAssertEqual(HardwareParsing.item(forClass: 0x040300), "audio")
        XCTAssertNil(HardwareParsing.item(forClass: 0x040100), "other multimedia is not audio")
        XCTAssertEqual(HardwareParsing.item(forClass: 0x0c0330), "usb")
        XCTAssertNil(HardwareParsing.item(forClass: 0x0c0500), "SMBus is not USB")
        XCTAssertNil(HardwareParsing.item(forClass: 0x060400))
    }

    func testPartsAreNamedAndOrderedLikeTheInstaller() {
        let parts = HardwareParsing.order([CheckResult(item: "cpu", name: "CPU", status: .unknown, detail: "")]
                                          + HardwareParsing.parts(devices: HardwareParsing.parse(fixture)))
        XCTAssertEqual(parts.map(\.item), ["cpu", "storage", "network", "gpu", "audio", "usb"])
        XCTAssertEqual(parts[2].name, "Ethernet Connection I217-LM [8086:153a]")
        XCTAssertEqual(parts[3].name, "Intel graphics [8086:0412]")
        // ids in the names are what the database lookup reads
        XCTAssertEqual(HwdbVerdicts.pciID(in: parts[3].name)?.device, 0x0412)
    }

    func testVerdictsComeFromTheBundledDatabaseWithVerbatimNotes() async throws {
        let model = CompanionBuild.make(mock: .current, defaults: UserDefaults(suiteName: "t-\(UUID())")!)
        await model.loadHardware()
        XCTAssertNotNil(model.compat, "the bundled database loads with no network")
        let rows = model.rows
        XCTAssertEqual(rows.first?.item, "cpu")
        XCTAssertEqual(rows.first?.verdict, .works)
        let net = try XCTUnwrap(rows.first { $0.item == "network" })
        XCTAssertEqual(net.part?.note, net.detail, "the note is shown as the database wrote it")
        XCTAssertTrue(net.technical.contains { $0.hasPrefix("Device ID:") }, "ids sit under Details")
        XCTAssertFalse(net.displayName.contains("["))
    }

    func testSummaryText() async {
        let model = CompanionBuild.make(mock: .current, defaults: UserDefaults(suiteName: "t-\(UUID())")!)
        await model.loadHardware()
        let text = model.hardwareText
        XCTAssertTrue(text.hasPrefix("Anathema 1.0.0, macOS 27.3 (27D5105a)\nApp 1.0.0, build a1b2c3d\n"))
        XCTAssertTrue(text.contains("Loader 1.2.0, drivers 2026.12.1, core files 0.9.0"))
        XCTAssertTrue(text.contains("Network: Intel I217-LM, "))
        XCTAssertTrue(text.contains("    Device ID: 8086:153a"))
    }

    /// The 0.1.0 and 0.1.1 installers both wrote "0.1.0" with the same build. The app says so instead of guessing, the
    /// report keeps the system's and the app's versions apart, and the update check still compares what is written.
    func testAnInstallThatSaysZeroOneZero() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("v-\(UUID())")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let file = dir.appendingPathComponent("install.json")
        let written = #"{"format":1,"system":"0.1.0","build":"61c68a2f","built":"2026-12-23","components":{"loader":"0.1.0","kexts":"0.1.0"},"previous":null,"updated":null}"#
        try Data(written.utf8).write(to: file)
        let paths = HelperPaths(requests: dir.appendingPathComponent("requests"), status: dir.appendingPathComponent("status.json"),
                                installJSON: file, preinstalledDaemon: dir.appendingPathComponent("none"))
        let model = CompanionBuild.make(mock: nil, defaults: UserDefaults(suiteName: "t-\(UUID())")!,
                                        network: UpdateTransport { _ in throw URLError(.notConnectedToInternet) }, version: "0.2.0", paths: paths)
        await model.loadHardware()
        XCTAssertEqual(model.info.install?.systemText, "0.1.0 or 0.1.1 (61c68a2f)")
        XCTAssertEqual(model.info.versionRows().first { $0.title == "Drivers" }?.value, "0.1.0 or 0.1.1")
        let report = model.hardwareText.split(separator: "\n")
        XCTAssertTrue(report[0].hasPrefix("Anathema 0.1.0 or 0.1.1, macOS "), String(report[0]))
        XCTAssertEqual(String(report[1]), "App 0.2.0, build 61c68a2f")
        XCTAssertEqual(model.checker?.appVersion, "0.1.0", "the update check compares with what install.json says")
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), written)
        XCTAssertEqual(InstallInfo.shown("0.1.2"), "0.1.2")
    }

    func testBundleFactsReadTheVersionsOrSayUnknown() {
        let f = BundleFacts.parse(Data(#"{"installer":"1.0.0","core":"c9","assets":"a3","loader":"L1"}"#.utf8))
        XCTAssertEqual(f, BundleFacts(loader: "L1", drivers: "a3", core: "c9"))
        XCTAssertEqual(BundleFacts.parse(Data("garbage".utf8)), BundleFacts())
        XCTAssertEqual(BundleFacts.parse(nil).core, "unknown")
        XCTAssertEqual(BundleFacts.parse(Data(#"{"drivers":"d1","assets":"a1"}"#.utf8)).drivers, "d1")
    }

    func testTheRealReaderRunsAndOnlyKeepsIds() {
        let raw = Native.pciProperties()
        for e in raw { XCTAssertTrue(Set(e.keys).isSubset(of: ["vendor-id", "device-id", "class-code", "model"]), "\(e.keys)") }
        for d in HardwareParsing.parse(raw) { XCTAssertEqual(d.id.count, 9) }
        XCTAssertNotNil(Native.sysctlString("kern.osversion"))
        XCTAssertNotNil(Native.sysctlString("kern.osproductversion"))
        XCTAssertGreaterThan(Native.sysctlInt64("hw.memsize") ?? 0, 0)
    }
}

@MainActor
final class IssueURLTests: XCTestCase {
    func model() async -> CompanionModel {
        let m = CompanionBuild.make(mock: .current, defaults: UserDefaults(suiteName: "t-\(UUID())")!)
        await m.loadHardware()
        return m
    }

    func testProblemIssueGoesToTheMainRepoWithVersionsAndHardware() async throws {
        let m = await model()
        let url = IssueURLs.problem(appVersion: m.appVersion, info: m.info, rows: m.rows)
        XCTAssertTrue(url.absoluteString.hasPrefix("https://github.com/summythq/anathema/issues/new?title="))
        let comps = try XCTUnwrap(URLComponents(url: url, resolvingAgainstBaseURL: false))
        let body = try XCTUnwrap(comps.queryItems?.first { $0.name == "body" }?.value)
        XCTAssertTrue(body.contains("Anathema 1.0.0, macOS 27.3 (27D5105a)"))
        XCTAssertTrue(body.contains("Intel HD Graphics 4600"))
        XCTAssertTrue(body.contains("8086:0412"))
    }

    func testHardwareIssueGoesToTheHwdbRepoWithTheParts() async throws {
        let m = await model()
        let model = CompanionModel(appVersion: "1.0.0", provider: MockSystemInfo(), compatProvider: m.compatProvider, checker: nil,
                                   prefs: m.prefs)
        await model.loadHardware()
        let s = model.hardwareIssueURL.absoluteString
        XCTAssertTrue(s.hasPrefix("https://github.com/summythq/anathema-hwdb/issues/new?template=hardware-report.md"))
        let body = try XCTUnwrap(URLComponents(string: s)?.queryItems?.first { $0.name == "body" }?.value)
        XCTAssertTrue(body.contains("8086:153a"))
        XCTAssertTrue(body.contains("Intel(R) Core(TM) i5-4570"))
        XCTAssertTrue(body.contains("Dell OptiPlex 9020"))
    }

    func testReportOpensTheBrowserWhenThereIsOne() async {
        let m = await model()
        var opened: [URL] = []
        m.openPage(m.problemURL, hasBrowser: { _ in true }) { url, done in opened.append(url); done(true) }
        XCTAssertEqual(opened, [m.problemURL])
        XCTAssertNil(m.unopenedLink)
    }

    func testReportShowsTheLinkWhenNoBrowserCanOpenIt() async {
        let m = await model()
        m.openPage(m.problemURL, hasBrowser: { _ in false }) { _, _ in XCTFail("nothing to open it with") }
        XCTAssertEqual(m.unopenedLink, m.problemURL)
        // a browser that is there but refuses is the same to the user
        m.openPage(m.hardwareIssueURL, hasBrowser: { _ in true }) { _, done in done(false) }
        await linkShown(m)
        XCTAssertEqual(m.unopenedLink, m.hardwareIssueURL)
        m.openPage(m.problemURL, hasBrowser: { _ in true }) { _, done in done(true) }
        XCTAssertNil(m.unopenedLink)
    }

    // the system answers on a queue of its own; 0.1.3 quit there because our closure was main-actor code
    func testReportTakesTheBrowsersAnswerOffTheMainActor() async {
        let m = await model()
        m.openPage(m.problemURL, hasBrowser: { _ in true }) { _, done in Task.detached { done(false) } }
        await linkShown(m)
        XCTAssertEqual(m.unopenedLink, m.problemURL)
    }

    private func linkShown(_ m: CompanionModel) async {
        for _ in 0..<500 where m.unopenedLink == nil { try? await Task.sleep(for: .milliseconds(10)) }
    }

    func testLinksAreTheFiveWeAnnounced() {
        XCTAssertEqual(Links.all.map(\.title), ["Discord", "Website", "GitHub", "Release notes", "FAQ"])
        XCTAssertEqual(Links.site.absoluteString, "https://anathema.summyt.net")
        XCTAssertEqual(Links.github.absoluteString, "https://github.com/summythq/anathema")
        XCTAssertEqual(Links.releaseNotes.absoluteString, "https://github.com/summythq/anathema/releases")
        XCTAssertEqual(Links.faq.absoluteString, "https://github.com/summythq/anathema/blob/main/FAQ.md")
        XCTAssertEqual(Links.discord.absoluteString, "https://discord.gg/ZSQxYC8RT7")
        for l in Links.all { XCTAssertEqual(l.url.scheme, "https") }
    }
}

@MainActor
final class UpdateBehaviourTests: XCTestCase {
    func defaults() -> UserDefaults { UserDefaults(suiteName: "t-\(UUID().uuidString)")! }

    func testSwitchIsOnByDefaultAndPersists() {
        let d = defaults()
        XCTAssertTrue(Preferences(defaults: d).autoCheck)
        let m = CompanionBuild.make(mock: .current, defaults: d)
        XCTAssertTrue(m.autoCheck)
        m.autoCheck = false
        XCTAssertFalse(Preferences(defaults: d).autoCheck)
        let again = CompanionBuild.make(mock: .current, defaults: d)
        XCTAssertFalse(again.autoCheck, "remembered on the next launch")
        again.autoCheck = true
        XCTAssertTrue(Preferences(defaults: d).autoCheck)
    }

    func testLaunchChecksOnlyWhenTheSwitchIsOn() async {
        let on = CompanionBuild.make(mock: .available, defaults: defaults())
        await on.launch()
        if case .available(let u) = on.update { XCTAssertEqual(u.version, "1.1.0") } else { XCTFail("\(on.update)") }

        let d = defaults(); Preferences(defaults: d).autoCheck = false
        let off = CompanionBuild.make(mock: .available, defaults: d)
        await off.launch()
        XCTAssertEqual(off.update, .unchecked, "nothing was asked")
        await off.checkForUpdates(manual: true)
        if case .available = off.update {} else { XCTFail("Check now always works") }
    }

    func testDecisionsWithTheSystemPrefix() async {
        let none = CompanionBuild.make(mock: .current, defaults: defaults())
        await none.checkForUpdates(manual: true)
        XCTAssertEqual(none.update, .upToDate)
        let avail = CompanionBuild.make(mock: .available, defaults: defaults())
        await avail.checkForUpdates(manual: true)
        XCTAssertNotNil({ if case .available(let u) = avail.update { return u } else { return nil } }())
        // an installer release is not a system update
        let json = #"[{"tag_name":"installer-v9.0.0","html_url":"https://github.com/summythq/anathema/releases/tag/installer-v9.0.0"}]"#
        let checker = UpdateChecker(appVersion: "1.0.0", bundle: BundleInfo(installer: "1.0.0"),
                                    transport: UpdateTransport { _ in (Data(json.utf8), 200) }, cacheFile: nil, flavor: .system)
        let o = await checker.outcome()
        XCTAssertEqual(o, .upToDate)
    }

    func testAutomaticFailuresAreSilentAndManualOnesSayTheyFailed() async {
        let m = CompanionBuild.make(mock: .fail, defaults: defaults())
        await m.launch()
        XCTAssertEqual(m.update, .unchecked)
        await m.checkForUpdates(manual: true)
        XCTAssertEqual(m.update, .couldNotCheck)
    }

    func testOpenReleasePageUsesTheReleasesPage() async {
        let m = CompanionBuild.make(mock: .available, defaults: defaults())
        XCTAssertEqual(m.releasePageURL, Links.releaseNotes, "nothing found yet: the plain releases page")
        await m.checkForUpdates(manual: true)
        XCTAssertEqual(m.releasePageURL.absoluteString, "https://github.com/summythq/anathema/releases/tag/system-v1.1.0")
    }

    func testMockModeNeverTouchesTheRealNetwork() async {
        let calls = LockedCounter()
        let boom = UpdateTransport { _ in calls.hit(); XCTFail("network used in mock mode"); throw URLError(.cannotConnectToHost) }
        for variant in [MockUpdateVariant.current, .available, .fail] {
            let m = CompanionBuild.make(mock: variant, defaults: defaults(), network: boom)
            await m.launch()
            await m.checkForUpdates(manual: true)
            await m.collectLogs()
        }
        XCTAssertEqual(calls.count, 0)
    }

    func testTheRealBuildUsesTheNetworkTransportItWasGivenOnlyForTheUpdateCheck() async {
        let seen = LockedCounter()
        let t = UpdateTransport { req in seen.hit(req.url?.absoluteString ?? ""); return (Data("[]".utf8), 200) }
        let m = CompanionBuild.make(mock: nil, defaults: defaults(), network: t, version: "1.0.0")
        await m.loadHardware()
        XCTAssertEqual(seen.count, 0, "reading the hardware and the database sends nothing")
        await m.checkForUpdates(manual: true)
        XCTAssertEqual(seen.log, Array(repeating: "https://api.github.com/repos/summythq/anathema/releases?per_page=100", count: 2), "the system and the app check")
    }
}

final class LockedCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [String] = []
    func hit(_ s: String = "") { lock.lock(); items.append(s); lock.unlock() }
    var count: Int { lock.lock(); defer { lock.unlock() }; return items.count }
    var log: [String] { lock.lock(); defer { lock.unlock() }; return items }
}

@MainActor
final class RulesTests: XCTestCase {
    /// The companion is fully native: none of these may appear anywhere in its sources.
    func testNoForbiddenPatternsInTheSources() throws {
        let sources = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources")
        let forbidden: [(String, String)] = [
            ("WKWebView", "WKWebView"), ("import WebKit", "import WebKit"), ("Process(", #"(?<![A-Za-z])Process\("#), ("NSTask", "NSTask"),
            ("posix_spawn", "posix_spawn"), ("system(", #"(?<![A-Za-z_.])system\("#), ("/usr/bin/", "/usr/bin/"),
        ]
        var checked = 0
        let files = FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil)!.compactMap { $0 as? URL }.filter { $0.pathExtension == "swift" }
        XCTAssertGreaterThan(files.count, 8, "found the sources")
        for f in files {
            let text = try String(contentsOf: f, encoding: .utf8)
            checked += 1
            for (label, pattern) in forbidden {
                let re = try NSRegularExpression(pattern: pattern)
                let hit = re.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) != nil
                XCTAssertFalse(hit, "\(f.lastPathComponent) contains \(label)")
            }
        }
        XCTAssertEqual(checked, files.count)
    }

    /// The companion uses Observation only. The old Combine based wrappers must not come back.
    func testNoObservableObjectWrappersInTheSources() throws {
        let sources = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources")
        let old = ["ObservableObject", "@Published", "@StateObject", "@ObservedObject", "@EnvironmentObject", "import Combine"]
        let files = FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil)!.compactMap { $0 as? URL }.filter { $0.pathExtension == "swift" }
        XCTAssertGreaterThan(files.count, 8, "found the sources")
        for f in files {
            let text = try String(contentsOf: f, encoding: .utf8)
            for word in old { XCTAssertFalse(text.contains(word), "\(f.lastPathComponent) uses \(word)") }
        }
        XCTAssertTrue(try String(contentsOf: sources.appendingPathComponent("AnathemaCompanion/Model.swift"), encoding: .utf8).contains("@Observable"))
    }

    func testTheScannerWouldCatchAHit() throws {
        let re = try NSRegularExpression(pattern: #"(?<![A-Za-z])Process\("#)
        XCTAssertNotNil(re.firstMatch(in: "let p = Process()", range: NSRange(location: 0, length: 17)))
        XCTAssertNil(re.firstMatch(in: "ProcessInfo.processInfo", range: NSRange(location: 0, length: 23)))
    }

    func testEveryTextColourStillReachesFourPointFive() {
        func lum(_ h: UInt32) -> Double {
            func c(_ s: UInt32) -> Double { let v = Double((h >> s) & 0xff) / 255; return v <= 0.03928 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4) }
            return 0.2126 * c(16) + 0.7152 * c(8) + 0.0722 * c(0)
        }
        for p in Theme.textPairs {
            let a = lum(p.text), b = lum(p.background)
            XCTAssertGreaterThanOrEqual((max(a, b) + 0.05) / (min(a, b) + 0.05), 4.5, p.name)
        }
    }

    func testTheSections() {
        XCTAssertEqual(Pane.all.map(\.title), ["This Mac", "What works", "Known problems", "Updates", "Report", "Links"])
        XCTAssertEqual(Set(Pane.all.map(\.id)).count, Pane.all.count, "each page has its own id")
    }
}
