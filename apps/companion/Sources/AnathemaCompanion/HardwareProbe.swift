import CoreGraphics
import Foundation
import IOKit
import Metal
import SystemConfiguration
import AnathemaKit

/// Reads this PC. `identity` is what must be cut out of everything that is made for sharing.
protocol HardwareProbe: Sendable {
    func snapshot(info: SystemInfo, appVersion: String) -> PCSnapshot
    func identity() -> Scrubber
}

/// Native reads only, all of them without a password.
struct RealHardwareProbe: HardwareProbe {
    var home: URL = FileManager.default.homeDirectoryForCurrentUser

    func snapshot(info: SystemInfo, appVersion: String) -> PCSnapshot {
        var s = PCSnapshot()
        s.macOSVersion = info.macOSVersion; s.macOSBuild = info.macOSBuild
        s.anathema = info.install.map { InstallInfo.shown($0.system) } ?? SystemInfo.unknown
        s.app = appVersion; s.build = info.install?.build ?? SystemInfo.unknown
        s.loader = info.loader; s.drivers = info.drivers; s.core = info.core
        s.processor = Native.sysctlString("machdep.cpu.brand_string") ?? SystemInfo.unknown
        s.memory = Native.sysctlInt64("hw.memsize") ?? 0
        let smbios = Self.smbios()
        s.boardVendor = smbios.boardVendor; s.board = smbios.board; s.bios = smbios.bios
        s.pci = Self.devices("IOPCIDevice")
        s.usb = Self.devices("IOUSBHostDevice")
        s.codecs = Self.devices("IOHDACodecDevice").compactMap(\.codec)
        s.screens = Self.screens()
        s.crashes = LogFiles.crashReports(in: LogFiles.crashFolders(home: home), now: Date()).map(\.lastPathComponent)
        s.hasMetal = !MTLCopyAllDevices().isEmpty
        return s
    }

    static func screens() -> [ScreenInfo] {
        var ids = [CGDirectDisplayID](repeating: 0, count: 16)
        var count: UInt32 = 0
        guard CGGetOnlineDisplayList(16, &ids, &count) == .success else { return [] }
        return ids.prefix(Int(count)).map { id in
            let mode = CGDisplayCopyDisplayMode(id)
            return ScreenInfo(width: mode?.pixelWidth ?? CGDisplayPixelsWide(id), height: mode?.pixelHeight ?? CGDisplayPixelsHigh(id),
                              hertz: Int((mode?.refreshRate ?? 0).rounded()), builtIn: CGDisplayIsBuiltin(id) != 0)
        }
    }

    /// Every entry of a class with what hangs below it.
    static func devices(_ serviceClass: String) -> [RegNode] {
        var iterator: io_iterator_t = 0
        guard IOServiceGetMatchingServices(kIOMainPortDefault, IOServiceMatching(serviceClass), &iterator) == KERN_SUCCESS else { return [] }
        defer { IOObjectRelease(iterator) }
        var out: [RegNode] = []
        var entry = IOIteratorNext(iterator)
        while entry != 0 {
            out.append(node(entry, depth: 0))
            IOObjectRelease(entry)
            entry = IOIteratorNext(iterator)
        }
        return out
    }

    private static func property(_ entry: io_registry_entry_t, _ key: String) -> Any? {
        IORegistryEntryCreateCFProperty(entry, key as CFString, kCFAllocatorDefault, 0)?.takeRetainedValue()
    }

    /// One property at a time, so a serial number is never copied into the app for the report.
    private static func node(_ entry: io_registry_entry_t, depth: Int) -> RegNode {
        var props: [String: Any] = [:]
        for key in RegNode.keys { if let v = property(entry, key) { props[key] = v } }
        let className = IOObjectCopyClass(entry)?.takeRetainedValue() as String? ?? ""
        let kinds = Set(RegNode.interesting.filter { IOObjectConformsTo(entry, $0) != 0 })
        var children: [RegNode] = []
        var iterator: io_iterator_t = 0
        // bridges and hubs have long tails that belong to other devices: eight levels reach any driver's own parts
        if depth < 8, !(depth > 0 && (kinds.contains("IOPCIDevice") || kinds.contains("IOUSBHostDevice"))),
           IORegistryEntryGetChildIterator(entry, kIOServicePlane, &iterator) == KERN_SUCCESS {
            var child = IOIteratorNext(iterator)
            while child != 0 {
                children.append(node(child, depth: depth + 1))
                IOObjectRelease(child)
                child = IOIteratorNext(iterator)
            }
            IOObjectRelease(iterator)
        }
        return RegNode(className: className, kinds: kinds, properties: props, children: children)
    }

