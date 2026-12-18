import Foundation

/// How a part looks to the user. `untested` shares the grey style with `unknown` but says so in words.
public enum Verdict: String, Sendable {
    case works, partly, untested, notYet, unknown

    public init(_ s: CheckStatus) {
        switch s {
        case .supported: self = .works
        case .partial: self = .partly
        case .unsupported: self = .notYet
        case .unknown: self = .unknown
        }
    }

    public init(_ v: HwVerdict) {
        switch v {
        case .supported: self = .works
        case .partial: self = .partly
        case .untested: self = .untested
        case .unsupported: self = .notYet
        }
    }

    /// What VoiceOver says (DESIGN.md 5.6).
    public var spokenLabel: String {
        switch self {
        case .works: return "works"
        case .partly: return "partly works"
        case .untested, .unknown: return "untested"
        case .notYet: return "not supported yet"
        }
    }

    /// The word on the chip. Always the word, never colour alone.
    public var label: String {
        switch self {
        case .works: return "Works"
        case .partly: return "Partly"
        case .untested, .unknown: return "Untested"
        case .notYet: return "Not yet"
        }
    }
}

/// One row of the Check screen.
public struct CheckRow: Equatable, Sendable {
    public var item: String
    public var name: String
    public var detail: String
    public var verdict: Verdict
    /// The part as the hardware database judged it. Nil when the row shows the core's own status.
    public var part: PartVerdict?
    /// Ids and driver names: what the "Details" disclosure shows. Empty when there is nothing extra.
    public var technical: [String] = []
    /// How many parts this row stands for.
    public var count = 1

    /// Rows that read the same (three HD Audio controllers, two USB hosts) become one row with a count, even when
    /// their device ids differ. `technical` keeps every id.
    public static func grouped(_ rows: [CheckRow]) -> [CheckRow] {
        var out: [CheckRow] = []
        for row in rows {
            if let i = out.firstIndex(where: { $0.item == row.item && $0.displayName == row.displayName
                                               && $0.detail == row.detail && $0.verdict == row.verdict }) {
                out[i].count += row.count
                out[i].technical += row.technical.filter { !out[i].technical.contains($0) }
            } else {
                out.append(row)
            }
        }
        return out
    }

    public init(item: String, name: String, detail: String, verdict: Verdict, part: PartVerdict?, technical: [String] = []) {
        self.item = item; self.name = name; self.detail = detail; self.verdict = verdict; self.part = part; self.technical = technical
    }

    private static let idSuffix = try! NSRegularExpression(pattern: "\\s*\\[[0-9a-fA-F]{4}:[0-9a-fA-F]{4}\\]")

    /// The name without its trailing [vvvv:dddd].
    public var displayName: String {
        let ns = name as NSString
        return Self.idSuffix.stringByReplacingMatches(in: name, range: NSRange(location: 0, length: ns.length), withTemplate: "")
            .trimmingCharacters(in: .whitespaces)
    }

    /// One sentence for VoiceOver: `{label}, {name}, {detail}. {spoken verdict}.`
    public var spokenSummary: String {
        let note = detail.isEmpty ? "" : ", \(detail)"
        let many = count > 1 ? ", \(count) of them" : ""
        return "\(Texts.partTitle(item)), \(displayName)\(many)\(note). \(verdict.spokenLabel)."
    }
}

public protocol HardwareVerdicts {
    func rows(for checks: [CheckResult]) -> [CheckRow]
}

extension HardwareVerdicts {
    /// What "Add my hardware" reports: only database verdicts, the cpu first.
    public func parts(for checks: [CheckResult]) -> [PartVerdict] {
        let all = rows(for: checks).compactMap(\.part)
        return all.filter { $0.kind == .cpu } + all.filter { $0.kind != .cpu }
    }
}

/// The core's own status and detail, used before the database is loaded and for rows it does not cover.
public struct EventStatusVerdicts: HardwareVerdicts {
    public init() {}
    public func rows(for checks: [CheckResult]) -> [CheckRow] { checks.map(Self.row) }

    static func row(_ c: CheckResult) -> CheckRow {
        var row = CheckRow(item: c.item, name: c.name, detail: c.detail, verdict: Verdict(c.status), part: nil)
        if let id = HwdbVerdicts.pciID(in: c.name) { row.technical = ["Device ID: \(hex4(id.vendor)):\(hex4(id.device))"] }
        return row
    }
}

public struct HostCPUInfo: Equatable, Sendable {
    public var vendor: String
    public var family: Int
    public var model: Int
    public init(vendor: String, family: Int, model: Int) { self.vendor = vendor; self.family = family; self.model = model }
}

public protocol HostCPU: Sendable {
    func read() -> HostCPUInfo?
}

public struct FixedHostCPU: HostCPU {
    public var info: HostCPUInfo?
    public init(_ info: HostCPUInfo?) { self.info = info }
    public func read() -> HostCPUInfo? { info }
}

/// machdep.cpu.vendor, family and model. Nil where they do not exist (Apple silicon).
public struct SysctlHostCPU: HostCPU {
    public init() {}

    public func read() -> HostCPUInfo? {
        guard let vendor = Self.string("machdep.cpu.vendor"), let family = Self.int("machdep.cpu.family"),
              let model = Self.int("machdep.cpu.model") else { return nil }
        return HostCPUInfo(vendor: vendor, family: family, model: model)
    }

