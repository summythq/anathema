import Foundation

/// Plain names for the core's step ids. Unknown ids show `Working\u{2026}`, never the core's own text (DESIGN.md 7.2).
public enum StepNames {
    public static let names: [String: String] = [
        "catalog": "Looking for macOS on Apple's servers\u{2026}",
        "license": "Checking Apple's license\u{2026}",
        "download": "Downloading macOS from Apple\u{2026}",
        "checksum": "Checking the download\u{2026}",
        "source": "Checking the saved download\u{2026}",
        "seal": "Checking the finished image\u{2026}",
        "extract": "Unpacking macOS\u{2026}",
        "aot": "Preparing macOS for this PC\u{2026}",
        "root": "Putting the system together\u{2026}",
        "apfs": "Writing the macOS volume\u{2026}",
        "kernel": "Preparing the startup files\u{2026}",
        "esp": "Setting up the boot partition\u{2026}",
        "validate": "Checking the installer\u{2026}",
        "write": "Writing the USB drive\u{2026}",
        "verify": "Reading the USB drive back\u{2026}",
    ]

    /// `imageOnly`: during the build, `write` and `verify` are about an image file, not the USB drive.
    public static func title(id: String, core: String, imageOnly: Bool = false) -> String {
        switch (imageOnly, id) {
        case (true, "write"): return "Saving the installer image\u{2026}"
        case (true, "verify"): return "Checking the installer image\u{2026}"
        default: return names[id] ?? Texts.working
        }
    }
}

/// A rough time-left guess from a moving average of how fast the current step is going.
public struct ETAEstimator: Sendable {
    public static let warmUp: TimeInterval = 10
    public static let window: TimeInterval = 30

    private var stepStart: TimeInterval?
    private var samples: [(t: TimeInterval, f: Double)] = []

    public init() {}

    public mutating func reset() { stepStart = nil; samples = [] }

    public mutating func add(fraction: Double, at t: TimeInterval) {
        if stepStart == nil { stepStart = t }
        samples.append((t, fraction))
        samples.removeAll { t - $0.t > Self.window }
    }

    /// "about N minutes", or nil until there are ten seconds of data and the guess is sensible.
    public func text(at t: TimeInterval) -> String? {
        guard let start = stepStart, t - start >= Self.warmUp, let first = samples.first, let last = samples.last,
              last.t - first.t > 1, last.f > first.f, last.f < 1 else { return nil }
        let rate = (last.f - first.f) / (last.t - first.t)
        let seconds = (1 - last.f) / rate
        guard seconds.isFinite, seconds > 0 else { return nil }
        let minutes = max(1, Int((seconds / 60).rounded()))
        return minutes == 1 ? "about 1 minute left" : "about \(minutes) minutes left"
    }
}