    static func smbios() -> SMBIOS {
        let entry = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AppleSMBIOS"))
        guard entry != 0 else { return SMBIOS() }
        defer { IOObjectRelease(entry) }
        return SMBIOS.parse(property(entry, "SMBIOS") as? Data ?? Data())
    }

    // MARK: what to cut out

    func identity() -> Scrubber {
        var users = [NSUserName(), NSFullUserName()]
        users += (try? FileManager.default.contentsOfDirectory(atPath: "/Users"))?.filter { !$0.hasPrefix(".") } ?? []
        var computers: [String] = []
        var host = [CChar](repeating: 0, count: 256)
        if gethostname(&host, host.count) == 0 {
            let name = String(decoding: host.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
            computers += [name, String(name.split(separator: ".").first ?? "")]
        }
        if let n = SCDynamicStoreCopyComputerName(nil, nil) as String? {
            computers += [n, n.replacingOccurrences(of: "\u{2019}", with: "'")]
        }
        if let n = SCDynamicStoreCopyLocalHostName(nil) as String? { computers.append(n) }

        var serials = Self.smbios().serials
        func collect(_ serviceClass: String, _ keys: [String]) -> [String] {
            var iterator: io_iterator_t = 0
            guard IOServiceGetMatchingServices(kIOMainPortDefault, IOServiceMatching(serviceClass), &iterator) == KERN_SUCCESS else { return [] }
            defer { IOObjectRelease(iterator) }
            var out: [String] = []
            var entry = IOIteratorNext(iterator)
            while entry != 0 {
                for k in keys {
                    if let v = HardwareParsing.text(Self.property(entry, k)) { out.append(v) }
                }
                IOObjectRelease(entry)
                entry = IOIteratorNext(iterator)
            }
            return out
        }
        serials += collect("IOPlatformExpertDevice", ["IOPlatformSerialNumber", "IOPlatformUUID"])
        serials += collect("IOUSBHostDevice", ["USB Serial Number", "kUSBSerialNumberString"])
        serials += collect("IOBlockStorageDevice", ["Serial Number"])
        serials += Self.macIdentity()
        return Scrubber(users: users, computers: computers, serials: serials, networks: collect("IO80211Interface", ["IO80211SSID"]))
    }

    /// The values of an optional Mac identity, where the loader and the NVRAM keep them.
    static let identityKeys = ["4D1EDE05-38C7-4A6A-9CC6-4BCCA8B38C14:MLB", "4D1EDE05-38C7-4A6A-9CC6-4BCCA8B38C14:ROM",
                               "MLB", "ROM", "mlb-serial-number", "serial-number", "SystemSerialNumber", "system-id"]

    static func macIdentity() -> [String] {
        ["IODeviceTree:/options", "IODeviceTree:/chosen", "IODeviceTree:/efi/platform", "IODeviceTree:/"].flatMap { path -> [String] in
            let entry = IORegistryEntryFromPath(kIOMainPortDefault, path)
            guard entry != 0 else { return [] }
            defer { IOObjectRelease(entry) }
            return identityKeys.flatMap { spellings(property(entry, $0)) }
        }
    }

    /// Every way such a value gets written down: as text, or its bytes in hex, with separators, in base64 or as %xx.
    static func spellings(_ value: Any?) -> [String] {
        if let s = value as? String { return [s] }
        guard let d = value as? Data, !d.isEmpty else { return [] }
        let hex = d.map { String(format: "%02x", $0) }
        var out = [hex.joined(), hex.joined(separator: ":"), hex.joined(separator: "-"), hex.joined(separator: " "),
                   hex.map { "%" + $0 }.joined(), d.base64EncodedString()]
        let text = String(decoding: d.prefix { $0 != 0 }, as: UTF8.self)
        if text.count >= 6, text.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber) }) { out.append(text) }
        return out
    }
}

/// The few SMBIOS strings that matter, from the table AppleSMBIOS publishes.
struct SMBIOS: Equatable, Sendable {
    var boardVendor: String?
    var board: String?
    var bios: String?
    /// Read only so that they can be cut out.
    var serials: [String] = []

