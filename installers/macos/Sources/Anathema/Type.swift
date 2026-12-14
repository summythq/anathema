import CoreText
import SwiftUI

/// Pixelify Sans, "what the computer says" (DESIGN.md 2.3).
enum SysStyle {
    case brand, caption, button, body, label, small

    var size: CGFloat {
        switch self {
        case .brand: return 21
        case .caption: return 18
        case .button: return 17
        case .body: return 16
        case .label: return 15
        case .small: return 14
        }
    }
}

/// EB Garamond Cond, "what we say".
enum VoiceStyle {
    case headline, lead, state, item, title, body, small

    var size: CGFloat {
        switch self {
        case .headline: return 52
        case .lead: return 34
        case .state: return 30
        case .item: return 24
        case .title: return 22
        case .body: return 20
        case .small: return 18
        }
    }

    /// Line height is `round(size x 1.17)`.
    var lineHeight: CGFloat { (size * 1.17).rounded() }
}

enum TypeMetrics {
    /// The font's own line height, so the extra spacing needed for the designed one can be worked out.
    @MainActor private static var natural: [CGFloat: CGFloat] = [:]

    @MainActor static func naturalHeight(_ size: CGFloat) -> CGFloat {
        if let h = natural[size] { return h }
        guard let f = AppFonts.serifCT(size) else { return size * 1.3 }
        let h = CTFontGetAscent(f) + CTFontGetDescent(f) + CTFontGetLeading(f)
        natural[size] = h
        return h
    }
}

extension View {
    func sys(_ style: SysStyle, bold: Bool = false, color: Color = Theme.ink) -> some View {
        font(AppFonts.sys(style.size, bold: bold)).foregroundColor(color)
    }

    @MainActor func voice(_ style: VoiceStyle, color: Color = Theme.ink) -> some View {
        font(AppFonts.serif(style.size)).foregroundColor(color)
            .lineSpacing(style.lineHeight - TypeMetrics.naturalHeight(style.size))
    }

    /// Martian Mono, one size only.
    func machine(color: Color = Theme.ink2) -> some View {
        font(AppFonts.mono(12)).foregroundColor(color)
    }
}