    static func string(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0 else { return nil }
        var buf = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buf, &size, nil, 0) == 0 else { return nil }
        return String(cString: buf)
    }

    static func int(_ name: String) -> Int? {
        var value: Int32 = 0
        var size = MemoryLayout<Int32>.size
        guard sysctlbyname(name, &value, &size, nil, 0) == 0 else { return nil }
        return Int(value)
    }
}

/// Verdicts from compat.json. The check events carry no class code, so each kind of part gets a coarse class prefix.
public struct HwdbVerdicts: HardwareVerdicts {
    public var compat: Compat
    public var host: HostCPU

    public init(compat: Compat, host: HostCPU) { self.compat = compat; self.host = host }

    public static let classPrefix = ["storage": "01", "network": "02", "gpu": "03", "audio": "0403", "usb": "0c03"]

    private static let idRegex = try! NSRegularExpression(pattern: "[0-9a-fA-F]{4}:[0-9a-fA-F]{4}")

    /// The last vvvv:dddd in a name: "Intel I217-LM [8086:153a]" or just "8086:153a".
    public static func pciID(in name: String) -> (vendor: UInt16, device: UInt16)? {
        let ns = name as NSString
        guard let m = idRegex.matches(in: name, range: NSRange(location: 0, length: ns.length)).last else { return nil }
        let parts = ns.substring(with: m.range).split(separator: ":")
        guard parts.count == 2, let v = UInt16(parts[0], radix: 16), let d = UInt16(parts[1], radix: 16) else { return nil }
        return (v, d)
    }

    public func rows(for checks: [CheckResult]) -> [CheckRow] {
        checks.map { c in
            let detected: Detected?
            if c.item == "cpu" {
                detected = host.read().map { .cpu(vendor: $0.vendor, family: $0.family, model: $0.model, name: c.name) }
            } else if let prefix = c.classCode ?? Self.classPrefix[c.item], let id = Self.pciID(in: c.name) {
                detected = .pci(vendor: id.vendor, device: id.device, subsys: nil, cls: prefix, name: c.name)
            } else {
                detected = nil
            }
            guard let detected else { return EventStatusVerdicts.row(c) }
            let p = compat.verdict(detected)
            // Details: the technical text first, then the ids and the driver.
            var tech: [String] = []
            if let d = p.detail, !d.isEmpty { tech.append(d) }
            if let id = Self.pciID(in: c.name) { tech.append("Device ID: \(hex4(id.vendor)):\(hex4(id.device))") }
            if let cls = c.classCode { tech.append("Class: \(cls)") }
            if let kext = p.kext { tech.append("Driver: \(kext)") }
            return CheckRow(item: c.item, name: c.name, detail: p.note, verdict: Verdict(p.verdict), part: p, technical: tech)
        }
    }
}

/// The one place the database URL lives. It is the hwdb PR #5 branch for now:
/// after the merge it becomes https://raw.githubusercontent.com/summythq/anathema-hwdb/main/data/compat.json
public enum CompatSource {
    public static let url = URL(string: "https://raw.githubusercontent.com/summythq/anathema-hwdb/agent/hwdb-rust/data/compat.json")!
}

/// Online copy first (short timeout, the last good one is cached), then the cache, then the copy in the app.
public struct CompatProvider: Sendable {
    public var fetch: @Sendable (URL) async throws -> Data
    public var cacheFile: URL?
    public var bundledFile: URL?

    public init(fetch: @escaping @Sendable (URL) async throws -> Data = CompatProvider.networkFetch,
                cacheFile: URL? = CompatProvider.defaultCacheFile,
                bundledFile: URL? = CompatProvider.defaultBundledFile) {
        self.fetch = fetch; self.cacheFile = cacheFile; self.bundledFile = bundledFile
    }

    public static let networkFetch: @Sendable (URL) async throws -> Data = { url in
        var request = URLRequest(url: url)
        request.timeoutInterval = 4
        request.cachePolicy = .reloadIgnoringLocalCacheData
        let (data, response) = try await URLSession.shared.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200 else { throw URLError(.badServerResponse) }
        return data
    }

    public static var defaultCacheFile: URL? {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
            .appendingPathComponent("Anathema/compat.json")
    }

    public static var defaultBundledFile: URL? {
        if let u = Bundle.main.url(forResource: "compat", withExtension: "json") { return u }
        // Bundle.module stops the program when its resource bundle is missing, so look first.
        let name = "Anathema_AnathemaKit.bundle"
        // Test bundles keep it next to themselves, so every loaded bundle is looked at.
        let dirs = ([Bundle.main] + Bundle.allBundles).flatMap { [$0.resourceURL, $0.bundleURL, $0.bundleURL.deletingLastPathComponent()].compactMap { $0 } }
        let found = dirs.contains { FileManager.default.fileExists(atPath: $0.appendingPathComponent(name).path) }
        return found ? Bundle.module.url(forResource: "compat", withExtension: "json") : nil
    }

    /// Only schema 1 is understood: anything else counts as unreadable.
    static func parse(_ data: Data) -> Compat? {
        guard let c = try? Compat.decode(data), c.meta.schema == 1 else { return nil }
        return c
    }

    public func load() async -> Compat? {
        if let data = try? await fetch(CompatSource.url), let parsed = Self.parse(data) {
            if let cacheFile {
                try? FileManager.default.createDirectory(at: cacheFile.deletingLastPathComponent(), withIntermediateDirectories: true)
                try? data.write(to: cacheFile)
            }
            return parsed
        }
        for file in [cacheFile, bundledFile] {
            if let file, let data = try? Data(contentsOf: file), let parsed = Self.parse(data) { return parsed }
        }
        return nil
    }
}
