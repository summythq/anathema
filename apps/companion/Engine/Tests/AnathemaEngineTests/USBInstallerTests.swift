import CryptoKit
import XCTest
import AnathemaKit
@testable import AnathemaEngine

private let gigabyte = 1_000_000_000

/// Stands in for `anathema-flash`: says what the real one says, and keeps what it was asked.
private final class FakeFlash: FlashRunning, @unchecked Sendable {
    private let lock = NSLock()
    private var asked: [[String]] = []
    private var listed: [Drive] = []
    var calls: [[String]] { lock.withLock { asked } }
    var drives: [Drive] {
        get { lock.withLock { listed } }
        set { lock.withLock { listed = newValue } }
    }
    /// The download never ends by itself.
    var holdsDownload = false
    var writeFails = false

    private func done(_ events: [FlashEvent], code: Int32 = 0) -> FlashRun {
        let (stream, continuation) = AsyncStream.makeStream(of: FlashOutput.self)
        for event in events { continuation.yield(.event(event)) }
        continuation.yield(.exited(ExitInfo(code: code)))
        continuation.finish()
        return FlashRun(outputs: stream, canCancel: true, cancel: {})
    }

    func run(_ arguments: [String]) -> FlashRun {
        lock.withLock { asked.append(arguments) }
        switch arguments.first {
        case "disks": return done(drives.map { .disk($0) })
        case "fetch" where holdsDownload:
            let (stream, continuation) = AsyncStream.makeStream(of: FlashOutput.self)
            continuation.yield(.event(.step(id: "download", title: "Downloading")))
            return FlashRun(outputs: stream, canCancel: true) {
                continuation.yield(.exited(ExitInfo(code: 15, cancelled: true)))
                continuation.finish()
            }
        case "fetch": return done([.fetched(path: "/image.zst", sha256: "ab", version: arguments.last ?? "")])
        default: return done([], code: 2)
        }
    }

    func runElevated(_ arguments: [String]) -> FlashRun {
        lock.withLock { asked.append(arguments) }
        if writeFails { return done([.error(code: "io", text: "The USB drive couldn't be written.", hint: "Try another port.")], code: 1) }
        return done([.step(id: "write", title: "Writing"), .progress(done: 1, total: 2, unit: "bytes"), .done])
    }
}

private func stick(_ id: String = "disk4", ok: Bool = true, why: String = "", bus: String = "usb", removable: Bool = true,
                   system: Bool = false, identity: String = "one") -> Drive {
    Drive(id: id, model: "Stick", size: 16 * gigabyte, bus: bus, removable: removable, system: system, ok: ok, why: why,
          serial: "1234", identity: identity, confirm: "Stick 1234")
}

@MainActor final class USBInstallerTests: XCTestCase {
    private let key = Curve25519.Signing.PrivateKey()
    private var withdrawn: [String] = []
    private var published = ["0.1.4", "0.1.5"]
    private var online = true
    private var defaults: UserDefaults!

    override func setUp() async throws {
        defaults = UserDefaults(suiteName: "usb-\(UUID().uuidString)")
        withdrawn = []
        published = ["0.1.4", "0.1.5"]
        online = true
    }

