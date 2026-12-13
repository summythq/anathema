import Foundation

// A port of crates/anathema-hwdb/src/compat.rs (the lookup and the "add my hardware" URL).
// Same semantics and same note strings. Verdicts come from compat.json and are never made up here.

public enum HwVerdict: String, Decodable, Equatable, Sendable {
    case supported, partial, untested, unsupported

    var rank: Int {
        switch self {
        case .supported: return 3
        case .partial: return 2
        case .untested: return 1
        case .unsupported: return 0
        }
    }
}

public struct HwEntry: Decodable, Equatable, Sendable {
    public var kext: String?
    /// A plain sentence for the user.
    public var note: String
    /// The technical text behind it. Absent in older files.
    public var detail: String?
    public var v: HwVerdict
}

public struct ClassRule: Decodable, Equatable, Sendable {
    /// 2, 4 or 6 hex digits of the PCI class code
    public var cls: String
    public var kext: String?
    public var note: String
    public var detail: String?
    public var v: HwVerdict

    enum CodingKeys: String, CodingKey { case cls = "class"; case kext, note, detail, v }
}

public struct CpuRule: Decodable, Equatable, Sendable {
    public var vendor: String
    public var family: Int
    /// Empty means any model.
    public var models: [Int]
    public var name: String
    public var note: String
    public var detail: String?
    public var verdict: HwVerdict

    enum CodingKeys: String, CodingKey { case vendor, family, models, name, note, detail, verdict }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        vendor = try c.decode(String.self, forKey: .vendor)
        family = try c.decode(Int.self, forKey: .family)
        models = try c.decodeIfPresent([Int].self, forKey: .models) ?? []
        name = try c.decode(String.self, forKey: .name)
        note = try c.decode(String.self, forKey: .note)
        detail = try c.decodeIfPresent(String.self, forKey: .detail)
        verdict = try c.decode(HwVerdict.self, forKey: .verdict)
    }
}

public struct CompatMeta: Decodable, Equatable, Sendable {
    public var kdk: String
    public var note: String
    public var schema: Int
}

public struct Compat: Decodable, Sendable {
    public var classes: [ClassRule]
    public var cpu: [CpuRule]
    public var meta: CompatMeta
    public var pci: [String: HwEntry]
    public var usb: [String: HwEntry]

    public static func decode(_ data: Data) throws -> Compat {
        try JSONDecoder().decode(Compat.self, from: data)
    }
}

public enum Detected: Equatable, Sendable {
    case pci(vendor: UInt16, device: UInt16, subsys: UInt32?, cls: String?, name: String?)
    case usb(vid: UInt16, pid: UInt16, name: String?)
    case cpu(vendor: String, family: Int, model: Int, name: String?)
}

public enum PartKind: String, Equatable, Sendable { case pci, usb, cpu }

public struct PartVerdict: Equatable, Sendable {
    public var id: String
    public var kext: String?
    public var kind: PartKind
    public var name: String
    /// The plain sentence to show.
    public var note: String
    /// The technical text, for Details and for maintainers.
    public var detail: String? = nil
    public var verdict: HwVerdict
}

public struct MachineInfo: Equatable, Sendable {
    public var machine: String?
    public var board: String?
    public init(machine: String? = nil, board: String? = nil) { self.machine = machine; self.board = board }
}

func hex4(_ v: UInt16) -> String { String(format: "%04x", v) }

func normVendor(_ v: String) -> String {
    let l = v.lowercased()
    if l.contains("intel") { return "intel" }
    if l.contains("amd") || l.contains("authenticamd") { return "amd" }
    return "other"
}

/// The best rule among the longest ones: highest rank, and a hand-written rule beats a generic one.
/// Ties go to the last element, as Rust's `max_by_key` does.
func bestClass(_ rules: [ClassRule]) -> ClassRule? {
    guard let len = rules.map({ $0.cls.count }).max() else { return nil }
    var best: ClassRule?
    var bestKey = (-1, false)
    for r in rules where r.cls.count == len {
        let key = (r.v.rank, !(r.detail ?? r.note).hasPrefix("generic class match"))
        if best == nil || key.0 > bestKey.0 || (key.0 == bestKey.0 && (key.1 || !bestKey.1)) {
            best = r; bestKey = key
        }
    }
    return best
}

extension Compat {
    /// The most specific class rule that fits; among equally specific ones a hand-written note beats a generic one.
    func pciClass(_ cls: String) -> ClassRule? {
        let cls = cls.lowercased()
        return bestClass(classes.filter { cls.hasPrefix($0.cls) })
            // we know only 2 or 4 digits and the rule needs more: it may apply
            ?? bestClass(classes.filter { !cls.isEmpty && $0.cls.hasPrefix(cls) })
    }

