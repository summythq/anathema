import SwiftUI

extension Color {
    init(hex: UInt32) {
        self.init(.sRGB, red: Double((hex >> 16) & 0xff) / 255, green: Double((hex >> 8) & 0xff) / 255,
                  blue: Double(hex & 0xff) / 255, opacity: 1)
    }
}

/// The colours as numbers, so the contrast test can compute with them.
enum Palette {
    static let desk: UInt32 = 0xD1D1D2
    static let white: UInt32 = 0xFFFFFF
    static let ink: UInt32 = 0x111111
    static let ink2: UInt32 = 0x3A3A3C
    /// Dark enough for 4.5:1 on the desk as well as on white.
    static let ink3: UInt32 = 0x55555A
    static let rule: UInt32 = 0xBDBDBF
    static let blade: UInt32 = 0xD7191F
    static let onBlade: UInt32 = 0xFFF6F3
    static let signal: UInt32 = 0xC6F04E
    static let signalInk: UInt32 = 0x141A04
    static let no: UInt32 = 0x4C070B
    static let noInk: UInt32 = 0xFFDAD6
    static let hatch: UInt32 = 0xFFB4AB
    static let selectedRow: UInt32 = 0xEFEFF0
}

enum Theme {
    static let desk = Color(hex: Palette.desk)
    static let white = Color.white
    static let ink = Color(hex: Palette.ink)
    static let ink2 = Color(hex: Palette.ink2)
    static let ink3 = Color(hex: Palette.ink3)
    static let rule = Color(hex: Palette.rule)
    static let blade = Color(hex: Palette.blade)
    static let onBlade = Color(hex: Palette.onBlade)
    static let signal = Color(hex: Palette.signal)
    static let signalInk = Color(hex: Palette.signalInk)
    static let no = Color(hex: Palette.no)
    static let noInk = Color(hex: Palette.noInk)
    static let hatch = Color(hex: Palette.hatch)
    static let selectedRow = Color(hex: Palette.selectedRow)

    /// Every text colour used on its background, for the contrast test. Text must reach 4.5:1.
    static let textPairs: [(name: String, text: UInt32, background: UInt32)] = [
        ("ink on white", Palette.ink, Palette.white),
        ("ink 2 on white", Palette.ink2, Palette.white),
        ("ink 3 on white", Palette.ink3, Palette.white),
        ("ink on the desk", Palette.ink, Palette.desk),
        ("ink 2 on the desk", Palette.ink2, Palette.desk),
        ("ink 3 on the desk (sidebar steps)", Palette.ink3, Palette.desk),
        ("ink 3 on a selected row", Palette.ink3, Palette.selectedRow),
        ("ink on a selected row", Palette.ink, Palette.selectedRow),
        ("red on white (field problems)", Palette.blade, Palette.white),
        ("red on a selected row", Palette.blade, Palette.selectedRow),
        ("works chip", Palette.signalInk, Palette.signal),
        ("not yet chip", Palette.noInk, Palette.no),
        ("untested chip", Palette.ink2, Palette.rule),
        ("partly chip", Palette.ink, Palette.hatch),
        ("partly chip on white", Palette.ink, Palette.white),
    ]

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
