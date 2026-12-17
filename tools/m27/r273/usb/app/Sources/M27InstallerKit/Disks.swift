import Foundation

/// A disk or a partition the installer may erase.
public struct Target: Equatable, Identifiable, Sendable {
    public var id: String
    public var model: String
    public var size: UInt64
    public var sizeText: String
    public var kind: String
    public var contents: String
    public var erases: String
    /// The startup partition erased with it, for a partition.
    public var esp: String?
    public var isRoot: Bool
    public var isPartition: Bool

    public init(id: String, model: String, size: UInt64, sizeText: String, kind: String, contents: String, erases: String,
                esp: String? = nil, isRoot: Bool = false, isPartition: Bool = false) {
        self.id = id; self.model = model; self.size = size; self.sizeText = sizeText; self.kind = kind
        self.contents = contents; self.erases = erases; self.esp = esp; self.isRoot = isRoot; self.isPartition = isPartition
    }
}

/// `diskutil <arguments>` as its plist dictionary, nil when that failed.
public typealias Diskutil = ([String]) -> [String: Any]?

public enum Disks {
    public static let minBytes: UInt64 = 64_000_000_000
    public static let refusal = "Could not work out which disk holds the running system, so no disk is offered (refusing to guess)."

    static func str(_ v: Any?) -> String { v as? String ?? "" }
    static func num(_ v: Any?) -> UInt64 { (v as? NSNumber)?.uint64Value ?? 0 }
    static func flag(_ v: Any?) -> Bool { (v as? NSNumber)?.boolValue ?? false }
    static func dicts(_ v: Any?) -> [[String: Any]] { v as? [[String: Any]] ?? [] }

    /// whole physical disks backing the running root (APFS physical stores of /, else ParentWholeDisk)
    static func rootDisks(_ diskutil: Diskutil) -> Set<String> {
        var s = Set<String>()
        let info = diskutil(["info", "-plist", "/"])
        for st in dicts(info?["APFSPhysicalStores"]) {
            let store = str(st["APFSPhysicalStore"])
            if store.isEmpty { continue }
            let whole = str(diskutil(["info", "-plist", store])?["ParentWholeDisk"])
            if !whole.isEmpty { s.insert(whole) }
        }
        let parent = str(info?["ParentWholeDisk"])
        if s.isEmpty && !parent.isEmpty { s.insert(parent) }
        return s
    }

    /// APFS physical store partitions (diskNsM) of the container that holds /
    static func rootStores(_ diskutil: Diskutil) -> Set<String> {
        Set(dicts(diskutil(["info", "-plist", "/"])?["APFSPhysicalStores"]).map { str($0["APFSPhysicalStore"]) }.filter { !$0.isEmpty })
    }

