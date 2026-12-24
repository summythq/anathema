import Foundation
import IOKit
import AnathemaKit

/// What the This Mac screen shows, before any hardware verdicts.
struct SystemInfo: Equatable, Sendable {
    var macOSVersion: String
    var macOSBuild: String
    var loader: String
    var drivers: String
    var core: String
    /// Processor, memory and PCI parts in the shape the installer's check screen uses.
    var parts: [CheckResult]
    var machine: MachineInfo
    var host: HostCPUInfo?
    /// /Library/Anathema/install.json, when the image or the update helper wrote one.
    var install: InstallInfo? = nil

    static let unknown = "unknown"

    var header: String { "macOS \(macOSVersion) (\(macOSBuild))" }

    /// The version lines of the dashboard: real install facts when install.json exists, else what the app was built with.
    func versionRows(locale: Locale = .current) -> [(title: String, value: String)] {
        guard let install else {
            return [("Startup", loader), ("Drivers", drivers), ("System files", core)]
        }
        return [("System", install.systemText),
                ("Loader", install.components["loader"] ?? loader),
                ("Drivers", InstallInfo.shown(install.components["kexts"] ?? drivers)),
                ("macOS", "\(macOSVersion) (\(macOSBuild))"),
                ("Last update", install.updated.map { UpdateText.day($0, locale: locale) } ?? "Not updated yet")]
    }

    /// Shown until the first read finishes.
    static let empty = SystemInfo(macOSVersion: unknown, macOSBuild: unknown, loader: unknown, drivers: unknown, core: unknown,
                                  parts: [], machine: MachineInfo(), host: nil)
}

protocol SystemInfoProvider: Sendable {
    func read() -> SystemInfo
}

/// One PCI device as the registry reports it.
struct PCIDevice: Equatable, Sendable {
    var vendor: UInt16
    var device: UInt16
    /// The 24 bit class code: base class, subclass, interface.
    var classCode: UInt32
    var model: String?

    var id: String { String(format: "%04x:%04x", vendor, device) }
}

enum HardwareParsing {
    /// "vendor-id", "device-id" and "class-code" are 4 byte little endian Data. Anything else is skipped.
    static func littleEndian(_ value: Any?) -> UInt32? {
        guard let d = value as? Data, d.count >= 2 else { return nil }
        var out: UInt32 = 0
        for (i, b) in d.prefix(4).enumerated() { out |= UInt32(b) << (8 * UInt32(i)) }
        return out
    }

    static func text(_ value: Any?) -> String? {
        let s: String?
        if let d = value as? Data { s = String(decoding: d.prefix { $0 != 0 }, as: UTF8.self) } else { s = value as? String }
        let t = s?.trimmingCharacters(in: .whitespacesAndNewlines)
        return t?.isEmpty == false ? t : nil
    }

    /// Pure: property dictionaries in, devices out. Duplicates (the same id seen twice) are kept once.
    static func parse(_ entries: [[String: Any]]) -> [PCIDevice] {
        var seen = Set<String>()
        var out: [PCIDevice] = []
        for e in entries {
            guard let v = littleEndian(e["vendor-id"]), let d = littleEndian(e["device-id"]), v <= 0xffff, d <= 0xffff else { continue }
            let cls = (littleEndian(e["class-code"]) ?? 0) & 0xffffff
            let dev = PCIDevice(vendor: UInt16(v), device: UInt16(d), classCode: cls, model: text(e["model"]))
            if seen.insert(dev.id + String(cls)).inserted { out.append(dev) }
        }
        return out
    }

    /// The installer's item names, which pick the class rule in the hardware database.
    static func item(forClass code: UInt32) -> String? {
        switch (code >> 16, (code >> 8) & 0xff) {
        case (0x01, _): return "storage"
        case (0x02, _): return "network"
        case (0x03, _): return "gpu"
        case (0x04, 0x03): return "audio"
        case (0x0c, 0x03): return "usb"
        default: return nil
        }
    }

    static let vendors: [UInt16: String] = [
        0x8086: "Intel", 0x10de: "NVIDIA", 0x1002: "AMD", 0x1022: "AMD", 0x14e4: "Broadcom", 0x10ec: "Realtek",
        0x144d: "Samsung", 0x15b7: "SanDisk", 0x1b21: "ASMedia", 0x168c: "Qualcomm Atheros", 0x1969: "Qualcomm Atheros",
        0x14c3: "MediaTek", 0x1c5c: "SK hynix", 0x1987: "Phison", 0xc0a9: "Micron", 0x1b4b: "Marvell", 0x1106: "VIA", 0x1912: "Renesas",
    ]

    static func kindLabel(_ item: String) -> String {
        switch item {
        case "storage": return "storage controller"
        case "network": return "network controller"
        case "gpu": return "graphics"
        case "audio": return "audio"
        case "usb": return "USB controller"
        default: return "device"
        }
    }

    /// "Intel network controller [8086:153a]", or the model string when the registry has one.
    static func name(_ d: PCIDevice, item: String) -> String {
        let base = d.model ?? "\(vendors[d.vendor] ?? "Unknown") \(kindLabel(item))"
        return "\(base) [\(d.id)]"
    }

    static func parts(devices: [PCIDevice]) -> [CheckResult] {
        devices.compactMap { d in
            item(forClass: d.classCode).map {
                CheckResult(item: $0, name: name(d, item: $0), status: .unknown, detail: "", classCode: String(format: "%06x", d.classCode))
            }
        }
    }

