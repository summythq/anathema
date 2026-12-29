import Testing

@MainActor struct SaveTests {
    @Test func goingBackGivesEveryPartItsOwnVersion() async throws {
        let demo = Demo()
        demo.saveNow()
        let before = demo.components.map(\.installed)
        demo.startUpdate(demo.goesWith(demo.components.first { $0.name == "Start Menu" }!))
        while demo.updateStep != .ready { try await Task.sleep(for: .milliseconds(50)) }
        demo.finishUpdate()
        #expect(demo.components.map(\.installed) != before)
        #expect(demo.saves[0].name == "Before the update to Start Menu 0.1.3")
        demo.goBack(to: demo.saves[0])
        #expect(demo.components.map(\.installed) == before)
    }
    @Test func namesKeepTheirCapitals() {
        let demo = Demo()
        #expect(demo.parts.map(\.inSentence) == ["processor", "graphics", "Wi-Fi", "Ethernet", "sound", "USB"])
    }
    @Test func aDriveUnderTwoGigabytesIsTooSmall() {
        #expect(!USBDrive("Old", bytes: 1_000_000_000, holds: "Nothing").fits)
        #expect(USBDrive("Two", bytes: 2_000_000_000, holds: "Nothing").fits)
    }
}
