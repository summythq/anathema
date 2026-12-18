import XCTest
@testable import AnathemaKit

final class LicensesTests: XCTestCase {
    func testThreeHeadingsInOrderAroundTheParts() {
        let text = Licenses.assemble(anathema: "MIT License\n", thirdParty: "# Third-party code\n\n## lzfse\n",
                                     fonts: ["OFL one\n", "OFL two\n"])
        XCTAssertEqual(text, "Anathema\n\nMIT License\n\n\nThird-party code\n\n## lzfse\n\n\nFonts\n\nOFL one\n\nOFL two\n")
    }

    func testResourcesAreReadAndAMissingOneSaysSo() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("licenses-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir.appendingPathComponent("Fonts"), withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        for name in ["LICENSE", "Fonts/OFL-eb-garamond.txt", "Fonts/OFL-martian-mono.txt", "Fonts/OFL-pixelify-sans.txt"] {
            try "text of \(name)".write(to: dir.appendingPathComponent(name), atomically: true, encoding: .utf8)
        }
        XCTAssertEqual(Licenses.text(resources: dir), Texts.licensesUnavailable)
        try "notices".write(to: dir.appendingPathComponent("THIRD_PARTY.txt"), atomically: true, encoding: .utf8)
        let text = Licenses.text(resources: dir)
        XCTAssertTrue(text.contains("text of LICENSE") && text.contains("notices") && text.contains("OFL-pixelify-sans"))
        XCTAssertEqual(Licenses.text(resources: nil), Texts.licensesUnavailable)
    }
}
