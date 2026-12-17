/// The safety gate: real x86_64 hardware (not Apple Silicon, not Rosetta), macOS 27.3, installer-mode marker present,
/// root volume named M27. Nothing can override it.
public struct GateFacts {
    /// machdep.cpu.vendor: uname() on anathema does not answer "x86_64".
    public var cpuVendor: String?
    /// Asked only when there is no vendor.
    public var cpuBrand: String
    public var translated: Bool
    public var productVersion: String
    public var productBuild: String
    public var markerExists: Bool
    /// Asked last, and only when everything else holds.
    public var rootVolumeName: () -> String

    public init(cpuVendor: String?, cpuBrand: String, translated: Bool, productVersion: String, productBuild: String,
                markerExists: Bool, rootVolumeName: @escaping () -> String) {
        self.cpuVendor = cpuVendor; self.cpuBrand = cpuBrand; self.translated = translated
        self.productVersion = productVersion; self.productBuild = productBuild
        self.markerExists = markerExists; self.rootVolumeName = rootVolumeName
    }
}

public enum Gate {
    /// nil when everything holds, else the reason.
    public static func failure(_ f: GateFacts) -> String? {
        // the CPU itself: anathema's userland may call itself arm64. A real Apple chip has no x86 vendor string.
        let x86 = f.cpuVendor.map { $0 == "GenuineIntel" || $0 == "AuthenticAMD" }
            ?? (f.cpuBrand.contains("Intel") || f.cpuBrand.contains("AMD"))
        if !x86 { return "This computer does not have a 64-bit Intel or AMD processor." }
        if f.translated { return "The installer is running through Apple's Rosetta translation." }
        if !f.productVersion.hasPrefix("27.3") { return "This is not the version of macOS that is on the USB stick." }
        if f.productBuild != "26C62" { return "This is not the version of macOS that is on the USB stick." }
        if !f.markerExists { return "This system was not started from the installer USB stick." }
        if f.rootVolumeName() != "M27" { return "This system was not started from the installer USB stick." }
        return nil
    }
}
