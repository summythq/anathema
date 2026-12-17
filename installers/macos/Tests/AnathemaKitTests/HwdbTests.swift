import XCTest
@testable import AnathemaKit

final class HwdbTests: XCTestCase {
    static let bundled: Compat = {
        let url = Bundle.module.url(forResource: "compat", withExtension: "json")!
        return try! Compat.decode(Data(contentsOf: url))
    }()
    var c: Compat { Self.bundled }

    func pci(_ v: UInt16, _ d: UInt16, _ cls: String?) -> Detected {
        .pci(vendor: v, device: d, subsys: nil, cls: cls, name: nil)
    }

    // MARK: data and lookup

    func testBundledFileDecodes() {
        XCTAssertEqual(c.meta.schema, 1)
        XCTAssertGreaterThan(c.pci.count, 100)
        XCTAssertFalse(c.classes.isEmpty)
        XCTAssertEqual(c.cpu.first?.models, [60, 69, 70])
        XCTAssertEqual(c.cpu.dropFirst().first?.models, [], "no models means any model")
    }

    func testKnownPciIdHit() {
        let v = c.verdict(pci(0x8086, 0x15b8, "020000"))
        XCTAssertEqual(v.verdict, .untested)
        XCTAssertEqual(v.kext, "net.summyt.anathema.gbe")
        XCTAssertEqual(v.id, "8086:15b8")
        XCTAssertEqual(c.verdict(pci(0x1af4, 0x1000, nil)).verdict, .partial)
        XCTAssertTrue(c.verdict(pci(0x10ec, 0x8168, nil)).detail?.contains("RealtekRTL8111") == true)
        XCTAssertEqual(c.verdict(pci(0x8086, 0x15f3, nil)).verdict, .unsupported)
    }

    func testClassFallbackWithPartialClass() {
        // 0c03 is shorter than the 0c0330 rules: offered, but flagged
        let v = c.verdict(pci(0x1022, 0x149c, "0c03"))
        XCTAssertEqual(v.verdict, .partial)
        XCTAssertEqual(v.kext, "com.apple.driver.usb.AppleUSBXHCIPCI")
        XCTAssertTrue(v.detail?.contains("class code only partly known, may not apply") == true, v.detail ?? "")
        XCTAssertFalse(v.note.contains("partly known"), "the sentence for users stays plain")
        // a full class code is not flagged
        let full = c.verdict(pci(0x1022, 0x149c, "0c0330"))
        XCTAssertEqual(full.verdict, .partial)
        XCTAssertFalse(full.detail?.contains("partly known") == true)
        // the best 4-digit rule wins over longer-than-known guesses: audio is an exact 4 digit rule
        let audio = c.verdict(pci(0x8086, 0x8c20, "0403"))
        XCTAssertEqual(audio.kext, "net.summyt.anathema.hda")
        XCTAssertFalse(audio.detail?.contains("partly known") == true)
        // display: a hand-written partial rule beats the generic untested one
        XCTAssertEqual(c.verdict(pci(0x8086, 0x0412, "03")).kext, "net.summyt.anathema.fb")
    }

    func testUnknownPciIdIsUnsupported() {
        let v = c.verdict(pci(0x1234, 0xabcd, nil))
        XCTAssertEqual(v.verdict, .unsupported)
        XCTAssertNil(v.kext)
        XCTAssertEqual(v.note, "No driver for this yet")
        XCTAssertEqual(v.detail, "no kext in Anathema's kernel collection matches this device")
        XCTAssertEqual(c.verdict(pci(0x15ad, 0x07b0, "02")).verdict, .unsupported)
    }

    func testUsbMissIsUntested() {
        let v = c.verdict(.usb(vid: 0x1234, pid: 0x5678, name: nil))
        XCTAssertEqual(v.verdict, .untested)
        XCTAssertTrue(v.detail?.contains("class drivers") == true)
        XCTAssertEqual(v.note, "Not tested yet. Keyboards, mice and drives may still work")
        let hit = c.verdict(.usb(vid: 0x03f0, pid: 0xb140, name: nil))
        XCTAssertEqual(hit.id, "03f0:b140")
        XCTAssertEqual(hit.verdict, c.usb["03f0:b140"]?.v)
    }

