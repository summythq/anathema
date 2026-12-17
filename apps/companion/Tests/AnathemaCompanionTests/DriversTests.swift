import CryptoKit
import XCTest
import AnathemaKit
@testable import AnathemaCompanion

/// A signed drivers release, or a system release that names a macOS build, served from memory.
final class SignedRelease: @unchecked Sendable {
    let key = Curve25519.Signing.PrivateKey()
    let tag: String
    var served: [String: Data] = [:]
    let hits = Hits()

    private init(tag: String, manifest: String, files: [String: Data]) {
        self.tag = tag
        served = files
        let raw = Data(manifest.utf8)
        served["manifest.json"] = raw
        served["manifest.json.sig"] = Data(try! key.signature(for: raw).base64EncodedString().utf8)
    }

    static func hex(_ d: Data) -> String { SHA256.hash(data: d).map { String(format: "%02x", $0) }.joined() }

    static func drivers(version: String = "1.0.0") -> SignedRelease {
        let files = ["Net.kext.tar": Data(repeating: 3, count: 3000), "Other.kext.tar": Data(repeating: 4, count: 100)]
        func entry(_ n: String, _ match: String) -> String {
            #"{"name":"\#(n)","target":"esp:anathema/drivers/\#(n)","component":"kexts","sha256":"\#(hex(files[n]!))","size":\#(files[n]!.count),"match":\#(match)}"#
        }
        let manifest = #"{"format":1,"kind":"drivers","version":"\#(version)","files":[\#(entry("Net.kext.tar", #"{"pci":[{"vendor":"10ec","device":"8125"}]}"#)),\#(entry("Other.kext.tar", #"{"acpi":["XXXX0000"]}"#))]}"#
        return SignedRelease(tag: "drivers-v\(version)", manifest: manifest, files: files)
    }

    static func system(build: String) -> SignedRelease {
        let data = Data(repeating: 1, count: 1000)
        let manifest = #"{"format":1,"version":"0.2.0","macos":{"version":"27.3","build":"\#(build)"},"files":[{"name":"xkc.bin","target":"esp:anathema/xkc.bin","component":"kexts","sha256":"\#(hex(data))","size":1000}]}"#
        return SignedRelease(tag: "system-v0.2.0", manifest: manifest, files: ["xkc.bin": data])
    }

    var feedJSON: String {
        let a = served.keys.sorted().map { #"{"name":"\#($0)","browser_download_url":"https://github.com/summythq/anathema/releases/download/\#(tag)/\#($0)"}"# }.joined(separator: ",")
        return #"[{"tag_name":"\#(tag)","html_url":"https://github.com/summythq/anathema/releases/tag/\#(tag)","assets":[\#(a)]}]"#
    }

    var transport: DownloadTransport {
        DownloadTransport { [self] url in
            hits.add(url.lastPathComponent)
            guard let d = served[url.lastPathComponent] else { return (404, AsyncThrowingStream { $0.finish() }) }
            return (200, AsyncThrowingStream { c in c.yield(d); c.finish() })
        }
    }
}

struct FakeInstaller: InstallerOpener {
    var isAvailable = true
    let calls = Hits()
    func open() async -> Bool { calls.add("open"); return isAvailable }
}

final class DriverMatchingTests: XCTestCase {
    let hardware = HardwareSnapshot(pci: [.init(vendor: "10ec", device: "8125", subsystem: "1043:87d7")],
                                    usb: [.init(vendor: "0bda", product: "8153")], acpi: ["PNP0C50"],
                                    cpuVendor: "AuthenticAMD", cpuFeatures: ["avx2", "sse4.2"])

    func match(_ pci: [DriverMatch.PCI] = [], acpi: [String] = [], usb: [DriverMatch.USB] = [], cpu: DriverMatch.CPU? = nil) -> Bool {
        hardware.matches(DriverMatch(pci: pci, acpi: acpi, usb: usb, cpu: cpu))
    }

