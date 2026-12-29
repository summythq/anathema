import Testing

@Suite struct USBTests {
    func drive(_ name: String, _ gigabytes: Int64) -> USBDrive { USBDrive(name, bytes: gigabytes * 1_000_000_000, holds: "Nothing") }

    @Test func nothingIsWrittenWithNoDrive() {
        let demo = Demo()
        let gone = demo.usbDrives[0]
        demo.usbDrives = []
        demo.makeInstaller(onto: gone, version: "0.1.3")
        #expect(demo.flashStep == .choosing, "writes to a drive that is not there")
    }

    @Test func aDriveTooSmallIsNotOffered() {
        let demo = Demo()
        let small = drive("Small", 8)
        demo.usbDrives = [small]
        #expect(small.fits)
        #expect(!drive("Tiny", 1).fits)
    }

    @Test func twoDrivesOfTheSameNameStayTwo() {
        let demo = Demo()
        demo.usbDrives = [drive("SanDisk Ultra", 32), drive("SanDisk Ultra", 8)]
        #expect(Set(demo.usbDrives.map(\.id)).count == 2)
    }

    @Test func unpluggedWhileWritingStops() async {
        let demo = Demo()
        demo.makeInstaller(onto: demo.usbDrives[0], version: "0.1.2")
        await until("writing") { if case .working(let part) = demo.flashStep { part > 0.45 } else { false } }
        demo.usbDrives.removeFirst()
        try? await Task.sleep(for: .seconds(6))
        #expect(demo.flashStep == .choosing, "said ready without the drive: \(demo.flashStep)")
    }

    @Test func stopInEachPhaseThenAgain() async {
        let demo = Demo()
        let target = demo.usbDrives[0]
        for phase in [0.05, 0.5, 0.9] {
            demo.makeInstaller(onto: target, version: "0.1.3")
            await until("phase \(phase)") { if case .working(let part) = demo.flashStep { part >= phase } else { false } }
            demo.stopInstaller()
            await until("stopped") { demo.flashStep == .choosing }
        }
        demo.makeInstaller(onto: target, version: "0.1.2")
        demo.go(.help)                                        // the choice stays with what is being written
        #expect(demo.installerTarget?.name == target.name && demo.installerVersion == "0.1.2")
        await until("done") { demo.flashStep == .done }
        demo.newInstaller()
        #expect(demo.flashStep == .choosing)
    }
}
