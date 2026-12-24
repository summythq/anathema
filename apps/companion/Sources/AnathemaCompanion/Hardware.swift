import Foundation
import AnathemaKit

/// One entry of the IORegistry with only what the report needs. A serial number is never read into it.
struct RegNode: Equatable, Sendable {
    var className = ""
    /// Which of the classes in `RegNode.interesting` this entry is or inherits from.
    var kinds: Set<String> = []
    var bundle: String?
    var vendor: UInt32?
    var device: UInt32?
    var subVendor: UInt32?
    var subDevice: UInt32?
    var classCode: UInt32?
    var model: String?
    var usbVendor: Int?
    var usbProduct: Int?
    var usbClass: Int?
    var interfaceClass: Int?
    var codec: UInt32?
    /// The sizes of the card's memory windows.
    var windows: [UInt64] = []
    var children: [RegNode] = []

    static let interesting = ["IOPCIDevice", "IOUSBHostDevice", "IOUSBHostInterface", "IONetworkInterface", "IO80211Interface",
                              "IOAccelerator", "IOAudioEngine"]

    init(className: String = "", kinds: Set<String> = [], properties p: [String: Any] = [:], children: [RegNode] = []) {
        self.className = className
        self.kinds = kinds
        self.children = children
        func le(_ key: String) -> UInt32? { HardwareParsing.littleEndian(p[key]) }
        func int(_ key: String) -> Int? { (p[key] as? NSNumber)?.intValue }
        bundle = p["CFBundleIdentifier"] as? String
        vendor = le("vendor-id"); device = le("device-id"); classCode = le("class-code").map { $0 & 0xffffff }
        subVendor = le("subsystem-vendor-id"); subDevice = le("subsystem-id")
        model = HardwareParsing.text(p["model"])
        usbVendor = int("idVendor"); usbProduct = int("idProduct"); usbClass = int("bDeviceClass")
        interfaceClass = int("bInterfaceClass")
        codec = (p["IOHDACodecVendorID"] as? NSNumber)?.uint32Value
        windows = (p["IODeviceMemory"] as? [Any] ?? []).compactMap { entry in
            let d = (entry as? [Any])?.first as? [String: Any] ?? entry as? [String: Any]
            return (d?["length"] as? NSNumber)?.uint64Value
        }
    }

    /// The keys asked of the registry. Nothing else is kept.
    static let keys: Set<String> = ["CFBundleIdentifier", "vendor-id", "device-id", "class-code", "subsystem-vendor-id", "subsystem-id",
                                    "model", "idVendor", "idProduct", "bDeviceClass", "bInterfaceClass", "IOHDACodecVendorID", "IODeviceMemory"]

    /// Everything below this entry that still belongs to the same device.
    var descendants: [RegNode] {
        children.filter { !$0.kinds.contains("IOPCIDevice") && !$0.kinds.contains("IOUSBHostDevice") }.flatMap { [$0] + $0.descendants }
    }
}

struct ScreenInfo: Equatable, Sendable {
    var width: Int
    var height: Int
    /// 0 when the screen does not say.
    var hertz: Int
    var builtIn: Bool
}

/// Everything the report is made from.
struct PCSnapshot: Equatable, Sendable {
    var macOSVersion = SystemInfo.unknown
    var macOSBuild = SystemInfo.unknown
    /// The installed system, from install.json. Not the app's version.
    var anathema = SystemInfo.unknown
    var app = SystemInfo.unknown
    var build = SystemInfo.unknown
    var loader = SystemInfo.unknown
    var drivers = SystemInfo.unknown
    var core = SystemInfo.unknown
    var boardVendor: String?
    var board: String?
    var bios: String?
    var processor = SystemInfo.unknown
    var memory: Int64 = 0
    var pci: [RegNode] = []
    var usb: [RegNode] = []
    var codecs: [UInt32] = []
    var screens: [ScreenInfo] = []
    /// Names only.
    var crashes: [String] = []
    /// macOS offers at least one graphics device to apps.
    var hasMetal = false
}

enum PartKindName: Int, CaseIterable, Comparable, Sendable {
    case graphics, wired, wifi, sound, bluetooth, storage, usbController, usbDevice

    static func < (a: Self, b: Self) -> Bool { a.rawValue < b.rawValue }

    /// What to call one with no name of its own, after the maker's.
    var chip: String {
        switch self {
        case .graphics: return "graphics card"
        case .wired: return "network chip"
        case .wifi: return "Wi-Fi chip"
        case .sound: return "sound chip"
        case .bluetooth: return "Bluetooth chip"
        case .storage: return "drive controller"
        case .usbController: return "USB controller"
        case .usbDevice: return "device"
        }
    }