    func testAnyRuleWithinAKindAndEveryKindPresent() {
        XCTAssertTrue(match([.init(vendor: "8086", device: "0001"), .init(vendor: "10ec", device: "8125")]))
        XCTAssertFalse(match([.init(vendor: "10ec", device: "8126")]))
        XCTAssertTrue(match([.init(vendor: "10ec", device: "8125", subsystem: "1043:87d7")]))
        XCTAssertFalse(match([.init(vendor: "10ec", device: "8125", subsystem: "1043:0000")]))
        XCTAssertTrue(match(acpi: ["NOPE", "PNP0C50"]))
        XCTAssertFalse(match(acpi: ["NOPE"]))
        XCTAssertTrue(match(usb: [.init(vendor: "0bda", product: "8153")]))
        XCTAssertFalse(match(usb: [.init(vendor: "0bda", product: "8154")]))
        XCTAssertTrue(match(cpu: .init(vendor: "AuthenticAMD", features: ["avx2"])))
        XCTAssertFalse(match(cpu: .init(vendor: "GenuineIntel")))
        XCTAssertFalse(match(cpu: .init(features: ["avx2", "avx512f"])), "every feature is needed")
        XCTAssertTrue(match([.init(vendor: "10ec", device: "8125")], acpi: ["PNP0C50"]))
        XCTAssertFalse(match([.init(vendor: "10ec", device: "8125")], acpi: ["NOPE"]))
        XCTAssertFalse(match(), "an empty match fits nothing")
        XCTAssertFalse(HardwareSnapshot().matches(DriverMatch(acpi: ["PNP0C50"])))
    }

    func testTheSnapshotIsReadFromRegistryShapes() {
        func le(_ v: UInt32) -> Data { withUnsafeBytes(of: v.littleEndian) { Data($0) } }
        let s = HardwareSnapshot.parse(
            pci: [["vendor-id": le(0x10ec), "device-id": le(0x8125), "subsystem-vendor-id": le(0x1043), "subsystem-id": le(0x87d7)],
                  ["vendor-id": le(0x8086), "device-id": le(0x15f3)], ["vendor-id": "junk"]],
            usb: [["idVendor": NSNumber(value: 0x0bda), "idProduct": NSNumber(value: 0x8153)], ["idVendor": NSNumber(value: 1)]],
            acpi: [["name": Data("PNP0C50\0".utf8), "compatible": Data("ACPI0001\0PNP0A08\0".utf8)], ["_HID": "INT33C3", "entry": "TPD0"]],
            cpuVendor: "AuthenticAMD", cpuFeatures: ["FPU SSE4.2", "AVX2 BMI1"])
        XCTAssertEqual(s.pci, [.init(vendor: "10ec", device: "8125", subsystem: "1043:87d7"), .init(vendor: "8086", device: "15f3")])
        XCTAssertEqual(s.usb, [.init(vendor: "0bda", product: "8153")])
        XCTAssertEqual(s.acpi, ["PNP0C50", "ACPI0001", "PNP0A08", "INT33C3", "TPD0"])
        XCTAssertEqual(s.cpuVendor, "AuthenticAMD")
        XCTAssertEqual(s.cpuFeatures, ["fpu", "sse4.2", "avx2", "bmi1"])
    }

    func testTheInstallerIsOpenedByBundleIdentifier() async {
        let ran = Box<[[String]]>([])
        let app = URL(fileURLWithPath: "/Applications/Anathema Installer.app")
        let opener = AnathemaInstaller(find: { $0 == "net.summyt.anathema.installer" ? app : nil },
                                       launch: { url, args in ran.mutate { $0.append([url.path] + args) }; return true })
        XCTAssertTrue(opener.isAvailable)
        let ok = await opener.open()
        XCTAssertTrue(ok)
        XCTAssertEqual(ran.value, [[app.path, "--update"]])
        let missing = AnathemaInstaller(find: { _ in nil }, launch: { _, _ in true })
        XCTAssertFalse(missing.isAvailable)
        let opened = await missing.open()
        XCTAssertFalse(opened)
        let failed = await AnathemaInstaller(find: { _ in app }, launch: { _, _ in false }).open()
        XCTAssertFalse(failed)
    }

    func testTheRealHardwareReadRuns() {
        XCTAssertNotNil(HardwareSnapshot.read())
    }
}

@MainActor
final class DriverFlowTests: XCTestCase {
    struct Rig {
        var model: CompanionModel
        var release: SignedRelease
        var installer: FakeInstaller
        var feed: LockedCounter
        var defaults: UserDefaults
        var dir: URL
        var revoked: TestRevocations
        func requests() -> [String] {
            let d = dir.appendingPathComponent("requests")
            let files = (try? FileManager.default.contentsOfDirectory(at: d, includingPropertiesForKeys: nil, options: .skipsHiddenFiles)) ?? []
            return files.sorted { $0.lastPathComponent < $1.lastPathComponent }.map { String(decoding: (try? Data(contentsOf: $0)) ?? Data(), as: UTF8.self) }
        }
    }