    private func installer(_ flash: FakeFlash) throws -> PCUSBInstaller {
        let list = Data(#"{"format":1,"kind":"revoked","serial":1,"revoked":{"system":[\#(withdrawn.map { "\"\($0)\"" }.joined(separator: ","))],"app":[],"drivers":[]}}"#.utf8)
        let signature = Data(try key.signature(for: list).base64EncodedString().utf8)
        let releases = published.map { version in
            #"{"tag_name":"installer-v\#(version)","html_url":"https://github.com/x","assets":[{"name":"anathema-online-installer-\#(version)-x86_64.img.zst","browser_download_url":"https://github.com/x/i","size":1000}]}"#
        }
        let revoked = #"{"tag_name":"revoked","assets":[{"name":"revoked.json","browser_download_url":"https://github.com/x/list"},{"name":"revoked.json.sig","browser_download_url":"https://github.com/x/sig"}]}"#
        let answers = ["releases": Data("[\(releases.joined(separator: ","))]".utf8), "revoked": Data(revoked.utf8), "list": list, "sig": signature]
        let online = online
        let transport = UpdateTransport { request in
            guard online, let data = answers[request.url?.lastPathComponent ?? ""] else { throw URLError(.notConnectedToInternet) }
            return (data, 200)
        }
        let installer = PCUSBInstaller(runner: flash, cache: NSTemporaryDirectory() + "usb-tests", defaults: defaults,
                                       transport: transport, key: key.publicKey.rawRepresentation)
        installer.room = { _ in Int64(gigabyte) }
        return installer
    }

    private func offer() -> PCUSBInstaller.Offer { .init(version: "0.1.5", bytes: 1000) }

    func testOnlyTheNewestPublishedInstallerIsOffered() async throws {
        let found = try await installer(FakeFlash()).offer()
        XCTAssertEqual(try found.get(), .init(version: "0.1.5", bytes: 1000))
    }

    func testAWithdrawnInstallerIsNotOfferedOrWritten() async throws {
        withdrawn = ["0.1.5"]
        let flash = FakeFlash()
        flash.drives = [stick()]
        let installer = try installer(flash)
        guard case .failure(let trouble) = await installer.offer() else { return XCTFail("offered") }
        XCTAssertTrue(trouble.text.contains("was withdrawn"), trouble.text)
        guard case .failed(let why) = await installer.make(offer(), on: stick(), progress: { _ in }) else { return XCTFail("made") }
        XCTAssertTrue(why.contains("was withdrawn"), why)
        XCTAssertFalse(flash.calls.contains { $0.first == "write" })
    }

    func testWithoutInternetNothingIsOffered() async throws {
        online = false
        guard case .failure(let trouble) = await (try installer(FakeFlash())).offer() else { return XCTFail("offered") }
        XCTAssertTrue(trouble.text.contains("internet"), trouble.text)
    }

    func testOnlyRemovableUSBDrivesThatAreNotTheSystemsAreListed() async throws {
        let flash = FakeFlash()
        flash.drives = [stick("disk4"), stick("disk0", bus: "pci-express", removable: false), stick("disk5", system: true),
                        stick("disk6", bus: "secure digital"), stick("disk7", ok: false, why: "Too small.")]
        let found = await (try installer(flash)).drives()
        XCTAssertEqual(found?.map(\.id), ["disk4", "disk7"])
    }

    func testTheOfferedVersionIsDownloadedAndWrittenToTheDrivePicked() async throws {
        let flash = FakeFlash()
        flash.drives = [stick()]
        var parts: [Double] = []
        let outcome = await (try installer(flash)).make(offer(), on: stick(), progress: { parts.append($0) })
        XCTAssertEqual(outcome, .done)
        let fetch = try XCTUnwrap(flash.calls.first { $0.first == "fetch" })
        XCTAssertEqual(Array(fetch.suffix(2)), ["--version", "0.1.5"])
        let write = try XCTUnwrap(flash.calls.first { $0.first == "write" })
        for pair in [["--disk", "disk4"], ["--model", "Stick"], ["--size", String(16 * gigabyte)], ["--identity", "one"]] {
            let at = try XCTUnwrap(write.firstIndex(of: pair[0]))
            XCTAssertEqual(write[at + 1], pair[1])
        }
        XCTAssertTrue(write.contains("--authopen"))
        XCTAssertFalse(write.contains("--allow-fixed"))
        XCTAssertTrue(parts.contains { $0 >= PCUSBInstaller.writingFrom })
    }

    func testAnotherDriveUnderTheSameNameIsNotWritten() async throws {
        let flash = FakeFlash()
        flash.drives = [stick(identity: "two")]
        guard case .failed = await (try installer(flash)).make(offer(), on: stick(), progress: { _ in }) else { return XCTFail("made") }
        XCTAssertFalse(flash.calls.contains { $0.first == "write" })
    }

    func testTooLittleRoomIsSaidBeforeAnythingIsDownloaded() async throws {
        let flash = FakeFlash()
        let installer = try installer(flash)
        installer.room = { _ in 1000 }
        guard case .failed(let why) = await installer.make(offer(), on: stick(), progress: { _ in }) else { return XCTFail("made") }
        XCTAssertTrue(why.contains("free space"), why)
        XCTAssertTrue(flash.calls.isEmpty)
    }

    func testTheDownloadCanBeStopped() async throws {
        let flash = FakeFlash()
        flash.holdsDownload = true
        flash.drives = [stick()]
        let installer = try installer(flash)
        let made = Task { await installer.make(offer(), on: stick(), progress: { _ in }) }
        while !flash.calls.contains(where: { $0.first == "fetch" }) { try await Task.sleep(for: .milliseconds(10)) }
        installer.stop()
        let outcome = await made.value
        XCTAssertEqual(outcome, .stopped)
        XCTAssertFalse(flash.calls.contains { $0.first == "write" })
    }

    func testAFailedWriteIsSaidInWords() async throws {
        let flash = FakeFlash()
        flash.drives = [stick()]
        flash.writeFails = true
        let outcome = await (try installer(flash)).make(offer(), on: stick(), progress: { _ in })
        XCTAssertEqual(outcome, .failed("The USB drive couldn't be written. Try another port."))
    }
}