    func testCpuRules() {
        let intel = c.verdict(.cpu(vendor: "GenuineIntel", family: 6, model: 60, name: nil))
        XCTAssertEqual(intel.verdict, .supported)
        XCTAssertEqual(intel.id, "intel:6:0x3c")
        XCTAssertEqual(intel.name, "Intel Haswell (4th gen Core)", "the rule's name when none is given")
        XCTAssertEqual(c.verdict(.cpu(vendor: "AuthenticAMD", family: 23, model: 8, name: nil)).verdict, .untested)
        let other = c.verdict(.cpu(vendor: "GenuineIntel", family: 15, model: 1, name: "P4"))
        XCTAssertEqual(other.verdict, .untested)
        XCTAssertEqual(other.note, "Not tested yet")
        XCTAssertEqual(other.detail, "this cpu family and model are not in the database")
        XCTAssertEqual(other.name, "P4")
        XCTAssertEqual(c.verdict(.cpu(vendor: "GenuineIntel", family: 6, model: 61, name: nil)).verdict, .untested, "model 61 is not a listed Haswell")
    }

    func testNormVendor() {
        XCTAssertEqual(normVendor("GenuineIntel"), "intel")
        XCTAssertEqual(normVendor("AuthenticAMD"), "amd")
        XCTAssertEqual(normVendor("Apple"), "other")
    }

    // MARK: chip mapping and id extraction

    func testChipMapping() {
        XCTAssertEqual(Verdict(HwVerdict.supported), .works)
        XCTAssertEqual(Verdict(CheckStatus.supported), .works)
        XCTAssertEqual(Verdict(CheckStatus.partial), .partly)
        XCTAssertEqual(Verdict(HwVerdict.untested), .untested)
        XCTAssertEqual(Verdict(CheckStatus.unsupported), .notYet)
        XCTAssertEqual([Verdict.works, .partly, .untested, .notYet, .unknown].map(\.label), ["Works", "Partly", "Untested", "Not yet", "Untested"])
    }

    func testIdExtractionShapes() {
        XCTAssertEqual(HwdbVerdicts.pciID(in: "Intel I217-LM [8086:153a]")?.device, 0x153a)
        XCTAssertEqual(HwdbVerdicts.pciID(in: "Intel I217-LM [8086:153A]")?.vendor, 0x8086)
        XCTAssertEqual(HwdbVerdicts.pciID(in: "8086:153a")?.device, 0x153a)
        XCTAssertNil(HwdbVerdicts.pciID(in: "15.9 GB"))
        XCTAssertNil(HwdbVerdicts.pciID(in: "UEFI"))
    }

    // MARK: rows for the Check screen

    func rows(host: HostCPUInfo? = HostCPUInfo(vendor: "GenuineIntel", family: 6, model: 60)) -> [String: CheckRow] {
        let engine = HwdbVerdicts(compat: c, host: FixedHostCPU(host))
        return Dictionary(uniqueKeysWithValues: engine.rows(for: MockData.checks(bad: false)).map { ($0.item, $0) })
    }

    func testMockRowsComeFromTheDatabase() {
        let r = rows()
        XCTAssertEqual(r["cpu"]?.verdict, .works)
        XCTAssertEqual(r["cpu"]?.name, "Intel(R) Core(TM) i5-4570 CPU @ 3.20GHz", "the event's name stays")
        XCTAssertEqual(r["cpu"]?.detail, c.cpu[0].note)
        XCTAssertEqual(r["network"]?.detail, c.pci["8086:153a"]?.note)
        XCTAssertEqual(r["network"]?.verdict, .untested)
        XCTAssertEqual(r["audio"]?.detail, c.classes.first { $0.cls == "0403" }?.note)
        XCTAssertEqual(r["audio"]?.part?.kext, "net.summyt.anathema.hda")
        XCTAssertEqual(r["storage"]?.verdict, .partly)
        XCTAssertTrue(r["usb"]?.technical.first?.hasSuffix("class code only partly known, may not apply)") == true)
        XCTAssertEqual(r["gpu"]?.part?.kext, "net.summyt.anathema.fb")
    }

    func testNonHardwareRowsKeepTheCoresOwnStatus() {
        let r = rows()
        for item in ["ram", "firmware", "secure-boot"] {
            XCTAssertNil(r[item]?.part, item)
        }
        XCTAssertEqual(r["firmware"]?.verdict, .works)
    }

    func testRowWithoutIdKeepsTheEvent() {
        let e = CheckResult(item: "network", name: "Some NIC", status: .unsupported, detail: "core says no")
        let row = HwdbVerdicts(compat: c, host: FixedHostCPU(nil)).rows(for: [e])[0]
        XCTAssertNil(row.part)
        XCTAssertEqual(row.detail, "core says no")
        XCTAssertEqual(row.verdict, .notYet)
    }

