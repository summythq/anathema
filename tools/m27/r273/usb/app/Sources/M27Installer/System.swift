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

    static func gateFacts() -> GateFacts {
        var buf = [UInt8](repeating: 0, count: 16)
        var len = buf.count - 1
        let vendor: String? = sysctlbyname("machdep.cpu.vendor", &buf, &len, nil, 0) == 0
            ? String(decoding: buf.prefix { $0 != 0 }, as: UTF8.self)
            : nil
        let sv = NSDictionary(contentsOfFile: "/System/Library/CoreServices/SystemVersion.plist")
        return GateFacts(
            cpuVendor: vendor,
            hasArm64: sysctlFlag("hw.optional.arm64"),
            translated: sysctlFlag("sysctl.proc_translated"),
            productVersion: sv?["ProductVersion"] as? String ?? "",
            productBuild: sv?["ProductBuildVersion"] as? String ?? "",
            markerExists: FileManager.default.fileExists(atPath: markerPath),
            rootVolumeName: { diskutil(["info", "-plist", "/"])?["VolumeName"] as? String ?? "" })
    }
}
