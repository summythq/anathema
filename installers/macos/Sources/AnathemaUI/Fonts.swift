import AppKit
import CoreText
import SwiftUI

/// Pixelify Sans for everything the system says, condensed EB Garamond for everything we say,
/// Martian Mono for machine text. Any failure falls back to system fonts with a warning.
public enum AppFonts {
    // Written on the main thread at launch (`register`) and only read afterwards, so no lock is needed.
    nonisolated(unsafe) private static var warned = Set<String>()
    /// The five font files, by name. Both Garamond files share a PostScript name, so every font is built from
    /// the descriptor of its own file rather than looked up by name.
    private static let files = ["PixelifySans-400", "PixelifySans-600", "EBGaramond", "EBGaramond-Greek", "MartianMono"]
    nonisolated(unsafe) private static var descriptors: [String: CTFontDescriptor] = [:]

    /// Whether `register` found and read every font file.
    public static var allLoaded: Bool { files.allSatisfy { descriptors[$0] != nil } }

    public static func register() {
        for name in files {
            guard let url = fontURL(name) else { warn("font file \(name).ttf not found"); continue }
            var error: Unmanaged<CFError>?
            if !CTFontManagerRegisterFontsForURL(url as CFURL, .process, &error) {
                let code = error.map { (($0.takeRetainedValue()) as Error as NSError).code }
                // Already registered, or a second file with the same PostScript name: the descriptor below still works.
                if code != CTFontManagerError.alreadyRegistered.rawValue && code != CTFontManagerError.duplicatedName.rawValue {
                    warn("could not register \(name) (error \(code.map(String.init) ?? "unknown"))")
                }
            }
            if let d = (CTFontManagerCreateFontDescriptorsFromURL(url as CFURL) as? [CTFontDescriptor])?.first {
                descriptors[name] = d
            } else {
                warn("could not read font \(name)")
            }
        }
    }

    private static func fontURL(_ name: String) -> URL? {
        if let u = Bundle.main.url(forResource: name, withExtension: "ttf", subdirectory: "Fonts") { return u }
        // Bundle.module stops the program when its resource bundle is missing, so look first.
        let bundle = "Anathema_AnathemaUI.bundle"
        // Next to a test bundle is where SwiftPM puts it too.
        let dirs = ([Bundle.main] + Bundle.allBundles).flatMap { [$0.resourceURL, $0.bundleURL, $0.bundleURL.deletingLastPathComponent()].compactMap { $0 } }
        let found = dirs.contains {
            FileManager.default.fileExists(atPath: $0.appendingPathComponent(bundle).path)
        }
        return found ? Bundle.module.url(forResource: name, withExtension: "ttf", subdirectory: "Fonts") : nil
    }

    private static func warn(_ text: String) {
        if warned.insert(text).inserted { FileHandle.standardError.write(Data("warning: \(text), using system fonts\n".utf8)) }
    }

    /// The site's `.cond`: laid out at 125% width and squeezed to 80% is the same as a matrix with a = 0.8.
    static let condenseMatrix = CGAffineTransform(a: 0.8, b: 0, c: 0, d: 1, tx: 0, ty: 0)

    static func make(_ file: String, _ size: CGFloat, condensed: Bool = false, noLigatures: Bool = false,
                     cascade: [String] = []) -> CTFont? {
        guard var desc = descriptors[file] else { warn("font \(file) is not available"); return nil }
        var attrs: [CFString: Any] = [:]
        if noLigatures {
            // Pixelify's "fi" ligature reads as "A". 3 and 5 are common and rare ligatures off.
            attrs[kCTFontFeatureSettingsAttribute] = [3, 5].map {
                [kCTFontFeatureTypeIdentifierKey: kLigaturesType, kCTFontFeatureSelectorIdentifierKey: $0] as [CFString: Any]
            }
        }
        let fallbacks = cascade.compactMap { descriptors[$0] }
        if !fallbacks.isEmpty { attrs[kCTFontCascadeListAttribute] = fallbacks }
        if !attrs.isEmpty { desc = CTFontDescriptorCreateCopyWithAttributes(desc, attrs as CFDictionary) }
        var matrix = condenseMatrix
        return condensed ? CTFontCreateWithFontDescriptor(desc, size, &matrix) : CTFontCreateWithFontDescriptor(desc, size, nil)
    }

    /// Pixelify Sans, ligatures off.
    static func sysCT(_ size: CGFloat, bold: Bool = false) -> CTFont? {
        make(bold ? "PixelifySans-600" : "PixelifySans-400", size, noLigatures: true)
    }

    /// EB Garamond squeezed to 80%, with the Greek file behind it for U+0370 to U+03FF as on the site.
    static func serifCT(_ size: CGFloat, condensed: Bool = true) -> CTFont? {
        make("EBGaramond", size, condensed: condensed, cascade: ["EBGaramond-Greek"])
    }

    /// The Companion app's "Bigger text" setting. The installer leaves it at 1. Set on the main thread only.
    nonisolated(unsafe) public static var textScale: CGFloat = 1

    public static func sys(_ size: CGFloat, bold: Bool = false) -> Font {
        let size = size * textScale
        if let f = sysCT(size, bold: bold) { return Font(f) }
        return .system(size: size, weight: bold ? .semibold : .regular, design: .monospaced)
    }

    /// Everything we say goes through here, headlines included: always the condensed path.
    public static func serif(_ size: CGFloat) -> Font {
        let size = size * textScale
        if let f = serifCT(size) { return Font(f) }
        return .system(size: size, design: .serif)
    }

    public static func monoNSFont(_ size: CGFloat) -> NSFont {
        (make("MartianMono", size, noLigatures: true) as NSFont?) ?? .monospacedSystemFont(ofSize: size, weight: .regular)
    }

    public static func mono(_ size: CGFloat) -> Font {
        let size = size * textScale
        if let f = make("MartianMono", size, noLigatures: true) { return Font(f) }
        return .system(size: size, design: .monospaced)
    }
}