    func testHostCPUInjection() {
        let amd = rows(host: HostCPUInfo(vendor: "AuthenticAMD", family: 23, model: 1))
        XCTAssertEqual(amd["cpu"]?.verdict, .untested)
        XCTAssertEqual(amd["cpu"]?.part?.id, "amd:23:0x1")
        let none = rows(host: nil)
        XCTAssertNil(none["cpu"]?.part, "no host cpu: the core's own row")
        XCTAssertEqual(none["cpu"]?.verdict, .works)
        XCTAssertEqual(MockData.hostCPU.read(), HostCPUInfo(vendor: "GenuineIntel", family: 6, model: 60))
    }

    func testSysctlHostCPUDoesNotCrash() {
        if let info = SysctlHostCPU().read() { XCTAssertFalse(info.vendor.isEmpty) }
    }

    func testCpuUnsupportedFromDatabaseBlocksNext() {
        var compat = c
        compat.cpu = [CpuRule.stub(verdict: .unsupported)]
        let rows = HwdbVerdicts(compat: compat, host: MockData.hostCPU).rows(for: MockData.checks(bad: false))
        XCTAssertTrue(Safety.checkBlocksNext(rows))
        XCTAssertFalse(Safety.checkBlocksNext(HwdbVerdicts(compat: c, host: MockData.hostCPU).rows(for: MockData.checks(bad: false))))
    }

    func testPartsAreCpuFirstAndOnlyFromTheDatabase() {
        let engine = HwdbVerdicts(compat: c, host: MockData.hostCPU)
        let parts = engine.parts(for: MockData.checks(bad: false))
        XCTAssertEqual(parts.first?.kind, .cpu)
        XCTAssertEqual(parts.count, 6, "cpu plus network, gpu, audio, storage, usb")
    }

    // MARK: issue url

    func testIssueURLShape() {
        let parts = [
            c.verdict(.cpu(vendor: "GenuineIntel", family: 6, model: 60, name: "Intel Core i5-4590")),
            c.verdict(pci(0x8086, 0x15b8, "02")),
        ]
        let url = Hwdb.issueURL(repo: Hwdb.repoURL, machine: MachineInfo(machine: "Dell OptiPlex 9020"), parts: parts)
        XCTAssertTrue(url.hasPrefix("https://github.com/summythq/anathema-hwdb/issues/new?template=hardware-report.md&labels=hardware-report&title=%5Bhw%5D%208086%3A15b8"), url)
        XCTAssertTrue(url.contains("Dell%20OptiPlex%209020"))
        XCTAssertTrue(url.contains("Intel%20Core%20i5-4590"))
        XCTAssertTrue(url.contains("pci%208086%3A15b8%3A%20hwdb%20says%20untested%20%28net.summyt.anathema.gbe%29"), url)
        XCTAssertFalse(url.contains(" ") || url.contains("\n"))
    }

    func testIssueBodyExactly() {
        let parts = [PartVerdict(id: "8086:15b8", kext: "k", kind: .pci, name: "NIC", note: "", verdict: .partial)]
        let body = Hwdb.body(machine: MachineInfo(), cpu: nil, parts: parts, n: 1)
        XCTAssertTrue(body.hasPrefix("**Machine** (make and model, or \"custom build\"):\n\n\n**Board and BIOS/UEFI version**:\n\n\n**CPU**:\n\n\n"))
        XCTAssertTrue(body.contains("```\npci 8086:15b8 NIC: hwdb says partial (k)\n```\n"))
        XCTAssertTrue(body.hasSuffix("**Logs** (boot log, `ioreg -l` excerpt, `kextstat`, serial output):\n\n```\n```\n"))
        XCTAssertTrue(Hwdb.body(machine: MachineInfo(), cpu: nil, parts: parts + parts, n: 1).contains("(+1 more not listed)\n"))
    }

    func testTitleWithoutParts() {
        let url = Hwdb.issueURL(repo: "https://example.test/repo/", machine: MachineInfo(), parts: [])
        XCTAssertTrue(url.hasPrefix("https://example.test/repo/issues/new?template="))
        XCTAssertTrue(url.contains(Hwdb.urlEncode("[hw] <vendor:device> <name>: works / partial / fails")))
    }

    func testUrlEncode() {
        XCTAssertEqual(Hwdb.urlEncode("a b/c\n~"), "a%20b%2Fc%0A~")
        XCTAssertEqual(Hwdb.urlEncode("AZaz09-._~"), "AZaz09-._~")
        XCTAssertEqual(Hwdb.urlEncode("é"), "%C3%A9")
    }

