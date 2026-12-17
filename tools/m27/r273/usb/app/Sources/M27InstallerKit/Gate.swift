/// The safety gate: real x86_64 hardware (not Apple Silicon, not Rosetta), macOS 27.3, installer-mode marker present,
/// root volume named M27. Nothing can override it.
public struct GateFacts {
    /// machdep.cpu.vendor: uname() on anathema does not answer "x86_64".
    public var cpuVendor: String?
    public var hasArm64: Bool
    public var translated: Bool
    public var productVersion: String
    public var productBuild: String
    public var markerExists: Bool
    /// Asked last, and only when everything else holds.
    public var rootVolumeName: () -> String

    public init(cpuVendor: String?, hasArm64: Bool, translated: Bool, productVersion: String, productBuild: String,
                markerExists: Bool, rootVolumeName: @escaping () -> String) {
        self.cpuVendor = cpuVendor; self.hasArm64 = hasArm64; self.translated = translated
        self.productVersion = productVersion; self.productBuild = productBuild
        self.markerExists = markerExists; self.rootVolumeName = rootVolumeName
    }
}

public enum Gate {
    /// nil when everything holds, else the reason.
    public static func failure(_ f: GateFacts) -> String? {
        if f.cpuVendor != "GenuineIntel" && f.cpuVendor != "AuthenticAMD" { return "This computer does not have a 64-bit Intel or AMD processor." }
        if f.hasArm64 { return "This is a Mac with an Apple chip." }
        if f.translated { return "The installer is running through Apple's Rosetta translation." }
        if !f.productVersion.hasPrefix("27.3") { return "This is not the version of macOS that is on the USB stick." }
        if f.productBuild != "26C62" { return "This is not the version of macOS that is on the USB stick." }
        if !f.markerExists { return "This system was not started from the installer USB stick." }
        if f.rootVolumeName() != "M27" { return "This system was not started from the installer USB stick." }
        return nil
    }
}
