import AppKit
import SwiftUI

/// A picture as a grid of palette letters (`apps/shared/art/*.json`). Drawn from the data, never redrawn by hand.
public struct PixelGrid: Sendable {
    public var name: String
    public var width: Int
    public var height: Int
    public var rows: [[Character]]
    public var palette: [Character: UInt32]
    public var transparent: Character

    public static func parse(_ data: Data) -> PixelGrid? {
        guard let o = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let w = o["width"] as? Int, let h = o["height"] as? Int,
              let rows = o["rows"] as? [String], let pal = o["palette"] as? [String: String],
              rows.count == h, rows.allSatisfy({ $0.count == w }) else { return nil }
        var palette: [Character: UInt32] = [:]
        for (k, v) in pal {
            guard let c = k.first, let n = UInt32(v.dropFirst(), radix: 16) else { return nil }
            palette[c] = n
        }
        let t = (o["transparent"] as? String)?.first ?? "."
        return PixelGrid(name: o["name"] as? String ?? "", width: w, height: h, rows: rows.map { Array($0) }, palette: palette, transparent: t)
    }

    /// RGBA pixels, `cell` device pixels per grid cell. Nearest neighbour by construction: every cell is a solid block.
    public func bitmap(cell: Int) -> CGImage? {
        let pw = width * cell, ph = height * cell
        var pixels = [UInt8](repeating: 0, count: pw * ph * 4)
        for y in 0..<height {
            for x in 0..<width {
                let ch = rows[y][x]
                guard ch != transparent, let rgb = palette[ch] else { continue }
                let r = UInt8((rgb >> 16) & 0xff), g = UInt8((rgb >> 8) & 0xff), b = UInt8(rgb & 0xff)
                for dy in 0..<cell {
                    for dx in 0..<cell {
                        let i = ((y * cell + dy) * pw + x * cell + dx) * 4
                        pixels[i] = r; pixels[i + 1] = g; pixels[i + 2] = b; pixels[i + 3] = 255
                    }
                }
            }
        }
        guard let provider = CGDataProvider(data: Data(pixels) as CFData) else { return nil }
        return CGImage(width: pw, height: ph, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: pw * 4,
                       space: CGColorSpace(name: CGColorSpace.sRGB)!,
                       bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
                       provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }
}

public enum Art {
    public static let mark = load("mark")
    public static let welcome = load("welcome")

    private static func load(_ name: String) -> PixelGrid {
        for url in candidates(name) {
            if let data = try? Data(contentsOf: url), let grid = PixelGrid.parse(data) { return grid }
        }
        FileHandle.standardError.write(Data("warning: art \(name).json not found\n".utf8))
        return PixelGrid(name: name, width: 1, height: 1, rows: [["."]], palette: [:], transparent: ".")
    }

    private static func candidates(_ name: String) -> [URL] {
        var urls: [URL] = []
        if let u = Bundle.main.url(forResource: name, withExtension: "json", subdirectory: "Art") { urls.append(u) }
        // Bundle.module stops the program when its resource bundle is missing, so look first.
        let bundle = "Anathema_AnathemaUI.bundle"
        let dirs = ([Bundle.main] + Bundle.allBundles).flatMap { [$0.resourceURL, $0.bundleURL, $0.bundleURL.deletingLastPathComponent()].compactMap { $0 } }
        if dirs.contains(where: { FileManager.default.fileExists(atPath: $0.appendingPathComponent(bundle).path) }),
           let u = Bundle.module.url(forResource: name, withExtension: "json", subdirectory: "Art") { urls.append(u) }
        return urls
    }
}

/// Draws a grid with a whole number of device pixels per cell: `max(1, round(2 x display scale))`, two points per
/// cell. At 125 percent that is 3, not 2.5, so the picture is a little bigger or smaller, and never blurred.
public struct PixelArt: View {
    var grid: PixelGrid
    /// Points per cell at 1x. 2 for the mark and the illustration.
    var pointsPerCell: CGFloat = 2
    var label: String?
    @Environment(\.displayScale) private var displayScale

    public init(grid: PixelGrid, pointsPerCell: CGFloat = 2, label: String? = nil) {
        self.grid = grid; self.pointsPerCell = pointsPerCell; self.label = label
    }

    public static func cellPixels(pointsPerCell: CGFloat, scale: CGFloat) -> Int { max(1, Int((pointsPerCell * scale).rounded())) }

    public var body: some View {
        let scale = displayScale
        let cell = Self.cellPixels(pointsPerCell: pointsPerCell, scale: scale)
        Group {
            if let cg = grid.bitmap(cell: cell) {
                Image(decorative: cg, scale: scale)
                    .interpolation(.none)
                    .antialiased(false)
                    .resizable(resizingMode: .stretch)
                    .frame(width: CGFloat(grid.width * cell) / scale, height: CGFloat(grid.height * cell) / scale)
            }
        }
        .modifier(PixelAccessibility(label: label))
    }
}

private struct PixelAccessibility: ViewModifier {
    var label: String?
    func body(content: Content) -> some View {
        if let label {
            content.accessibilityElement().accessibilityLabel(label).accessibilityAddTraits(.isImage)
        } else {
            // Decorative: it sits next to the word "Anathema".
            content.accessibilityHidden(true)
        }
    }
}

/// The mark from the shared art, `size` points wide.
public struct PixelMark: View {
    var size: CGFloat

    public init(size: CGFloat = 26) { self.size = size }

    public var body: some View { PixelArt(grid: Art.mark, pointsPerCell: size / CGFloat(Art.mark.width)) }
}