    func testIssueURLShrinksToMaxURL() {
        let parts = (0..<400).map { c.verdict(pci(0x8086, UInt16(0x1000 + $0), nil)) }
        let url = Hwdb.issueURL(repo: Hwdb.repoURL, machine: MachineInfo(), parts: parts)
        XCTAssertLessThanOrEqual(url.utf8.count, 7000)
        XCTAssertTrue(url.contains(Hwdb.urlEncode("more not listed")))
        // long names force the loop below the 40 part cap
        let fat = (0..<40).map { PartVerdict(id: "8086:\(hex4(UInt16($0)))", kext: "com.example.kext.with.a.long.name", kind: .pci,
                                          name: String(repeating: "x", count: 150), note: "", verdict: .untested) }
        let shrunk = Hwdb.issueURL(repo: Hwdb.repoURL, machine: MachineInfo(), parts: fat)
        XCTAssertLessThanOrEqual(shrunk.utf8.count, 7000)
        XCTAssertTrue(shrunk.contains(Hwdb.urlEncode("(+")))
    }
}

extension CpuRule {
    static func stub(verdict: HwVerdict) -> CpuRule {
        let json = #"{"vendor":"intel","family":6,"name":"x","note":"n","verdict":"\#(verdict.rawValue)"}"#
        return try! JSONDecoder().decode(CpuRule.self, from: Data(json.utf8))
    }
}

final class CompatLoadingTests: XCTestCase {
    var bundled: URL { Bundle.module.url(forResource: "compat", withExtension: "json")! }
    func tempFile() -> URL { FileManager.default.temporaryDirectory.appendingPathComponent("ana-compat-\(UUID().uuidString).json") }

    func testBundledIsByteIdenticalToTheSourceConstantsSchema() throws {
        XCTAssertEqual(CompatSource.url.absoluteString, "https://raw.githubusercontent.com/summythq/anathema-hwdb/agent/hwdb-rust/data/compat.json")
        XCTAssertNotNil(CompatProvider.parse(try Data(contentsOf: bundled)))
    }

    func testOnlineWinsAndIsCached() async throws {
        let cache = tempFile()
        defer { try? FileManager.default.removeItem(at: cache) }
        let data = try Data(contentsOf: bundled)
        let p = CompatProvider(fetch: { url in
            XCTAssertEqual(url, CompatSource.url)
            return data
        }, cacheFile: cache, bundledFile: nil)
        let loaded = await p.load()
        XCTAssertNotNil(loaded)
        XCTAssertEqual(try Data(contentsOf: cache), data)
    }

    func testOfflineUsesCacheThenBundled() async throws {
        let cache = tempFile()
        defer { try? FileManager.default.removeItem(at: cache) }
        let offline: @Sendable (URL) async throws -> Data = { _ in throw URLError(.timedOut) }
        let cached = #"{"classes":[],"cpu":[],"pci":{},"usb":{},"meta":{"kdk":"cache","note":"","schema":1}}"#
        try cached.write(to: cache, atomically: true, encoding: .utf8)
        let a = await CompatProvider(fetch: offline, cacheFile: cache, bundledFile: bundled).load()
        XCTAssertEqual(a?.meta.kdk, "cache")
        try FileManager.default.removeItem(at: cache)
        let b = await CompatProvider(fetch: offline, cacheFile: cache, bundledFile: bundled).load()
        XCTAssertGreaterThan(b?.pci.count ?? 0, 100)
    }

    func testBadOrWrongSchemaDataIsNeitherUsedNorCached() async {
        let cache = tempFile()
        for bad in ["<html>", #"{"classes":[],"cpu":[],"pci":{},"usb":{},"meta":{"kdk":"x","note":"","schema":2}}"#] {
            let p = CompatProvider(fetch: { _ in Data(bad.utf8) }, cacheFile: cache, bundledFile: nil)
            let loaded = await p.load()
            XCTAssertNil(loaded)
            XCTAssertFalse(FileManager.default.fileExists(atPath: cache.path))
        }
    }
}

final class NoteAndDetailTests: XCTestCase {
    var c: Compat { HwdbTests.bundled }

    func testBundledDatabaseIsTheNewShape() {
        XCTAssertEqual(c.meta.schema, 1)
        XCTAssertEqual(c.meta.kdk, "26C5056a")
        XCTAssertTrue(c.pci.values.allSatisfy { $0.detail != nil })
        XCTAssertTrue(c.classes.allSatisfy { $0.detail != nil })
        XCTAssertTrue(c.cpu.allSatisfy { $0.detail != nil })
    }