    public static func humanSize(_ b: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: b), countStyle: .decimal)
    }

    static func friendly(_ content: String) -> String {
        if content == "EFI" { return "Startup" }
        if content == "Apple_APFS" { return "Mac" }
        return content
    }

    /// what the confirmation says is erased: the volume names that can be read, and how many partitions have none
    static func erases(_ names: [String], unnamed: Int) -> String {
        let u = unnamed == 1 ? "1 partition whose name we can't read" : "\(unnamed) partitions whose names we can't read"
        if names.isEmpty { return unnamed > 0 ? u : "the whole disk (no partitions found)" }
        let n = names.joined(separator: ", ")
        return unnamed > 0 ? "\(n), and \(u)" : n
    }

    static func model(_ info: [String: Any]?) -> String {
        var m = str(info?["MediaName"])
        if m.isEmpty { m = str(info?["IORegistryEntryName"]) }
        return m.isEmpty ? "(unknown)" : m
    }

    /// The disks and partitions on offer, and why there are none when the list was refused.
    public static func candidates(dry: Bool, diskutil: Diskutil) -> (targets: [Target], note: String?) {
        let roots = rootDisks(diskutil)
        if roots.isEmpty && !dry { return ([], refusal) }
        let phys = diskutil(["list", "-plist", "physical"])
        let all = diskutil(["list", "-plist"])
        // map APFS physical store id -> volume names, so APFS partitions show what is inside
        var volsByStore: [String: [String]] = [:]
        for e in dicts(all?["AllDisksAndPartitions"]) {
            let names = dicts(e["APFSVolumes"]).map { str($0["VolumeName"]) }.filter { !$0.isEmpty }
            for ps in dicts(e["APFSPhysicalStores"]) { volsByStore[str(ps["DeviceIdentifier"])] = names }
        }
        let rootStores = rootStores(diskutil)
        // the stick ESP: the EFI partition on the disk backing /. A target partition's ESP must not be it and not be smaller.
        var stickESP = "", stickESPSize: UInt64 = 0
        for d in dicts(phys?["AllDisksAndPartitions"]) where roots.contains(str(d["DeviceIdentifier"])) {
            for p in dicts(d["Partitions"]) where stickESP.isEmpty && str(p["Content"]) == "EFI" {
                stickESP = str(p["DeviceIdentifier"]); stickESPSize = num(p["Size"])
            }
        }
        var out: [Target] = []
        for d in dicts(phys?["AllDisksAndPartitions"]) {
            let ident = str(d["DeviceIdentifier"])
            if ident.isEmpty { continue }
            let isRoot = roots.contains(ident)
            let info = diskutil(["info", "-plist", ident])
            if !flag(info?["WholeDisk"]) { continue }
            // Partition targets: erase only one partition, its ESP is the EFI partition right before it. Allowed on the
            // very disk that holds the running system (stick and target share one disk), never the stick's own APFS
            // store or ESP.
            if !stickESP.isEmpty {
                let dmodel = model(info)
                let plist = dicts(d["Partitions"])
                for i in plist.indices.dropFirst() {
                    let p = plist[i], prev = plist[i - 1]
                    let pid = str(p["DeviceIdentifier"]), content = str(p["Content"])
                    if pid.isEmpty || content == "EFI" || rootStores.contains(pid) { continue }
                    if str(prev["Content"]) != "EFI" { continue }
                    // an Apple_APFS-typed partition with no container is claimed by the APFS driver and cannot be
                    // erased (install-to-disk.sh refuses it): don't offer it
                    if content == "Apple_APFS" && volsByStore[pid] == nil { continue }
                    let eid = str(prev["DeviceIdentifier"])
                    if eid.isEmpty || eid == stickESP || num(prev["Size"]) < stickESPSize { continue }
                    let psize = num(p["Size"])
                    if psize < minBytes { continue }
                    if let pinfo = diskutil(["info", "-plist", pid]),
                       flag(pinfo["WholeDisk"]) || str(pinfo["VirtualOrPhysical"]) == "Virtual" { continue }
                    var pname = str(p["VolumeName"])
                    if let vols = volsByStore[pid], pname.isEmpty, !vols.isEmpty { pname = vols.joined(separator: ", ") }
                    let esp = "\(eid), \(humanSize(num(prev["Size"])))"
                    let named = pname.isEmpty ? "" : " \"\(pname)\""
                    out.append(Target(
                        id: pid,
                        model: "\(dmodel) \u{2014} partition \(pname.isEmpty ? friendly(content) : pname)",
                        size: psize, sizeText: humanSize(psize),
                        kind: "\(flag(info?["Internal"]) ? "internal" : "external") partition",
                        contents: "Erases \(pid) \(friendly(content))\(named) and the startup partition before it (\(esp))",
                        erases: erases(pname.isEmpty ? [] : [pname], unnamed: pname.isEmpty ? 1 : 0),
                        esp: esp, isPartition: true))
                }
            }
            if isRoot && !dry { continue }
            let size = num(info?["TotalSize"] ?? d["Size"])
            if size < minBytes { continue }
            let removable = flag(info?["RemovableMedia"]) || flag(info?["Removable"]) || flag(info?["Ejectable"])
            var parts: [String] = [], names: [String] = []
            var unnamed = 0
            for p in dicts(d["Partitions"]) {
                let pid = str(p["DeviceIdentifier"]), content = str(p["Content"])
                var name = str(p["VolumeName"])
                if let vols = volsByStore[pid], name.isEmpty, !vols.isEmpty { name = vols.joined(separator: ", ") }
                if name.isEmpty { unnamed += 1 } else { names.append(name) }
                parts.append("\(pid) \(friendly(content))\(name.isEmpty ? "" : " \"\(name)\"")")
            }
            var kind = "\(flag(info?["Internal"]) ? "internal" : "external")\(removable ? ", removable" : "")"
            if isRoot { kind = "RUNNING SYSTEM" }
            out.append(Target(
                id: ident, model: model(info), size: size, sizeText: humanSize(size), kind: kind,
                contents: parts.isEmpty ? "(no partitions)" : parts.joined(separator: "; "),
                erases: erases(names, unnamed: unnamed), isRoot: isRoot))
        }
        out.sort { $0.id.compare($1.id, options: .numeric) == .orderedAscending }
        return (out, nil)
    }

    /// The look again before erasing: the same disks, under the same names, with the same size and contents.
    public static func unchanged(_ shown: [Target], _ now: [Target]) -> Bool {
        shown.map(\.id) == now.map(\.id) && shown.map(\.model) == now.map(\.model)
            && shown.map(\.size) == now.map(\.size) && shown.map(\.contents) == now.map(\.contents)
    }
}
