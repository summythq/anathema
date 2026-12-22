import XCTest
@testable import AnathemaKit

final class SystemUpdateTests: XCTestCase {
    /// The files that keep the way back from added drivers: no update may name them.
    func testNoUpdateTargetsTheDriversFallback() {
        XCTAssertTrue(ManifestRules.validTarget("esp:anathema/xkc.bin"))
        for name in ["xkc-plain.bin", "XKC-Plain.bin", "drivers-state", "no-extra-drivers"] {
            XCTAssertFalse(ManifestRules.validTarget("esp:anathema/\(name)"), name)
        }
    }
}
