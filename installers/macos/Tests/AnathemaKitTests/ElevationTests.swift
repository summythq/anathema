import XCTest
@testable import AnathemaKit

final class ElevationTests: XCTestCase {
    func testWriteArguments() {
        let d = Drive(id: "disk4", model: "My Stick", size: 16_000_000_000, identity: "aa", confirm: "My Stick 0C41")
        XCTAssertEqual(Elevation.writeArguments(image: "/i mg", sha256: "ab", drive: d),
                       ["write", "--json", "--authopen", "--image", "/i mg", "--sha256", "ab", "--disk", "disk4", "--model", "My Stick",
                        "--size", "16000000000", "--identity", "aa", "--confirm", "My Stick 0C41"])
    }
}