    func testNotesAreFreeOfDeveloperWords() {
        let notes = c.pci.values.map(\.note) + c.usb.values.map(\.note) + c.classes.map(\.note) + c.cpu.map(\.note)
        for w in ["kext", "qemu", "xhci", "hub #", "smp", "pipeline", "kdk", "0x"] {
            XCTAssertFalse(notes.contains { $0.lowercased().contains(w) }, "a note contains \(w)")
        }
    }

    func testRowShowsTheNoteOnlyAndDetailGoesToDetails() {
        let engine = HwdbVerdicts(compat: c, host: FixedHostCPU(HostCPUInfo(vendor: "GenuineIntel", family: 6, model: 60)))
        let rows = engine.rows(for: MockData.checks(bad: false))
        let cpu = rows.first { $0.item == "cpu" }!
        XCTAssertEqual(cpu.detail, "Your processor is supported. It runs on one core for now")
        XCTAssertFalse(cpu.detail.contains("hub #"))
        XCTAssertTrue(cpu.technical.first?.contains("hub #541") == true, "the technical text is the first line under Details")
        let net = rows.first { $0.item == "network" }!
        XCTAssertEqual(net.technical.first, c.pci["8086:153a"]?.detail)
        XCTAssertTrue(net.technical.contains("Device ID: 8086:153a"))
        XCTAssertTrue(net.technical.contains { $0.hasPrefix("Driver: ") })
        XCTAssertFalse(net.spokenSummary.contains("kext"))
    }

    func testFullClassCodeIsUsedWhenTheReaderKnowsIt() {
        var check = CheckResult(item: "usb", name: "Some controller [1022:149c]", status: .unknown, detail: "", classCode: "0c0330")
        let engine = HwdbVerdicts(compat: c, host: FixedHostCPU(nil))
        let row = engine.rows(for: [check])[0]
        XCTAssertTrue(row.technical.contains("Class: 0c0330"))
        XCTAssertFalse(row.technical.first?.contains("partly known") == true)
        check.classCode = nil
        XCTAssertTrue(engine.rows(for: [check])[0].technical.first?.contains("partly known") == true, "the coarse prefix is flagged")
    }

    func testEntriesWithoutDetailStillDecodeAndKeepWorking() throws {
        let json = #"""
        {"classes":[{"class":"0c0330","kext":"k","note":"old technical note","v":"partial"}],
         "cpu":[{"vendor":"intel","family":6,"name":"x","note":"cpu note","verdict":"supported"}],
         "pci":{"8086:153a":{"kext":"k","note":"pci note","v":"untested"}},
         "usb":{"1234:5678":{"note":"usb note","v":"partial"}},
         "meta":{"kdk":"x","note":"","schema":1}}
        """#
        let old = try Compat.decode(Data(json.utf8))
        XCTAssertNil(old.pci["8086:153a"]?.detail)
        XCTAssertNil(old.cpu[0].detail)
        let v = old.verdict(.pci(vendor: 0x8086, device: 0x153a, subsys: nil, cls: nil, name: nil))
        XCTAssertEqual(v.note, "pci note")
        XCTAssertNil(v.detail)
        let row = HwdbVerdicts(compat: old, host: FixedHostCPU(nil)).rows(for: [CheckResult(item: "network", name: "N [8086:153a]", status: .unknown, detail: "")])[0]
        XCTAssertEqual(row.detail, "pci note")
        XCTAssertEqual(row.technical, ["Device ID: 8086:153a", "Driver: k"])
        XCTAssertEqual(old.verdict(.usb(vid: 0x1234, pid: 0x5678, name: nil)).detail, nil)
    }

    func testHardwareIssueCarriesBothNoteAndDetail() {
        let parts = [PartVerdict(id: "8086:153a", kext: "k", kind: .pci, name: "NIC", note: "Not tested on real hardware yet",
                                 detail: "kext is in the default kernel collection", verdict: .untested)]
        let body = Hwdb.body(machine: MachineInfo(), cpu: nil, parts: parts, n: 1)
        XCTAssertTrue(body.contains("pci 8086:153a NIC: hwdb says untested (k); note: Not tested on real hardware yet; detail: kext is in the default kernel collection\n"), body)
        let url = Hwdb.issueURL(repo: Hwdb.repoURL, machine: MachineInfo(), parts: parts)
        XCTAssertTrue(url.contains(Hwdb.urlEncode("detail: kext is in the default kernel collection")))
        XCTAssertTrue(url.contains(Hwdb.urlEncode("note: Not tested on real hardware yet")))
    }
}
