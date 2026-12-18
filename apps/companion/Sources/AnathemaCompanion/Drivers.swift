import AppKit
import Foundation
import AnathemaKit

/// The hardware driver rules are matched against. It stays on this Mac.
struct HardwareSnapshot: Equatable, Sendable {
    var pci: [DriverMatch.PCI] = []
    var usb: [DriverMatch.USB] = []
    var acpi: Set<String> = []
    var cpuVendor: String? = nil
    var cpuFeatures: Set<String> = []

    /// Any rule within a kind matches, every kind present must match.
    func matches(_ m: DriverMatch) -> Bool {
        if m.pci.isEmpty && m.acpi.isEmpty && m.usb.isEmpty && m.cpu == nil { return false }
        if !m.pci.isEmpty && !m.pci.contains(where: { rule in
            pci.contains { $0.vendor == rule.vendor && $0.device == rule.device && (rule.subsystem == nil || rule.subsystem == $0.subsystem) }
        }) { return false }
        if !m.acpi.isEmpty && !m.acpi.contains(where: acpi.contains) { return false }
        if !m.usb.isEmpty && !m.usb.contains(where: usb.contains) { return false }
        if let cpu = m.cpu {
            if let vendor = cpu.vendor, vendor != cpuVendor { return false }
            if !cpu.features.allSatisfy(cpuFeatures.contains) { return false }
        }
        return true
    }

    private static func hex(_ v: UInt32) -> String? { v <= 0xffff ? String(format: "%04x", v) : nil }

    /// Pure: registry property dictionaries and sysctl texts in.
    static func parse(pci: [[String: Any]], usb: [[String: Any]], acpi: [[String: Any]], cpuVendor: String?, cpuFeatures: [String]) -> HardwareSnapshot {
        var out = HardwareSnapshot(cpuVendor: cpuVendor)
        func id(_ v: Any?) -> String? { HardwareParsing.littleEndian(v).flatMap(hex) }
        out.pci = pci.compactMap { e in
            guard let vendor = id(e["vendor-id"]), let device = id(e["device-id"]) else { return nil }
            var subsystem: String?
            if let v = id(e["subsystem-vendor-id"]), let d = id(e["subsystem-id"]) { subsystem = "\(v):\(d)" }
            return .init(vendor: vendor, device: device, subsystem: subsystem)
        }
        out.usb = usb.compactMap { e in
            guard let v = (e["idVendor"] as? NSNumber).flatMap({ hex($0.uint32Value) }),
                  let p = (e["idProduct"] as? NSNumber).flatMap({ hex($0.uint32Value) }) else { return nil }
            return .init(vendor: v, product: p)
        }
        for value in acpi.flatMap(\.values) {
            // "compatible" holds several NUL separated names
            let text = (value as? Data).map { String(decoding: $0, as: UTF8.self) } ?? value as? String ?? ""
            out.acpi.formUnion(text.split(separator: "\0").map(String.init))
        }
        out.cpuFeatures = Set(cpuFeatures.flatMap { $0.lowercased().split(whereSeparator: \.isWhitespace).map(String.init) })
        return out
    }

    static func read() -> HardwareSnapshot {
        let names: Set<String> = ["name", "_HID", "_CID", "compatible"]
        return parse(pci: Native.properties(of: "IOPCIDevice", keys: ["vendor-id", "device-id", "subsystem-vendor-id", "subsystem-id"]),
                     usb: Native.properties(of: "IOUSBHostDevice", keys: ["idVendor", "idProduct"]),
                     acpi: Native.properties(of: "IOPlatformDevice", keys: names) + Native.acpiPlane(keys: names),
                     cpuVendor: Native.sysctlString("machdep.cpu.vendor"),
                     cpuFeatures: ["features", "leaf7_features", "extfeatures"].compactMap { Native.sysctlString("machdep.cpu.\($0)") })
    }
}

extension Native {
    /// Every entry of the IOACPIPlane, with its own name under "entry".
    static func acpiPlane(keys: Set<String>) -> [[String: Any]] {
        var iterator: io_iterator_t = 0
        guard IORegistryCreateIterator(kIOMainPortDefault, "IOACPIPlane", IOOptionBits(kIORegistryIterateRecursively), &iterator) == KERN_SUCCESS else { return [] }
        defer { IOObjectRelease(iterator) }
        var out: [[String: Any]] = []
        var entry = IOIteratorNext(iterator)
        while entry != 0 {
            var found: [String: Any] = [:]
            for key in keys {
                found[key] = IORegistryEntryCreateCFProperty(entry, key as CFString, kCFAllocatorDefault, 0)?.takeRetainedValue()
            }
            var name = [CChar](repeating: 0, count: 128)
            if IORegistryEntryGetName(entry, &name) == KERN_SUCCESS {
                found["entry"] = String(decoding: name.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
            }
            out.append(found)
            IOObjectRelease(entry)
            entry = IOIteratorNext(iterator)
        }
        return out
    }
}

/// Hands over to Anathema Installer, which adds staged drivers and new macOS builds.
protocol InstallerOpener: Sendable {
    var isAvailable: Bool { get }
    func open() async -> Bool
}

/// The native form of `open -n -b net.summyt.anathema.installer --args --update`.
struct AnathemaInstaller: InstallerOpener {
    static let bundleID = "net.summyt.anathema.installer"
    static let arguments = ["--update"]
    var find: @Sendable (String) -> URL? = { NSWorkspace.shared.urlForApplication(withBundleIdentifier: $0) }
    var launch: @Sendable (URL, [String]) async -> Bool = { app, arguments in
        let config = NSWorkspace.OpenConfiguration()
        config.createsNewApplicationInstance = true
        config.arguments = arguments
        return await withCheckedContinuation { done in
            NSWorkspace.shared.openApplication(at: app, configuration: config) { _, error in done.resume(returning: error == nil) }
        }
    }

    var isAvailable: Bool { find(Self.bundleID) != nil }

    func open() async -> Bool {
        guard let app = find(Self.bundleID) else { return false }
        return await launch(app, Self.arguments)
    }
}
