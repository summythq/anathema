import XCTest
import AnathemaKit
@testable import AnathemaCompanion

private struct PlantedProbe: HardwareProbe {
    func snapshot(info: SystemInfo, appVersion: String) -> PCSnapshot {
        MockHardwareProbe().snapshot(info: info, appVersion: appVersion)
    }
    func identity() -> Scrubber { Planted.identity }
}

private func unpack(_ zip: URL) throws -> [String: String] {
    let out = zip.deletingLastPathComponent().appendingPathComponent("unpacked-\(UUID())")
    let p = Process()
    p.executableURL = URL(fileURLWithPath: "/usr/bin/ditto")
    p.arguments = ["-x", "-k", zip.path, out.path]
    try p.run()
    p.waitUntilExit()
    XCTAssertEqual(p.terminationStatus, 0, "the zip is damaged")
    var files: [String: String] = [:]
    for name in FileManager.default.subpaths(atPath: out.path) ?? [] {
        if let text = try? String(contentsOf: out.appendingPathComponent(name), encoding: .utf8) { files[name] = text }
    }
    return files
}

private func temporary(_ name: String) throws -> URL {
    let u = FileManager.default.temporaryDirectory.appendingPathComponent("\(name)-\(UUID())")
    try FileManager.default.createDirectory(at: u, withIntermediateDirectories: true)
    return u
}

final class ZipTests: XCTestCase {
    func testAZipUnpacksToWhatWentIn() throws {
        let dir = try temporary("zip")
        let long = String(repeating: "the same line again\n", count: 5000)
        let zip = dir.appendingPathComponent("a.zip")
        try Zip.make([("one.txt", Data("hi".utf8)), ("crash-reports/é two.ips", Data(long.utf8)), ("empty.txt", Data())], date: Date()).write(to: zip)
        let got = try unpack(zip)
        XCTAssertEqual(got["one.txt"], "hi")
        XCTAssertEqual(got["empty.txt"], "")
        XCTAssertEqual(got.first { $0.key.hasSuffix("two.ips") }?.value, long)
        XCTAssertEqual(Zip.crc32(Data("123456789".utf8)), 0xcbf4_3926)
        XCTAssertLessThan(try Data(contentsOf: zip).count, 2000, "long files are packed")
    }
}

@MainActor
final class LogCollectionTests: XCTestCase {
    /// Made-up logs and crash reports full of personal values go through the real request, clean and zip code.
    func testNoPersonalValueGetsIntoTheZip() async throws {
        let root = try temporary("root")
        let updates = root.appendingPathComponent("Updates")
        let paths = HelperPaths(requests: updates.appendingPathComponent("requests"), status: updates.appendingPathComponent("status.json"),
                                installJSON: root.appendingPathComponent("install.json"), preinstalledDaemon: root.appendingPathComponent("none"))
        let logs = updates.appendingPathComponent("logs")
        // The pretend helper: answers the first time the app waits.
        let channel = HelperChannel(paths: paths, sleep: { _ in
            guard let request = try? FileManager.default.contentsOfDirectory(atPath: paths.requests.path).first(where: { !$0.hasPrefix(".") }) else { return }
            try? FileManager.default.createDirectory(at: logs, withIntermediateDirectories: true)
            try? Data(Planted.lines.utf8).write(to: logs.appendingPathComponent("boot.log"))
            try? Data(Planted.lines.utf8).write(to: logs.appendingPathComponent("installer.log"))
            try? Data(#"{"request":"\#(request)","files":["boot.log","installer.log"],"read":true}"#.utf8).write(to: logs.appendingPathComponent("index.json"))
        })
        var services = MockUpdates.services()
        services.channel = channel

        let crashes = try temporary("crash")
        try Data(Planted.lines.utf8).write(to: crashes.appendingPathComponent("Kernel_2026-12-21-090113_Janes-Mac-Pro.panic"))
        try Data(Planted.lines.replacingOccurrences(of: "/", with: "\\/").utf8).write(to: crashes.appendingPathComponent("jdoe-2026-12-21-090113.ips"))

        let desktop = try temporary("desk")
        var shown: [URL] = []
        let model = CompanionModel(appVersion: "1.0.0", provider: MockSystemInfo(),
                                   compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                                   checker: nil, prefs: Preferences(defaults: UserDefaults(suiteName: "t-\(UUID())")!),
                                   reveal: { shown.append($0) }, desktop: desktop, services: services, probe: PlantedProbe())
        model.crashFolders = [crashes]
        await model.loadHardware()
        await model.collectLogs()

        let bundle = try XCTUnwrap(model.logSheet?.bundle)
        XCTAssertEqual(bundle.items.map(\.name).sorted(), ["crash-reports/Kernel_2026-12-21-090113.panic", "crash-reports/[name]-2026-12-21-090113.ips",
                                                           "hardware-report.txt", "install-log.txt", "start-log.txt"])
        XCTAssertEqual(bundle.missing, [])
        XCTAssertTrue(try FileManager.default.contentsOfDirectory(atPath: desktop.path).isEmpty, "nothing is saved before the button")
        XCTAssertTrue(try FileManager.default.contentsOfDirectory(atPath: logs.path).isEmpty, "the helper's copies are removed")

        model.saveLogs()
        let zip = try XCTUnwrap(shown.first)
        let files = try unpack(zip)
        XCTAssertEqual(files.count, 5)
        for (name, text) in files {
            ScrubberTests().assertNothingPlanted(text + "\n" + name)
        }
        for item in bundle.items {
            XCTAssertEqual(files[item.name], item.text, "what was shown is what was saved")
        }
    }

    func testWithNoAnswerFromTheHelperTheListSaysWhatIsMissing() async throws {
        let root = try temporary("root")
        let paths = HelperPaths(requests: root.appendingPathComponent("requests"), status: root.appendingPathComponent("status.json"),
                                installJSON: root.appendingPathComponent("install.json"), preinstalledDaemon: root.appendingPathComponent("none"))
        let system = await SystemLogs(channel: HelperChannel(paths: paths), timeout: 0).fetch()
        XCTAssertNil(system)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: paths.requests.path), [], "the request is taken back")
        let bundle = LogBundle.make(report: "r", system: system, crashes: [root.appendingPathComponent("gone.ips")], scrubber: Scrubber())
        XCTAssertEqual(bundle.missing, ["The start log could not be read. Update the app in Updates, then try again.",
                                        "The install log could not be read. Update the app in Updates, then try again.", "1 crash report could not be read."])
        XCTAssertEqual(LogBundle.make(report: "r", system: [:], crashes: [], scrubber: Scrubber()).missing,
                       ["The start log is not on this PC.", "The install log is not on this PC.", "There are no crash reports from the last seven days."])
    }
}
