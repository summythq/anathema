import XCTest
@testable import AnathemaKit

final class HeldKernelTests: XCTestCase {
    private func info(_ extra: String) -> InstallInfo? {
        InstallInfo.parse(Data(#"{"format":1,"system":"0.2.0"\#(extra)}"#.utf8))
    }

    func testNothingHeld() {
        XCTAssertNil(info("")?.heldNote)
        XCTAssertNil(info(#","kernel_held":false,"held_driver":"AnathemaHDA""#)?.heldNote)
    }

    func testHeldKernelNamesTheDrivers() {
        XCTAssertEqual(info(#","kernel_held":true,"held_driver":"AnathemaGbE, AnathemaHDA""#)?.heldNote,
                       "Your previous kernel is still in use because of added drivers (AnathemaGbE, AnathemaHDA). Open Anathema Installer to finish updating them.")
    }

    func testHeldKernelWithoutNames() {
        XCTAssertEqual(info(#","kernel_held":true"#)?.heldNote,
                       "Your previous kernel is still in use because of added drivers. Open Anathema Installer to finish updating them.")
    }
}