    /// Parts in the installer's order: processor, memory, then devices.
    static func order(_ parts: [CheckResult]) -> [CheckResult] {
        parts.enumerated().sorted {
            let a = CheckResult.partOrder.firstIndex(of: $0.element.item) ?? 99, b = CheckResult.partOrder.firstIndex(of: $1.element.item) ?? 99
            return a == b ? $0.offset < $1.offset : a < b
        }.map(\.element)
    }
}

/// Native reads only: IOKit for the PCI devices and sysctlbyname for the rest.
enum Native {
    static func sysctlString(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0 else { return nil }
        var buf = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buf, &size, nil, 0) == 0 else { return nil }
        return String(decoding: buf.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }

    static func sysctlInt64(_ name: String) -> Int64? {
        var value: Int64 = 0
        var size = MemoryLayout<Int64>.size
        guard sysctlbyname(name, &value, &size, nil, 0) == 0 else { return nil }
        return value
    }

    /// Only the keys the dashboard needs are kept, so nothing like a serial number is ever held.
    static func pciProperties() -> [[String: Any]] {
        properties(of: "IOPCIDevice", keys: ["vendor-id", "device-id", "class-code", "model"])
    }

    static func properties(of serviceClass: String, keys: Set<String>) -> [[String: Any]] {
        var iterator: io_iterator_t = 0
        guard IOServiceGetMatchingServices(kIOMainPortDefault, IOServiceMatching(serviceClass), &iterator) == KERN_SUCCESS else { return [] }
        defer { IOObjectRelease(iterator) }
        var out: [[String: Any]] = []
        var entry = IOIteratorNext(iterator)
        while entry != 0 {
            var unmanaged: Unmanaged<CFMutableDictionary>?
            if IORegistryEntryCreateCFProperties(entry, &unmanaged, kCFAllocatorDefault, 0) == KERN_SUCCESS,
               let all = unmanaged?.takeRetainedValue() as? [String: Any] {
                out.append(all.filter { keys.contains($0.key) })
            }
            IOObjectRelease(entry)
            entry = IOIteratorNext(iterator)
        }
        return out
    }
}

struct RealSystemInfo: SystemInfoProvider {
    var bundle: BundleFacts = .load()
    var installFile: URL = HelperPaths.system.installJSON

    func read() -> SystemInfo {
        var parts: [CheckResult] = []
        let host = SysctlHostCPU().read()
        let brand = Native.sysctlString("machdep.cpu.brand_string") ?? Native.sysctlString("hw.model") ?? SystemInfo.unknown
        parts.append(CheckResult(item: "cpu", name: brand, status: .unknown, detail: ""))
        if let mem = Native.sysctlInt64("hw.memsize") {
            parts.append(CheckResult(item: "ram", name: Safety.formatSize(Int(mem)), status: .unknown, detail: ""))
        }
        parts += HardwareParsing.parts(devices: HardwareParsing.parse(Native.pciProperties()))
        let install = InstallInfo.load(from: installFile)
        return SystemInfo(macOSVersion: Native.sysctlString("kern.osproductversion") ?? SystemInfo.unknown,
                          macOSBuild: Native.sysctlString("kern.osversion") ?? SystemInfo.unknown,
                          loader: install?.components["loader"] ?? bundle.loader,
                          drivers: install?.components["kexts"] ?? bundle.drivers, core: bundle.core,
                          parts: HardwareParsing.order(parts),
                          machine: MachineInfo(machine: Native.sysctlString("hw.model"), board: nil), host: host, install: install)
    }
}

/// The versions of the loader, drivers and core files, from Resources/bundle.json.
struct BundleFacts: Equatable, Sendable {
    var loader = SystemInfo.unknown
    var drivers = SystemInfo.unknown
    var core = SystemInfo.unknown

    static func parse(_ data: Data?) -> BundleFacts {
        guard let data, let o = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return BundleFacts() }
        func s(_ keys: String...) -> String {
            for k in keys { if let v = o[k] as? String, !v.isEmpty { return v } }
            return SystemInfo.unknown
        }
        return BundleFacts(loader: s("loader"), drivers: s("drivers", "assets"), core: s("core"))
    }

    static func load() -> BundleFacts {
        parse(AppVersion.bundleJSON.flatMap { try? Data(contentsOf: $0) })
    }
}

/// Canned Haswell Dell data, the same machine as the installer's mock.
struct MockSystemInfo: SystemInfoProvider {
    /// True when there is an update to undo.
    var hasPrevious = false

    static func install(hasPrevious: Bool) -> InstallInfo {
        InstallInfo(system: "1.0.0", build: "a1b2c3d", built: "2026-12-14",
                    components: ["loader": "1.2.0", "kexts": "2026.12.1", "kernel": "27.3 (26C5056a)"],
                    previous: hasPrevious ? .init(system: "0.9.0", components: ["loader": "1.1.0", "kexts": "2026.11.2"]) : nil,
                    updated: hasPrevious ? Date(timeIntervalSince1970: 1_797_327_000) : nil)
    }

    func read() -> SystemInfo {
        let keep: Set<String> = ["cpu", "ram", "storage", "network", "gpu", "audio", "usb"]
        return SystemInfo(macOSVersion: "27.3", macOSBuild: "27D5105a", loader: "1.2.0", drivers: "2026.12.1", core: "0.9.0",
                          parts: HardwareParsing.order(MockData.checks(bad: false).filter { keep.contains($0.item) }),
                          machine: MachineInfo(machine: "Dell OptiPlex 9020", board: nil), host: MockData.hostCPU.info,
                          install: Self.install(hasPrevious: hasPrevious))
    }
}
