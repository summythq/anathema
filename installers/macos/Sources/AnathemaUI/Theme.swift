import SwiftUI

extension Color {
    public init(hex: UInt32) {
        self.init(.sRGB, red: Double((hex >> 16) & 0xff) / 255, green: Double((hex >> 8) & 0xff) / 255,
                  blue: Double(hex & 0xff) / 255, opacity: 1)
    }
}

/// The colour tokens of DESIGN.md 2.1 as numbers, so the contrast test can compute with them.
public enum Palette {
    public static let desk: UInt32 = 0xD1D1D2
    public static let paper: UInt32 = 0xFFFFFF
    public static let ink: UInt32 = 0x111111
    public static let ink2: UInt32 = 0x3A3A3C
    /// Dark enough for 4.5:1 on the desk as well as on paper. Never go lighter.
    public static let muted: UInt32 = 0x55555A
    public static let rule: UInt32 = 0xBDBDBF
    public static let pale: UInt32 = 0xEFEFF0
    public static let red: UInt32 = 0xD7191F
    public static let redDark: UInt32 = 0xAB1016
    public static let onRed: UInt32 = 0xFFF6F3
    public static let works: UInt32 = 0xC6F04E
    public static let worksInk: UInt32 = 0x141A04
    public static let no: UInt32 = 0x4C070B
    public static let noInk: UInt32 = 0xFFDAD6
}

public enum Theme {
    public static let desk = Color(hex: Palette.desk)
    public static let paper = Color(hex: Palette.paper)
    public static let ink = Color(hex: Palette.ink)
    public static let ink2 = Color(hex: Palette.ink2)
    public static let muted = Color(hex: Palette.muted)
    public static let rule = Color(hex: Palette.rule)
    public static let pale = Color(hex: Palette.pale)
    public static let red = Color(hex: Palette.red)
    public static let redDark = Color(hex: Palette.redDark)
    public static let onRed = Color(hex: Palette.onRed)
    public static let works = Color(hex: Palette.works)
    public static let worksInk = Color(hex: Palette.worksInk)
    public static let no = Color(hex: Palette.no)
    public static let noInk = Color(hex: Palette.noInk)

    /// Every text colour used on its background, for the contrast test. Text must reach 4.5:1 (DESIGN.md 2.1).
    public static let textPairs: [(name: String, text: UInt32, background: UInt32)] = [
        ("ink on paper", Palette.ink, Palette.paper),
        ("ink 2 on paper", Palette.ink2, Palette.paper),
        ("muted on paper", Palette.muted, Palette.paper),
        ("muted on desk", Palette.muted, Palette.desk),
        ("ink on desk", Palette.ink, Palette.desk),
        ("ink on pale", Palette.ink, Palette.pale),
        ("ink 2 on pale (untested chip)", Palette.ink2, Palette.pale),
        ("muted on pale", Palette.muted, Palette.pale),
        ("red on paper", Palette.red, Palette.paper),
        ("on-red on red", Palette.onRed, Palette.red),
        ("on-red on red-dark (danger hover)", Palette.onRed, Palette.redDark),
        ("works chip", Palette.worksInk, Palette.works),
        ("not yet chip", Palette.noInk, Palette.no),
        ("partly chip", Palette.paper, Palette.ink),
    ]

    public static let border: CGFloat = 2
    public static let drop: CGFloat = 4

    // The names apps/companion was written against.
    public static let white = paper
    public static let ink3 = muted
    public static let blade = red
    /// The border width. The hairline colour is `rule`.
    public static let line: CGFloat = border
}

private struct SnapshotKey: EnvironmentKey { static let defaultValue = false }
private struct LineColorKey: EnvironmentKey { static let defaultValue = Theme.rule }
private struct WindowSizeKey: EnvironmentKey { static let defaultValue = CGSize(width: 982, height: 704) }

extension EnvironmentValues {
    /// True while rendering PNGs: ImageRenderer cannot draw native text fields, so we draw stand-ins.
    public var isSnapshot: Bool {
        get { self[SnapshotKey.self] }
        set { self[SnapshotKey.self] = newValue }
    }

    /// `line`, or `ink` when Increase Contrast is on (DESIGN.md 8 and 9).
    public var lineColor: Color {
        get { self[LineColorKey.self] }
        set { self[LineColorKey.self] = newValue }
    }

    /// The size of the window content, for the layout rules that depend on it.
    public var windowSize: CGSize {
        get { self[WindowSizeKey.self] }
        set { self[WindowSizeKey.self] = newValue }
    }
}
