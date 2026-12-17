import Foundation
import M27InstallerKit

/// Everything that touches the running system.
enum System {
    static let script = "/usr/local/m27/install-to-disk.sh"
    static let logPath = "/var/log/m27-install.log"
    static let dryLogPath = "/private/tmp/m27-install-dryrun.log"
    static let startedPath = "/var/run/m27-install-started"
    static let markerPath = "/usr/local/m27/installer-mode"

    static func runTool(_ path: String, _ args: [String]) -> Data? {
        let t = Process()
        t.executableURL = URL(fileURLWithPath: path)
        t.arguments = args
        let p = Pipe()
        t.standardOutput = p
        t.standardError = FileHandle.nullDevice
        do { try t.run() } catch { return nil }
        let d = p.fileHandleForReading.readDataToEndOfFile()  // read before wait: avoids pipe-full deadlock
        t.waitUntilExit()
        return d
    }

    static func diskutil(_ args: [String]) -> [String: Any]? {
        guard let d = runTool("/usr/sbin/diskutil", args), !d.isEmpty else { return nil }
        return (try? PropertyListSerialization.propertyList(from: d, format: nil)) as? [String: Any]
    }

    private static func sysctlFlag(_ name: String) -> Bool {
        var v: Int32 = 0
        var n = MemoryLayout<Int32>.size
        return sysctlbyname(name, &v, &n, nil, 0) == 0 && v != 0
    }

    private static func sysctlText(_ name: String) -> String? {
        var buf = [UInt8](repeating: 0, count: 128)
        var len = buf.count - 1
        guard sysctlbyname(name, &buf, &len, nil, 0) == 0 else { return nil }
        let s = String(decoding: buf.prefix { $0 != 0 }, as: UTF8.self)
        return s.isEmpty ? nil : s
    }

    static func gateFacts() -> GateFacts {
        let vendor = sysctlText("machdep.cpu.vendor")
        let sv = NSDictionary(contentsOfFile: "/System/Library/CoreServices/SystemVersion.plist")
        return GateFacts(
            cpuVendor: vendor,
            cpuBrand: sysctlText("machdep.cpu.brand_string") ?? "",
            translated: sysctlFlag("sysctl.proc_translated"),
            productVersion: sv?["ProductVersion"] as? String ?? "",
            productBuild: sv?["ProductBuildVersion"] as? String ?? "",
            markerExists: FileManager.default.fileExists(atPath: markerPath),
            rootVolumeName: { diskutil(["info", "-plist", "/"])?["VolumeName"] as? String ?? "" })
    }
}