    var title: String {
        switch self {
        case .graphics: return "Graphics"
        case .wired: return "Network"
        case .wifi: return "Wi-Fi"
        case .sound: return "Sound"
        case .bluetooth: return "Bluetooth"
        case .storage: return "Storage"
        case .usbController: return "USB ports"
        case .usbDevice: return "Other USB device"
        }
    }
}

enum WorkState: String, Sendable {
    case working, unaccelerated, unsupported

    var label: String {
        switch self {
        case .working: return "Working"
        case .unaccelerated: return "Working without acceleration"
        case .unsupported: return "Not supported yet"
        }
    }
}

/// One part of the PC, from one registry entry.
struct Part: Equatable, Sendable {
    var kind: PartKindName
    var bus: String
    var id: String
    var subsystem: String?
    var classCode: String?
    var name: String
    /// "bundle (class)" of each driver that took it.
    var drivers: [String]
    var state: WorkState
}

enum Parts {
    /// Our own stand in that only makes macOS show a picture on a virtual screen. It speeds nothing up.
    static let fakeAccelerator = "net.summyt.anathema.accel"

    static func driverLines(_ nodes: [RegNode]) -> [String] {
        var out: [String] = []
        for n in nodes {
            guard let b = n.bundle else { continue }
            let line = n.className.isEmpty ? b : "\(b) (\(n.className))"
            if !out.contains(line) { out.append(line) }
        }
        return out
    }

    static func all(_ s: PCSnapshot) -> [Part] {
        let graphicsCount = s.pci.filter { ($0.classCode ?? 0) >> 16 == 0x03 }.count
        var out = s.pci.compactMap { pci($0, hasMetal: s.hasMetal, onlyGraphics: graphicsCount == 1) }
        out += s.usb.compactMap(usb)
        return out.enumerated().sorted { $0.element.kind == $1.element.kind ? $0.offset < $1.offset : $0.element.kind < $1.element.kind }
            .map(\.element)
    }

    private static func has(_ n: [RegNode], _ kind: String) -> Bool { n.contains { $0.kinds.contains(kind) } }

    static func pci(_ n: RegNode, hasMetal: Bool, onlyGraphics: Bool) -> Part? {
        guard let v = n.vendor, let d = n.device, let cls = n.classCode else { return nil }
        let below = n.descendants
        let wireless = has(below, "IO80211Interface")
        let kind: PartKindName
        switch (cls >> 16, (cls >> 8) & 0xff) {
        case (0x01, _): kind = .storage
        case (0x02, let sub): kind = wireless || sub == 0x80 ? .wifi : .wired
        case (0x03, _): kind = .graphics
        case (0x04, 0x01), (0x04, 0x03): kind = .sound
        case (0x0c, 0x03): kind = .usbController
        case (0x0d, let sub): kind = sub == 0x11 ? .bluetooth : .wifi
        default: return nil
        }
        let direct = n.children.filter { !$0.kinds.contains("IOPCIDevice") }
        let drivers = driverLines(direct)
        let state: WorkState
        switch kind {
        case .graphics:
            let real = below.contains { $0.kinds.contains("IOAccelerator") && $0.bundle != fakeAccelerator }
            // the only card draws the screen even with no driver, through the firmware's picture
            state = real && hasMetal ? .working : (!drivers.isEmpty || onlyGraphics ? .unaccelerated : .unsupported)
        case .wired, .wifi:
            state = has(below, "IONetworkInterface") || wireless ? .working : .unsupported
        case .sound:
            state = has(below, "IOAudioEngine") ? .working : .unsupported
        default:
            state = drivers.isEmpty ? .unsupported : .working
        }
        let vendorName = HardwareParsing.vendors[UInt16(truncatingIfNeeded: v)]
        return Part(kind: kind, bus: "PCI", id: String(format: "%04x:%04x", v, d),
                    subsystem: n.subVendor.flatMap { sv in n.subDevice.map { String(format: "%04x:%04x", sv, $0) } },
                    classCode: String(format: "%06x", cls), name: n.model ?? "\(vendorName.map { $0 + " " } ?? "")\(kind.chip)",
                    drivers: drivers, state: state)
    }

