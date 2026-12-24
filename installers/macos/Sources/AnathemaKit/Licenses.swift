import Foundation

/// The text of the Licenses sheet: Anathema's own licence, the third party notices make-app.sh generated, and the
/// licences of the fonts in the app. All of it is read from the app's resources.
public enum Licenses {
    public static func text(resources: URL?) -> String {
        guard let resources else { return Texts.licensesUnavailable }
        func read(_ path: String) -> String? {
            try? String(contentsOf: resources.appendingPathComponent(path), encoding: .utf8)
        }
        let fonts = ["eb-garamond", "martian-mono", "pixelify-sans"].compactMap { read("Fonts/OFL-\($0).txt") }
        guard let own = read("LICENSE"), let notices = read("THIRD_PARTY.txt"), fonts.count == 3 else {
            return Texts.licensesUnavailable
        }
        return assemble(anathema: own, thirdParty: notices, fonts: fonts)
    }

    public static func assemble(anathema: String, thirdParty: String, fonts: [String]) -> String {
        func trim(_ s: String) -> String {
            s.replacingOccurrences(of: "\r\n", with: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        }
        // THIRD_PARTY.md opens with the same words as the heading above it.
        var notices = trim(thirdParty)
        if notices.hasPrefix("# Third-party code\n") { notices = trim(String(notices.drop { $0 != "\n" })) }
        return [("Anathema", trim(anathema)), ("Third-party code", Texts.rustLicenses + "\n\n" + notices), ("Fonts", fonts.map(trim).joined(separator: "\n\n"))]
            .map { "\($0.0)\n\n\($0.1)\n" }
            .joined(separator: "\n\n")
    }
}
