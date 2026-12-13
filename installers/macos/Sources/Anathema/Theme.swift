import SwiftUI

extension Color {
    init(hex: UInt32) {
        self.init(.sRGB, red: Double((hex >> 16) & 0xff) / 255, green: Double((hex >> 8) & 0xff) / 255,
                  blue: Double(hex & 0xff) / 255, opacity: 1)
    }
}

enum Theme {
    static let desk = Color(hex: 0xD1D1D2)
    static let white = Color.white
    static let ink = Color(hex: 0x111111)
    static let ink2 = Color(hex: 0x3A3A3C)
    static let ink3 = Color(hex: 0x6B6B6E)
    static let rule = Color(hex: 0xBDBDBF)
    static let blade = Color(hex: 0xD7191F)
    static let onBlade = Color(hex: 0xFFF6F3)
    static let signal = Color(hex: 0xC6F04E)
    static let signalInk = Color(hex: 0x141A04)
    static let no = Color(hex: 0x4C070B)
    static let noInk = Color(hex: 0xFFDAD6)
    static let hatch = Color(hex: 0xFFB4AB)

    static let line: CGFloat = 2
    static let drop: CGFloat = 4
}

private struct SnapshotKey: EnvironmentKey { static let defaultValue = false }

extension EnvironmentValues {
    /// True while rendering PNGs: ImageRenderer cannot draw native text fields, so we draw stand-ins.
    var isSnapshot: Bool {
        get { self[SnapshotKey.self] }
        set { self[SnapshotKey.self] = newValue }
    }
}