    func rig(_ release: SignedRelease = .drivers(), drivers: Bool = false, builds: Bool = false, helperFails: String? = nil,
             installer: FakeInstaller = FakeInstaller()) async -> Rig {
        let clock = TestClock()
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("drv-\(UUID().uuidString)")
        let paths = HelperPaths(requests: dir.appendingPathComponent("requests"), status: dir.appendingPathComponent("status.json"),
                                installJSON: dir.appendingPathComponent("install.json"), preinstalledDaemon: dir.appendingPathComponent("x.plist"))
        let channel = HelperChannel(paths: paths, now: { clock.now }, sleep: { clock.advance($0) }, readStatus: { a, at in
            HelperStatus(state: helperFails == nil ? .done : .failed, action: a, message: helperFails ?? "", progress: 1, at: at)
        })
        var services = UpdateServices(helper: FakeHelper(), restarter: FakeRestarter(works: true),
                                      stager: UpdateStager(transport: release.transport, key: release.key.publicKey.rawRepresentation),
                                      channel: channel, cacheRoot: dir.appendingPathComponent("updates"))
        services.installer = installer
        services.hardware = { HardwareSnapshot(pci: [.init(vendor: "10ec", device: "8125")]) }
        let json = release.feedJSON, feed = LockedCounter()
        let revoked = TestRevocations(key: release.key), serials = memorySerials()
        func checker(_ flavor: UpdateFlavor, _ version: String) -> UpdateChecker {
            UpdateChecker(appVersion: version, bundle: BundleInfo(installer: version),
                          transport: revoked.transport(json) { r in feed.hit(r.url!.absoluteString) },
                          now: { clock.now }, cacheFile: nil, flavor: flavor,
                          key: release.key.publicKey.rawRepresentation, serials: serials)
        }
        let defaults = UserDefaults(suiteName: "t-\(UUID().uuidString)")!
        try! FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let features = FeatureFile(url: dir.appendingPathComponent("features.json"), ownerOK: { $0 == getuid() })
        writeFeatures(#"{"EnableDriverUpdates":\#(drivers),"EnableMacOSBuildUpdates":\#(builds)}"#, to: features.url)
        let system = release.tag.hasPrefix("system-v")
        let model = CompanionModel(appVersion: "0.1.0", provider: BuildInfo(build: "27D5105a"),
                                   compatProvider: CompatProvider(fetch: { _ in throw URLError(.notConnectedToInternet) }, cacheFile: nil),
                                   checker: system ? checker(.system, "0.1.0") : nil,
                                   driversChecker: system ? nil : checker(.drivers, "0.0.0"),
                                   prefs: Preferences(defaults: defaults, features: features), now: { clock.now }, services: services)
        await model.loadHardware()
        return Rig(model: model, release: release, installer: installer, feed: feed, defaults: defaults, dir: dir, revoked: revoked)
    }

    func writeFeatures(_ text: String, to url: URL, mode: Int = 0o644) {
        try? FileManager.default.removeItem(at: url)
        XCTAssertTrue(FileManager.default.createFile(atPath: url.path, contents: Data(text.utf8)))
        try! FileManager.default.setAttributes([.posixPermissions: mode], ofItemAtPath: url.path)
    }

    struct BuildInfo: SystemInfoProvider {
        var build: String
        func read() -> SystemInfo {
            var s = SystemInfo.empty
            s.macOSBuild = build
            s.install = InstallInfo(system: "0.1.0")
            return s
        }
    }

    // MARK: drivers

    func testOffMeansNoRequestAtAll() async {
        let r = await rig()
        // the old switches do nothing now
        r.defaults.set(true, forKey: "EnableDriverUpdates")
        r.defaults.set(true, forKey: "EnableMacOSBuildUpdates")
        XCTAssertFalse(r.model.driversEnabled)
        XCTAssertFalse(r.model.buildUpdatesEnabled)
        await r.model.checkForUpdates(manual: true)
        await r.model.launch()
        await r.model.installDrivers()
        XCTAssertEqual(r.feed.count, 0)
        XCTAssertEqual(r.release.hits.all, [])
    }

    func testOnlyMatchingDriversAreOfferedAndDownloaded() async throws {
        let r = await rig(drivers: true)
        await r.model.checkForUpdates(manual: true)
        guard case .available(let offer) = r.model.driversStatus else { return XCTFail("\(r.model.driversStatus)") }
        XCTAssertEqual(offer.files.map(\.name), ["Net.kext.tar"])
        XCTAssertEqual(r.release.hits.all, ["manifest.json", "manifest.json.sig"])
        await r.model.installDrivers()
        XCTAssertEqual(r.model.driversPhase, .ready)
        XCTAssertFalse(r.release.hits.all.contains("Other.kext.tar"))
        let staged = r.dir.appendingPathComponent("updates/drivers-1.0.0").path
        XCTAssertEqual(r.requests(), [#"{"action":"stage-drivers","staged":"\#(staged)"}"#])
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: staged).sorted(), ["Net.kext.tar", "manifest.json", "manifest.json.sig", "revoked.json", "revoked.json.sig"])

        // the same version is not offered again, and the reminder stays
        await r.model.checkForUpdates(manual: true)
        XCTAssertEqual(r.model.driversPhase, .ready)
        XCTAssertEqual(r.model.driversStatus, .nothingNew)

        await r.model.openInstaller()
        XCTAssertEqual(r.installer.calls.all, ["open"])
        XCTAssertFalse(r.model.installerOpenFailed)

        await r.model.removeDrivers()
        XCTAssertTrue(r.requests().contains(#"{"action":"unstage-drivers"}"#), "names of the same millisecond do not sort by age")
        XCTAssertEqual(r.model.driversPhase, .idle)
        // the helper refuses that version from now on, so it is not offered
        XCTAssertEqual(r.model.driversStatus, .nothingNew)
    }

    func testAHelperFailureIsShownAndNothingIsRemembered() async {
        let r = await rig(drivers: true, helperFails: "There is not enough free space.")
        await r.model.checkForUpdates(manual: true)
        await r.model.installDrivers()
        guard case .failed(let f) = r.model.driversPhase else { return XCTFail("\(r.model.driversPhase)") }
        XCTAssertEqual(f.message, "There is not enough free space.")
        XCTAssertNil(r.model.prefs.stagedDrivers)
    }

    func testNothingMatchingMeansNothingOffered() async {
        let r = await rig(drivers: true)
        r.model.services?.hardware = { HardwareSnapshot() }
        await r.model.checkForUpdates(manual: true)
        XCTAssertEqual(r.model.driversStatus, .nothingNew)
    }

    func testOnlyNewerThanAnyAddedBeforeIsOffered() async {
        let r = await rig(drivers: true)
        for mark in ["1.0.0", "1.2.0"] {
            r.model.prefs.driversHighWater = mark
            await r.model.checkForUpdates(manual: true)
            XCTAssertEqual(r.model.driversStatus, .nothingNew, mark)
        }
        r.model.prefs.driversHighWater = "0.9.0"
        await r.model.checkForUpdates(manual: true)
        guard case .available = r.model.driversStatus else { return XCTFail("\(r.model.driversStatus)") }
        await r.model.installDrivers()
        XCTAssertEqual(r.model.prefs.driversHighWater, "1.0.0")
    }

    // MARK: the switch

    func testTheFeatureFileMustBePlainOwnedAndNotWritableByOthers() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("feat-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent("features.json")
        let file = FeatureFile(url: url, ownerOK: { $0 == getuid() })
        let key = "EnableDriverUpdates", on = #"{"EnableDriverUpdates":true}"#
        XCTAssertFalse(file.isOn(key), "missing")
        writeFeatures(on, to: url)
        XCTAssertTrue(file.isOn(key))
        XCTAssertFalse(file.isOn("EnableMacOSBuildUpdates"), "its own key only")
        XCTAssertFalse(FeatureFile(url: url).isOn(key), "not owned by root")
        let huge = on + String(repeating: " ", count: 64 * 1024)
        for text in ["", "junk", "[true]", #"{"EnableDriverUpdates":"true"}"#, #"{"EnableDriverUpdates":1}"#, #"{"EnableDriverUpdates":false}"#, huge] {
            writeFeatures(text, to: url)
            XCTAssertFalse(file.isOn(key), String(text.prefix(60)))
        }
        for mode in [0o664, 0o646] {
            writeFeatures(on, to: url, mode: mode)
            XCTAssertFalse(file.isOn(key), "writable by others")
        }
        let real = dir.appendingPathComponent("real.json")
        writeFeatures(on, to: real)
        try FileManager.default.removeItem(at: url)
        try FileManager.default.createSymbolicLink(at: url, withDestinationURL: real)
        XCTAssertFalse(file.isOn(key), "symlink")
        try FileManager.default.removeItem(at: url)
        XCTAssertEqual(mkfifo(url.path, 0o644), 0)
        XCTAssertFalse(file.isOn(key), "fifo")
    }

    // MARK: withdrawn

    func testAWithdrawnDriversVersionIsNotOffered() async {
        let r = await rig(drivers: true)
        r.revoked.publish(serial: 2, system: ["1.0.0"], app: ["1.0.0"])
        await r.model.checkForUpdates(manual: true)
        guard case .available = r.model.driversStatus else { return XCTFail("other channels do not count: \(r.model.driversStatus)") }
        r.revoked.publish(serial: 3, drivers: ["1.0.0"])
        await r.model.checkForUpdates(manual: true)
        XCTAssertEqual(r.model.driversStatus, .nothingNew)
    }

    func testDriversAreNotOfferedWithoutAList() async {
        let r = await rig(drivers: true)
        r.revoked.take()
        await r.model.checkForUpdates(manual: true)
        XCTAssertEqual(r.model.driversStatus, .couldNotCheck)
    }

    func testTheListIsFetchedAgainBeforeDriversAreSubmitted() async throws {
        for (change, message) in [("withdraw", RevocationError.withdrawn.plain), ("take", RevocationError.unavailable("").plain)] {
            let r = await rig(drivers: true)
            await r.model.checkForUpdates(manual: true)
            guard case .available = r.model.driversStatus else { return XCTFail("\(r.model.driversStatus)") }
            if change == "take" { r.revoked.take() } else { r.revoked.publish(serial: 2, drivers: ["1.0.0"]) }
            await r.model.installDrivers()
            XCTAssertEqual(r.requests(), [], change)
            XCTAssertNil(r.model.prefs.stagedDrivers, change)
            guard case .failed(let f) = r.model.driversPhase else { return XCTFail("\(r.model.driversPhase)") }
            XCTAssertEqual(f.message, message)
            if change == "withdraw" { XCTAssertEqual(r.model.driversStatus, .unchecked) }
        }
    }

    func testAWithdrawnBuildIsNotAskedFor() async {
        let r = await rig(.system(build: "26C62"), builds: true)
        await r.model.checkForUpdates(manual: true)
        r.revoked.publish(serial: 2, system: ["0.2.0"])
        await r.model.prepareBuild()
        XCTAssertEqual(r.requests(), [])
        XCTAssertNil(r.model.buildOffer)
        guard case .failed(let f) = r.model.install else { return XCTFail("\(r.model.install)") }
        XCTAssertEqual(f.message, RevocationError.withdrawn.plain)
        XCTAssertEqual(r.model.buildPhase, .idle)
    }

    func testABuildIsNotAskedForWithoutAList() async {
        let r = await rig(.system(build: "26C62"), builds: true)
        await r.model.checkForUpdates(manual: true)
        r.revoked.take()
        await r.model.prepareBuild()
        XCTAssertEqual(r.requests(), [])
        guard case .failed(let f) = r.model.buildPhase else { return XCTFail("\(r.model.buildPhase)") }
        XCTAssertEqual(f.message, RevocationError.unavailable("").plain)
    }

    // MARK: a new macOS build

    func testAnUpdateForAnotherBuildIsNeverInstalledAsAnOrdinaryOne() async {
        for enabled in [false, true] {
            let r = await rig(.system(build: "26C62"), builds: enabled)
            await r.model.checkForUpdates(manual: true)
            XCTAssertEqual(r.model.buildOffer, MacOSBuild(version: "27.3", build: "26C62"))
            await r.model.installUpdate()
            XCTAssertEqual(r.requests(), [])
            XCTAssertFalse(r.release.hits.all.contains("xkc.bin"))
        }
    }

    func testTheSameBuildIsAnOrdinaryUpdate() async {
        let r = await rig(.system(build: "27D5105a"), builds: true)
        await r.model.checkForUpdates(manual: true)
        XCTAssertNil(r.model.buildOffer)
        await r.model.installUpdate()
        XCTAssertEqual(r.model.install, .installed(version: "0.2.0"))
    }

    func testWantingABuildSendsOnlyTheSignedManifest() async throws {
        let r = await rig(.system(build: "26C62"), builds: true)
        await r.model.checkForUpdates(manual: true)
        await r.model.prepareBuild()
        XCTAssertEqual(r.model.buildPhase, .ready)
        let staged = r.dir.appendingPathComponent("updates/build-0.2.0").path
        XCTAssertEqual(r.requests(), [#"{"action":"want-build","staged":"\#(staged)"}"#])
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: staged).sorted(), ["manifest.json", "manifest.json.sig", "revoked.json", "revoked.json.sig"])
        XCTAssertFalse(r.release.hits.all.contains("xkc.bin"))
    }

    func testAWantedBuildStaysWantedAndCanBeCancelled() async {
        let r = await rig(.system(build: "26C62"), builds: true)
        await r.model.checkForUpdates(manual: true)
        XCTAssertNil(r.model.wantedBuild)
        await r.model.prepareBuild()
        XCTAssertEqual(r.model.wantedBuild, "26C62")
        await r.model.checkForUpdates(manual: true)
        XCTAssertEqual(r.model.buildPhase, .ready, "a new check does not forget it")
        await r.model.cancelBuild()
        XCTAssertTrue(r.requests().contains(#"{"action":"cancel-build"}"#))
        XCTAssertNil(r.model.wantedBuild)
        XCTAssertEqual(r.model.buildPhase, .idle)
    }

    func testAWantedBuildCanBeCancelledAfterARelaunchWithoutACheck() async {
        let r = await rig(.system(build: "26C62"), builds: true)
        r.defaults.set("26C62", forKey: "wantedMacOSBuild")
        r.model.autoCheck = false
        await r.model.launch()
        XCTAssertEqual(r.model.buildPhase, .ready)
        await r.model.cancelBuild()
        XCTAssertNil(r.model.wantedBuild)
    }

    func testABuildThisMacRunsIsNoLongerWanted() async {
        let r = await rig(.system(build: "27D5105a"), builds: true)
        r.defaults.set("27D5105a", forKey: "wantedMacOSBuild")
        await r.model.launch()
        XCTAssertNil(r.model.wantedBuild)
        XCTAssertEqual(r.model.buildPhase, .idle)
    }

    func testTryAgainRepeatsAFailedCancel() async {
        let r = await rig(.system(build: "26C62"), builds: true)
        await r.model.checkForUpdates(manual: true)
        await r.model.prepareBuild()
        let working = r.model.services!.channel.readStatus
        r.model.services?.channel.readStatus = { a, at in HelperStatus(state: .failed, action: a, message: "no", progress: 1, at: at) }
        await r.model.cancelBuild()
        guard case .failed = r.model.buildPhase else { return XCTFail("\(r.model.buildPhase)") }
        XCTAssertEqual(r.model.wantedBuild, "26C62")
        r.model.services?.channel.readStatus = working
        r.model.resetBuild()
        await r.model.retryBuild()
        XCTAssertEqual(r.requests().filter { $0 == #"{"action":"cancel-build"}"# }.count, 2)
        XCTAssertNil(r.model.wantedBuild)
    }

    func testTryAgainRepeatsAFailedRemoval() async {
        let r = await rig(drivers: true)
        await r.model.checkForUpdates(manual: true)
        await r.model.installDrivers()
        let working = r.model.services!.channel.readStatus
        r.model.services?.channel.readStatus = { a, at in HelperStatus(state: .failed, action: a, message: "no", progress: 1, at: at) }
        await r.model.removeDrivers()
        guard case .failed = r.model.driversPhase else { return XCTFail("\(r.model.driversPhase)") }
        r.model.services?.channel.readStatus = working
        r.model.resetDrivers()
        await r.model.retryDrivers()
        XCTAssertEqual(r.requests().filter { $0 == #"{"action":"unstage-drivers"}"# }.count, 2)
        XCTAssertNil(r.model.prefs.stagedDrivers)
        XCTAssertEqual(r.model.driversPhase, .idle)
    }

    func testTheBuildOfferIsOffByDefault() async {
        let r = await rig(.system(build: "26C62"))
        await r.model.checkForUpdates(manual: true)
        await r.model.prepareBuild()
        XCTAssertEqual(r.requests(), [])
        XCTAssertEqual(r.model.buildPhase, .idle)
    }
}