    static func parse(_ data: Data) -> SMBIOS {
        let t = [UInt8](data)
        var out = SMBIOS()
        var at = 0
        while at + 4 <= t.count {
            let kind = t[at], len = Int(t[at + 1])
            guard len >= 4, at + len <= t.count else { break }
            var end = at + len
            while end + 1 < t.count, !(t[end] == 0 && t[end + 1] == 0) { end += 1 }
            let strings = t[(at + len)..<min(end, t.count)].split(separator: 0, omittingEmptySubsequences: false)
                .map { String(decoding: $0, as: UTF8.self).trimmingCharacters(in: .whitespaces) }
            func s(_ offset: Int) -> String? {
                guard offset < len else { return nil }
                let n = Int(t[at + offset])
                return n >= 1 && n <= strings.count && !strings[n - 1].isEmpty ? strings[n - 1] : nil
            }
            switch kind {
            case 0: out.bios = [s(4), s(5), s(8).map { "(\($0))" }].compactMap { $0 }.joined(separator: " ")
            case 2: out.boardVendor = s(4); out.board = s(5); out.serials += [s(7), s(8)].compactMap { $0 }
            case 1: out.serials += [s(7)].compactMap { $0 }
            case 3: out.serials += [s(7), s(8)].compactMap { $0 }
            case 17: out.serials += [s(0x18)].compactMap { $0 }
            case 127: return out
            default: break
            }
            at = end + 2
        }
        return out
    }
}

/// Made up hardware for snapshots and tests: a PC with a graphics card, two network chips and two screens.
struct MockHardwareProbe: HardwareProbe {
    func identity() -> Scrubber { Scrubber() }

    static func le(_ v: UInt32) -> Data { Data((0..<4).map { UInt8(truncatingIfNeeded: v >> (8 * $0)) }) }

    static func pci(_ vendor: UInt32, _ device: UInt32, _ cls: UInt32, model: String? = nil, extra: [String: Any] = [:],
                    children: [RegNode] = []) -> RegNode {
        var p: [String: Any] = ["vendor-id": le(vendor), "device-id": le(device), "class-code": le(cls),
                                "subsystem-vendor-id": le(0x1028), "subsystem-id": le(0x05a4)]
        if let model { p["model"] = model }
        p.merge(extra) { _, new in new }
        return RegNode(className: "IOPCIDevice", kinds: ["IOPCIDevice"], properties: p, children: children)
    }

    static func driver(_ className: String, _ bundle: String, kinds: Set<String> = [], children: [RegNode] = []) -> RegNode {
        RegNode(className: className, kinds: kinds, properties: ["CFBundleIdentifier": bundle], children: children)
    }

    func snapshot(info: SystemInfo, appVersion: String) -> PCSnapshot {
        var s = PCSnapshot()
        s.macOSVersion = info.macOSVersion; s.macOSBuild = info.macOSBuild; s.anathema = info.install.map { InstallInfo.shown($0.system) } ?? SystemInfo.unknown
        s.app = appVersion; s.build = info.install?.build ?? SystemInfo.unknown
        s.loader = info.loader; s.drivers = info.drivers; s.core = info.core
        s.boardVendor = "Dell Inc."; s.board = "0PC5F7"; s.bios = "Dell Inc. A25 (05/30/2019)"
        s.processor = "Intel(R) Core(TM) i5-4570 CPU @ 3.20GHz"; s.memory = 17_179_869_184
        let net = RegNode(className: "IOEthernetInterface", kinds: ["IONetworkInterface"])
        s.pci = [
            Self.pci(0x1002, 0x67df, 0x030000, model: "Radeon RX 580", extra: ["IODeviceMemory": [[["length": 268_435_456]]]],
                     children: [Self.driver("IONDRVFramebuffer", "com.apple.iokit.IONDRVSupport")]),
            Self.pci(0x8086, 0x153a, 0x020000, model: "Ethernet Connection I217-LM",
                     children: [Self.driver("AnathemaEM", "net.summyt.anathema.em", children: [net])]),
            Self.pci(0x14c3, 0x7961, 0x028000),
            Self.pci(0x8086, 0x8c20, 0x040300, children: [Self.driver("AnathemaHDADevice", "net.summyt.anathema.hda",
                     children: [RegNode(className: "AnathemaHDAEngine", kinds: ["IOAudioEngine"])])]),
            Self.pci(0x8086, 0x8c02, 0x010601, children: [Self.driver("AppleAHCI", "com.apple.driver.AppleAHCIPort")]),
            Self.pci(0x8086, 0x8c31, 0x0c0330, children: [Self.driver("AppleUSBXHCIPCI", "com.apple.driver.usb.AppleUSBXHCIPCI")]),
        ]
        s.usb = [RegNode(kinds: ["IOUSBHostDevice"], properties: ["idVendor": 0x0a12, "idProduct": 1, "bDeviceClass": 0xe0])]
        s.codecs = [0x1028_05a4]
        s.screens = [ScreenInfo(width: 2560, height: 1440, hertz: 60, builtIn: false), ScreenInfo(width: 1920, height: 1080, hertz: 60, builtIn: false)]
        s.crashes = ["WindowServer-2026-12-22-221408.ips", "Kernel_2026-12-21-090113.panic"]
        return s
    }
}