    static func usb(_ n: RegNode) -> Part? {
        guard let v = n.usbVendor, let p = n.usbProduct, n.usbClass != 9 else { return nil }
        let below = n.descendants
        let interfaces = Set(below.compactMap(\.interfaceClass))
        let kind: PartKindName
        var state: WorkState
        let driven = below.filter { !$0.kinds.contains("IOUSBHostInterface") }
        if has(below, "IO80211Interface") {
            kind = .wifi; state = .working
        } else if has(below, "IONetworkInterface") {
            kind = .wired; state = .working
        } else if n.usbClass == 0xe0 || interfaces.contains(0xe0) {
            kind = .bluetooth; state = driverLines(driven).isEmpty ? .unsupported : .working
        } else if has(below, "IOAudioEngine") || interfaces.contains(1) {
            kind = .sound; state = has(below, "IOAudioEngine") ? .working : .unsupported
        } else if interfaces.contains(3) || interfaces.contains(8) || n.usbClass == 3 {
            return nil // keyboards, mice and USB drives: they are not what the devs ask about
        } else {
            kind = .usbDevice; state = driverLines(driven).isEmpty ? .unsupported : .working
        }
        return Part(kind: kind, bus: "USB", id: String(format: "%04x:%04x", v, p), subsystem: nil,
                    classCode: n.usbClass.map { String(format: "%02x", $0) }, name: "USB device",
                    drivers: driverLines(driven), state: state)
    }

    /// What can be known of Resize BAR from inside macOS: how large the memory window of a separate graphics card is.
    static func resizeBAR(_ s: PCSnapshot) -> String {
        let cards = s.pci.filter { ($0.classCode ?? 0) >> 16 == 0x03 && ($0.vendor == 0x10de || $0.vendor == 0x1002) }
        guard let card = cards.max(by: { ($0.windows.max() ?? 0) < ($1.windows.max() ?? 0) }), let big = card.windows.max() else {
            return "Not known"
        }
        let size = big >= 1 << 30 ? "\(big >> 30) GB" : "\(big >> 20) MB"
        if big > 256 << 20 { return "Looks on (a graphics card has a \(size) memory window)" }
        // the loader makes a large NVIDIA window small before macOS sees it
        if card.vendor == 0x10de { return "Not known for NVIDIA cards (\(size) memory window)" }
        return "Looks off (\(size) memory window)"
    }
}

enum HardwareReport {
    /// The text as the person reads, copies and saves it. It is cleaned as a whole, last, so nothing gets around it.
    static func text(_ s: PCSnapshot, scrubber: Scrubber) -> String {
        func known(_ v: String?) -> String { v.map { $0 == SystemInfo.unknown || $0.isEmpty ? "Not known" : $0 } ?? "Not known" }
        var lines = [
            "Anathema hardware report", "",
            "Anathema: \(known(s.anathema))",
            "App: \(known(s.app)), build \(known(s.build))",
            "macOS: \(known(s.macOSVersion)) (\(known(s.macOSBuild)))",
            "Loader: \(known(s.loader)), drivers: \(known(s.drivers)), system files: \(known(s.core))", "",
            "Board: \([s.boardVendor, s.board].compactMap { $0 }.joined(separator: " ").isEmpty ? "Not known" : [s.boardVendor, s.board].compactMap { $0 }.joined(separator: " "))",
            "BIOS: \(known(s.bios))",
            "Processor: \(known(s.processor))",
            "Memory: \(s.memory > 0 ? Safety.formatSize(Int(s.memory)) : "Not known")",
            "Resize BAR: \(Parts.resizeBAR(s))",
        ]
        var last: PartKindName?
        for p in Parts.all(s) {
            if p.kind != last { lines += ["", p.kind.title]; last = p.kind }
            var ids = "  \(p.bus) \(p.id)"
            if let sub = p.subsystem { ids += ", subsystem \(sub)" }
            if let c = p.classCode { ids += ", class \(c)" }
            lines.append(ids)
            if p.bus == "PCI" { lines.append("    name: \(p.name)") }
            lines.append("    driver: \(p.drivers.isEmpty ? "none" : p.drivers.joined(separator: ", "))")
            lines.append("    state: \(p.state.label.lowercased())")
        }
        if !s.codecs.isEmpty {
            lines += ["", "Sound chips"] + s.codecs.map { String(format: "  codec %04x:%04x", $0 >> 16, $0 & 0xffff) }
        }
        lines += ["", "Screens"]
        lines += s.screens.isEmpty ? ["  Not known"] : s.screens.enumerated().map { i, c in
            "  \(i + 1): \(c.width) x \(c.height)\(c.hertz > 0 ? ", \(c.hertz) Hz" : "")\(c.builtIn ? ", built in" : "")"
        }
        lines += ["", "Crash reports of the last seven days"]
        lines += s.crashes.isEmpty ? ["  None"] : s.crashes.map { "  " + scrubber.cleanName($0) }
        return scrubber.clean(lines.joined(separator: "\n") + "\n")
    }
}