    public func verdict(_ d: Detected) -> PartVerdict {
        switch d {
        case .pci(let vendor, let device, let subsys, let cls, let name):
            let id = "\(hex4(vendor)):\(hex4(device))"
            let full = subsys.map { "\(id):\(hex4(UInt16($0 & 0xFFFF))):\(hex4(UInt16($0 >> 16)))" }
            let name = name ?? ""
            if let e = full.flatMap({ pci[$0] }) ?? pci[id] {
                return PartVerdict(id: id, kext: e.kext, kind: .pci, name: name, note: e.note, detail: e.detail, verdict: e.v)
            }
            if let c = cls, let r = pciClass(c) {
                let partial = c.count < r.cls.count
                let caveat = "class code only partly known, may not apply"
                let detail = partial ? [r.detail, caveat].compactMap { $0 }.joined(separator: " (") + (r.detail == nil ? "" : ")") : r.detail
                return PartVerdict(id: id, kext: r.kext, kind: .pci, name: name, note: r.note, detail: detail, verdict: r.v)
            }
            return PartVerdict(id: id, kext: nil, kind: .pci, name: name, note: "No driver for this yet",
                               detail: "no kext in Anathema's kernel collection matches this device", verdict: .unsupported)
        case .usb(let vid, let pid, let name):
            let id = "\(hex4(vid)):\(hex4(pid))"
            let name = name ?? ""
            if let e = usb[id] {
                return PartVerdict(id: id, kext: e.kext, kind: .usb, name: name, note: e.note, detail: e.detail, verdict: e.v)
            }
            return PartVerdict(id: id, kext: nil, kind: .usb, name: name, note: "Not tested yet. Keyboards, mice and drives may still work",
                               detail: "no vid:pid entry; the class drivers in the collection (HID, hub, mass storage) may still bind it",
                               verdict: .untested)
        case .cpu(let vendor, let family, let model, let name):
            let id = "\(normVendor(vendor)):\(family):0x\(String(model, radix: 16))"
            let name = name ?? ""
            let rule = cpu.first { normVendor($0.vendor) == normVendor(vendor) && $0.family == family && ($0.models.isEmpty || $0.models.contains(model)) }
            if let r = rule {
                return PartVerdict(id: id, kext: nil, kind: .cpu, name: name.isEmpty ? r.name : name, note: r.note, detail: r.detail, verdict: r.verdict)
            }
            return PartVerdict(id: id, kext: nil, kind: .cpu, name: name, note: "Not tested yet",
                               detail: "this cpu family and model are not in the database", verdict: .untested)
        }
    }
}

public enum Hwdb {
    public static let repoURL = "https://github.com/summythq/anathema-hwdb"
    static let maxBodyParts = 40
    static let maxURL = 7000

    /// Percent-encodes everything except RFC 3986 unreserved characters.
    public static func urlEncode(_ s: String) -> String {
        var out = ""
        for b in s.utf8 {
            switch b {
            case UInt8(ascii: "a")...UInt8(ascii: "z"), UInt8(ascii: "A")...UInt8(ascii: "Z"), UInt8(ascii: "0")...UInt8(ascii: "9"),
                 UInt8(ascii: "-"), UInt8(ascii: "_"), UInt8(ascii: "."), UInt8(ascii: "~"):
                out.append(Character(Unicode.Scalar(b)))
            default:
                out += String(format: "%%%02X", b)
            }
        }
        return out
    }

    /// A GitHub new-issue URL for the "Hardware report" template, with the machine, CPU and device ids filled from `parts`.
    public static func issueURL(repo: String, machine: MachineInfo, parts: [PartVerdict]) -> String {
        let cpuPart = parts.first { $0.kind == .cpu }
        let cpu = cpuPart.map { $0.name.isEmpty ? $0.id : $0.name }
        let focus = parts.first { $0.kind != .cpu && $0.verdict != .supported } ?? parts.first { $0.kind != .cpu }
        let title: String
        if let p = focus {
            title = "[hw] \(p.id)\(p.name.isEmpty ? "" : " \(p.name)"): works / partial / fails"
        } else {
            title = "[hw] <vendor:device> <name>: works / partial / fails"
        }
        var n = min(maxBodyParts, parts.count)
        while true {
            let url = buildURL(repo: repo, title: title, body: body(machine: machine, cpu: cpu, parts: parts, n: n))
            if url.utf8.count <= maxURL || n == 0 { return url }
            n = max(0, n - 5)
        }
    }

    static func body(machine: MachineInfo, cpu: String?, parts: [PartVerdict], n: Int) -> String {
        var lines = ""
        for p in parts.prefix(n) {
            let kext = p.kext.map { " (\($0))" } ?? ""
            // For maintainers: the sentence users saw and the technical text behind it.
            var text = ""
            if !p.note.isEmpty { text += "; note: \(p.note)" }
            if let d = p.detail, !d.isEmpty { text += "; detail: \(d)" }
            lines += "\(p.kind.rawValue) \(p.id)\(p.name.isEmpty ? "" : " ")\(p.name): hwdb says \(p.verdict.rawValue)\(kext)\(text)\n"
        }
        if parts.count > n { lines += "(+\(parts.count - n) more not listed)\n" }
        return "**Machine** (make and model, or \"custom build\"):\n\(machine.machine ?? "")\n\n"
            + "**Board and BIOS/UEFI version**:\n\(machine.board ?? "")\n\n"
            + "**CPU**:\n\(cpu ?? "")\n\n"
            + "**Device and ids** (output of `lspci -nn` / `lspci -nnv`, or the Windows Hardware Ids):\n\n```\n\(lines)```\n\n"
            + "**What you tested** (for example: detected, link up, DHCP, sustained transfer, sleep):\n\n"
            + "**Result** (works / partly works / does not work / not tried), with the Anathema version or commit:\n\n"
            + "**Logs** (boot log, `ioreg -l` excerpt, `kextstat`, serial output):\n\n```\n```\n"
    }

    static func buildURL(repo: String, title: String, body: String) -> String {
        var r = repo
        while r.hasSuffix("/") { r.removeLast() }
        return "\(r)/issues/new?template=hardware-report.md&labels=hardware-report&title=\(urlEncode(title))&body=\(urlEncode(body))"
    }
}
