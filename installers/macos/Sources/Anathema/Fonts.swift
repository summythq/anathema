import AppKit
import CoreText
import SwiftUI

/// Pixelify Sans for everything the system says, condensed EB Garamond for everything we say,
/// Martian Mono for machine text. Any failure falls back to system fonts with a warning.
enum AppFonts {
    private static var warned = Set<String>()
    private static let files = ["PixelifySans-400", "PixelifySans-600", "EBGaramond", "MartianMono"]

    static func register() {
        for name in files {
            guard let url = fontURL(name) else { warn("font file \(name).ttf not found"); continue }
            var error: Unmanaged<CFError>?
            if !CTFontManagerRegisterFontsForURL(url as CFURL, .process, &error) {
                let e = error?.takeRetainedValue()
                // Already registered counts as fine.
                if (e as Error?).map({ ($0 as NSError).code }) != CTFontManagerError.alreadyRegistered.rawValue {
                    warn("could not register \(name): \(e.map { String(describing: $0) } ?? "unknown error")")
                }
            }
        }
    }

    private static func fontURL(_ name: String) -> URL? {
        if let u = Bundle.main.url(forResource: name, withExtension: "ttf", subdirectory: "Fonts") { return u }
        // Bundle.module stops the program when its resource bundle is missing, so look first.
        let bundle = "Anathema_Anathema.bundle"
        let found = [Bundle.main.resourceURL, Bundle.main.bundleURL].contains {
            $0.map { FileManager.default.fileExists(atPath: $0.appendingPathComponent(bundle).path) } ?? false
        }
        return found ? Bundle.module.url(forResource: name, withExtension: "ttf", subdirectory: "Fonts") : nil
    }

    private static func warn(_ text: String) {
        if warned.insert(text).inserted { FileHandle.standardError.write(Data("warning: \(text), using system fonts\n".utf8)) }
    }

    private static func make(_ ps: String, _ size: CGFloat, condensed: Bool, noLigatures: Bool) -> CTFont? {
        var attrs: [CFString: Any] = [kCTFontNameAttribute: ps]
        if noLigatures {
            // Pixelify's "fi" ligature reads as "A". 3 and 5 are common and rare ligatures off.
            attrs[kCTFontFeatureSettingsAttribute] = [3, 5].map {
                [kCTFontFeatureTypeIdentifierKey: kLigaturesType, kCTFontFeatureSelectorIdentifierKey: $0] as [CFString: Any]
            }
        }
        let desc = CTFontDescriptorCreateWithAttributes(attrs as CFDictionary)
        var matrix = CGAffineTransform(a: 0.8, b: 0, c: 0, d: 1, tx: 0, ty: 0)
        let font = condensed ? CTFontCreateWithFontDescriptor(desc, size, &matrix) : CTFontCreateWithFontDescriptor(desc, size, nil)
        guard CTFontCopyPostScriptName(font) as String == ps else { warn("font \(ps) is not available"); return nil }
        return font
    }

    /// Pixelify Sans, ligatures off.
    static func sys(_ size: CGFloat, bold: Bool = false) -> Font {
        if let f = make(bold ? "PixelifySans-SemiBold" : "PixelifySans-Regular", size, condensed: false, noLigatures: true) { return Font(f) }
        return .system(size: size, weight: bold ? .semibold : .regular, design: .monospaced)
    }

    /// EB Garamond squeezed to 80%: the matrix shrinks the advances with the glyphs.
    static func serif(_ size: CGFloat) -> Font {
        if let f = make("EBGaramond-Regular", size, condensed: true, noLigatures: false) { return Font(f) }
        return .system(size: size, design: .serif)
    }

    static func mono(_ size: CGFloat) -> Font {
        if let f = make("MartianMono-SemiExpandedRegular", size, condensed: false, noLigatures: true) { return Font(f) }
        return .system(size: size, design: .monospaced)
    }
}
