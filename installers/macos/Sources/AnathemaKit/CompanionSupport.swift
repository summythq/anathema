import Foundation

// Kept for the Anathema Companion app, which shares this package: the hardware part list and the preview data it shows.

public enum CheckStatus: String, Sendable {
    case supported, partial, unsupported, unknown
}

public struct CheckResult: Equatable, Hashable, Sendable {
    public var item: String
    public var name: String
    public var status: CheckStatus
    public var detail: String
    /// The full PCI class code when the reader knows it (6 hex digits). Otherwise a coarse prefix is used per kind of part.
    public var classCode: String?

    public init(item: String, name: String, status: CheckStatus, detail: String, classCode: String? = nil) {
        self.item = item; self.name = name; self.status = status; self.detail = detail; self.classCode = classCode
    }

    /// The order the parts are shown in.
    public static let partOrder = ["cpu", "ram", "firmware", "secure-boot", "storage", "network", "gpu", "audio", "usb", "input"]
}


public enum MockData {
    public static func checks(bad: Bool) -> [CheckResult] {
        var items: [CheckResult] = [
            .init(item: "cpu", name: "Intel(R) Core(TM) i5-4570 CPU @ 3.20GHz", status: .supported, detail: "Haswell to Cascade Lake boot to the desktop in QEMU"),
            .init(item: "ram", name: "15.9 GB", status: .supported, detail: ""),
            .init(item: "firmware", name: "UEFI", status: .supported, detail: ""),
            .init(item: "secure-boot", name: "Secure Boot off", status: .supported, detail: ""),
            .init(item: "usb", name: "Intel xHCI [8086:8c31]", status: .partial, detail: "xHCI works; at most 15 ports"),
            .init(item: "network", name: "Intel I217-LM [8086:153a]", status: .unsupported, detail: "no driver for this Ethernet controller yet"),
            .init(item: "gpu", name: "Intel HD Graphics 4600 [8086:0412]", status: .partial, detail: "Works, but graphics will be slow."),
            .init(item: "storage", name: "Intel SATA RAID [8086:2822]", status: .supported, detail: "Intel RAID mode, driven as AHCI"),
            .init(item: "audio", name: "Intel HD Audio [8086:8c20]", status: .unsupported, detail: "no HD Audio codec driver yet: no sound"),
        ]
        if bad {
            items[0] = .init(item: "cpu", name: "Intel(R) Pentium(R) 4", status: .unsupported, detail: "too old for macOS 27")
            items[2] = .init(item: "firmware", name: "legacy BIOS", status: .unsupported, detail: "boot in UEFI mode and turn CSM off")
        }
        return items
    }

    public static let hostCPU = FixedHostCPU(HostCPUInfo(vendor: "GenuineIntel", family: 6, model: 60))
}

extension Texts {
    public static func partTitle(_ item: String) -> String {
        switch item {
        case "cpu": return "Processor"
        case "ram": return "Memory"
        case "firmware": return "Firmware"
        case "secure-boot": return "Secure Boot"
        case "storage": return "Storage"
        case "network": return "Network"
        case "gpu": return "Graphics"
        case "audio": return "Audio"
        case "usb": return "USB"
        case "input": return "Keyboard and touchpad"
        default: return item
        }
    }
}
