import CryptoKit
import XCTest
@testable import AnathemaKit

private func hex(_ d: Data) -> String { SHA256.hash(data: d).map { String(format: "%02x", $0) }.joined() }

/// A manifest as JSON text with one file, with any field replaceable.
private func manifestJSON(format: String = "1", version: String = "0.2.0", minFrom: String? = "\"0.1.0\"", files: String? = nil,
                          name: String = "xkc.bin", target: String = "esp:anathema/xkc.bin", sha: String = String(repeating: "a", count: 64),
                          size: String = "123", component: String = "kexts") -> String {
    let file = files ?? #"[{"name":"\#(name)","target":"\#(target)","sha256":"\#(sha)","size":\#(size),"component":"\#(component)"}]"#
    let min = minFrom.map { #","min_from":\#($0)"# } ?? ""
    return #"{"format":\#(format),"version":"\#(version)","released":"2026-12-15","notes":"text"\#(min),"files":\#(file)}"#
}

final class ManifestRulesTests: XCTestCase {
    func parse(_ s: String) throws -> UpdateManifest { try ManifestRules.parse(Data(s.utf8)) }
    func rejects(_ s: String, _ why: String, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try parse(s), why, file: file, line: line) { XCTAssertTrue("\($0)".contains("manifest"), file: file, line: line) }
    }

    func testAGoodManifest() throws {
        let m = try parse(manifestJSON())
        XCTAssertEqual(m.version, "0.2.0"); XCTAssertEqual(m.minFrom, "0.1.0"); XCTAssertEqual(m.notes, "text"); XCTAssertEqual(m.totalSize, 123)
        XCTAssertEqual(m.files[0].component, "kexts")
        XCTAssertNil(try parse(manifestJSON(minFrom: nil)).minFrom, "min_from is optional")
        XCTAssertNil(try parse(manifestJSON(minFrom: "null")).minFrom)
    }

    func testFormatAndVersion() {
        rejects(manifestJSON(format: "2"), "format 2"); rejects(manifestJSON(format: "true"), "format true"); rejects(manifestJSON(format: "\"1\""), "format string")
        for v in ["0.2", "v0.2.0", "0.2.0-rc1", "1.2.x", ""] { rejects(manifestJSON(version: v), v) }
        rejects(manifestJSON(minFrom: "\"1.0\""), "bad min_from"); rejects(manifestJSON(minFrom: "5"), "numeric min_from")
        rejects("[]", "not an object"); rejects("nope", "not json")
    }

    func testFileCount() throws {
        rejects(manifestJSON(files: "[]"), "no files")
        func entry(_ i: Int) -> String { #"{"name":"f\#(i)","target":"esp:anathema/f\#(i)","sha256":"\#(String(repeating: "b", count: 64))","size":1,"component":"other"}"# }
        XCTAssertEqual(try parse(manifestJSON(files: "[" + (1...32).map(entry).joined(separator: ",") + "]")).files.count, 32)
        rejects(manifestJSON(files: "[" + (1...33).map(entry).joined(separator: ",") + "]"), "33 files")
        rejects(manifestJSON(files: "[" + [entry(1), entry(1)].joined(separator: ",") + "]"), "same file twice")
    }

    func testNames() throws {
        for n in ["a", "xkc.bin", "A_b-c.9", String(repeating: "a", count: 64)] { XCTAssertNoThrow(try parse(manifestJSON(name: n)), n) }
        for n in ["", "a b", "a/b", "../x", "..", ".", "é", String(repeating: "a", count: 65), "a\\u0000b"] { rejects(manifestJSON(name: n), n) }
    }

    func testSizes() throws {
        XCTAssertNoThrow(try parse(manifestJSON(size: "268435456")))
        for s in ["268435457", "-1", "1.5", "\"12\"", "true"] { rejects(manifestJSON(size: s), s) }
    }

    func testHashes() {
        for h in [String(repeating: "A", count: 64), String(repeating: "a", count: 63), String(repeating: "a", count: 65), String(repeating: "g", count: 64), ""] {
            rejects(manifestJSON(sha: h), h)
        }
    }

    func testComponents() throws {
        for c in ["loader", "kernel", "kexts", "boot-args", "other"] { XCTAssertNoThrow(try parse(manifestJSON(component: c)), c) }
        for c in ["Loader", "drivers", ""] { rejects(manifestJSON(component: c), c) }
    }

    func testTargets() throws {
        for t in ["esp:EFI/BOOT/BOOTX64.EFI", "esp:anathema/xkc.bin", "esp:anathema/" + String(repeating: "a", count: 40)] {
            XCTAssertNoThrow(try parse(manifestJSON(target: t)), t)
        }
        for t in ["esp:EFI/BOOT/OTHER.EFI", "esp:anathema/", "esp:anathema/" + String(repeating: "a", count: 41), "esp:anathema/update-pending",
                  "esp:anathema/xkc.prev", "esp:anathema/xkc.new", "esp:anathema/a/b", "esp:anathema/..", "esp:anathema/.", "esp:other/x",
                  "anathema/x", "/anathema/x", "esp:anathema/a b", "esp:EFI/BOOT/BOOTX64.EFI/x",
                  "esp:anathema/Update-Pending", "esp:anathema/UPDATE-ROLLED-BACK", "esp:anathema/x.PREV", "esp:anathema/x.New",
                  "esp:anathema/x.prev-absent", "esp:anathema/drivers", "esp:anathema/Drivers",
                  "esp:anathema/wanted", "esp:anathema/Wanted-Build.txt"] {
            rejects(manifestJSON(target: t), t)
        }
        XCTAssertNoThrow(try parse(manifestJSON(target: "esp:anathema/update-pending2")))
    }
}

final class SignatureTests: XCTestCase {
    let data = Data("{\"format\":1}".utf8)

    func testGoodAndBad() throws {
        let key = Curve25519.Signing.PrivateKey()
        let sig = try key.signature(for: data).base64EncodedString()
        let pub = key.publicKey.rawRepresentation
        XCTAssertNoThrow(try UpdateSignature.verify(manifest: data, signatureText: sig + "\n", key: pub))
        XCTAssertThrowsError(try UpdateSignature.verify(manifest: data + Data(" ".utf8), signatureText: sig, key: pub)) { XCTAssertEqual($0 as? UpdateSignature.Failure, .mismatch) }
        let other = Curve25519.Signing.PrivateKey().publicKey.rawRepresentation
        XCTAssertThrowsError(try UpdateSignature.verify(manifest: data, signatureText: sig, key: other)) { XCTAssertEqual($0 as? UpdateSignature.Failure, .mismatch) }
        XCTAssertThrowsError(try UpdateSignature.verify(manifest: data, signatureText: "!!not base64!!", key: pub)) { XCTAssertEqual($0 as? UpdateSignature.Failure, .badEncoding) }
        XCTAssertThrowsError(try UpdateSignature.verify(manifest: data, signatureText: Data(count: 63).base64EncodedString(), key: pub)) { XCTAssertEqual($0 as? UpdateSignature.Failure, .badLength) }
        XCTAssertThrowsError(try UpdateSignature.verify(manifest: data, signatureText: sig, key: Data(count: 5))) { XCTAssertEqual($0 as? UpdateSignature.Failure, .badKey) }
    }

    func testTheEmbeddedKeyIsAValidRawKey() {
        XCTAssertEqual(SystemUpdate.projectKey.count, 32)
        XCTAssertNoThrow(try Curve25519.Signing.PublicKey(rawRepresentation: SystemUpdate.projectKey))
    }
}

/// A release served from memory.
final class FakeRelease: @unchecked Sendable {
    let key = Curve25519.Signing.PrivateKey()
    var files: [String: Data] = [:]
    var served: [String: Data] = [:]
    var status: [String: Int] = [:]
    var version = "0.2.0"
    var minFrom: String? = "0.1.0"
    var sizeOverride: [String: Int] = [:]
    var shaOverride: [String: String] = [:]
    var hits: [String] = []
    var pieceSize = 100

    func add(_ name: String, _ data: Data, target: String? = nil, component: String = "kexts") {
        files[name] = data; served[name] = data
    }

    func manifest() -> Data {
        let entries = files.keys.sorted().map { n -> String in
            let d = files[n]!
            return #"{"name":"\#(n)","target":"esp:anathema/\#(n)","sha256":"\#(shaOverride[n] ?? hex(d))","size":\#(sizeOverride[n] ?? d.count),"component":"kexts"}"#
        }
        let min = minFrom.map { #","min_from":"\#($0)""# } ?? ""
        return Data(#"{"format":1,"version":"\#(version)","released":"2026-12-15","notes":"n"\#(min),"files":[\#(entries.joined(separator: ","))]}"#.utf8)
    }

    var assets: [ReleaseAsset] {
        (["manifest.json", "manifest.json.sig"] + files.keys.sorted()).map { ReleaseAsset(name: $0, url: "https://feed.test/\($0)") }
    }

    func sign(_ m: Data) -> Data { Data(try! key.signature(for: m).base64EncodedString().utf8) }

    func publish() {
        let m = manifest()
        served["manifest.json"] = m; served["manifest.json.sig"] = sign(m)
    }

    var transport: DownloadTransport {
        DownloadTransport { [self] url in
            let name = url.lastPathComponent
            hits.append(name)
            guard let data = served[name] else { return (status[name] ?? 404, AsyncThrowingStream { $0.finish() }) }
            let size = pieceSize
            return (status[name] ?? 200, AsyncThrowingStream { c in
                var i = 0
                while i < data.count { c.yield(data.subdata(in: i..<min(data.count, i + size))); i += size }
                c.finish()
            })
        }
    }

    func stager() -> UpdateStager { UpdateStager(transport: transport, key: key.publicKey.rawRepresentation) }
}

final class StagingTests: XCTestCase {
    func tmp() -> URL { FileManager.default.temporaryDirectory.appendingPathComponent("stage-\(UUID().uuidString)") }
    func release() -> FakeRelease {
        let r = FakeRelease()
        r.add("xkc.bin", Data((0..<1000).map { UInt8($0 % 251) }))
        r.add("BOOTX64.EFI", Data(repeating: 7, count: 333))
        r.publish()
        return r
    }
    func stage(_ r: FakeRelease, into dir: URL, installed: String? = "0.1.0", version: String = "0.2.0",
               progress: @escaping @Sendable (StageProgress) async -> Void = { _ in }) async throws -> StagedUpdate {
        try await r.stager().stage(assets: r.assets, expectedVersion: version, installed: installed, into: dir, progress: progress)
    }
    func stageError(_ r: FakeRelease, installed: String? = "0.1.0", version: String = "0.2.0") async -> StageError? {
        do { _ = try await stage(r, into: tmp(), installed: installed, version: version); return nil } catch { return error as? StageError }
    }

    func testStagesEverythingVerifiedAndReportsProgress() async throws {
        let r = release(), dir = tmp()
        let log = Box<[StageProgress]>([])
        let s = try await stage(r, into: dir) { p in log.mutate { $0.append(p) } }
        XCTAssertEqual(s.manifest.files.count, 2)
        XCTAssertEqual(try Data(contentsOf: dir.appendingPathComponent("xkc.bin")), r.files["xkc.bin"])
        XCTAssertEqual(try Data(contentsOf: dir.appendingPathComponent("manifest.json")), r.served["manifest.json"])
        XCTAssertTrue(FileManager.default.fileExists(atPath: dir.appendingPathComponent("manifest.json.sig").path))
        let seen = log.value
        XCTAssertEqual(seen.first, .verifyingManifest); XCTAssertEqual(seen.last, .verifyingFiles)
        XCTAssertTrue(seen.contains(.downloading(done: 1333, total: 1333)))
        // the signature is checked before any file is requested
        XCTAssertEqual(Array(r.hits.prefix(2)), ["manifest.json", "manifest.json.sig"])
    }

    func testStagingStartsFromAnEmptyFolder() async throws {
        let r = release(), dir = tmp()
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try Data("old".utf8).write(to: dir.appendingPathComponent("leftover"))
        _ = try await stage(r, into: dir)
        XCTAssertFalse(FileManager.default.fileExists(atPath: dir.appendingPathComponent("leftover").path))
    }

    func testAWrongHashStops() async {
        let r = release(); r.served["xkc.bin"]![5] ^= 0xff
        let e = await stageError(r)
        XCTAssertEqual(e, .hashMismatch("xkc.bin"))
    }

    func testAShortAndALongFileStop() async {
        var r = release(); r.served["xkc.bin"] = r.files["xkc.bin"]!.prefix(900)
        var e = await stageError(r)
        XCTAssertEqual(e, .sizeMismatch("xkc.bin", expected: 1000, got: 900))
        r = release(); r.served["xkc.bin"] = r.files["xkc.bin"]! + Data([1, 2, 3])
        e = await stageError(r)
        if case .sizeMismatch("xkc.bin", expected: 1000, got: let got)? = e { XCTAssertGreaterThan(got, 1000) } else { XCTFail("\(String(describing: e))") }
    }

    func testAMissingAssetStops() async {
        var r = release(); r.served["xkc.bin"] = nil
        var e = await stageError(r)
        XCTAssertEqual(e, .http("xkc.bin", 404))
        r = release()
        let assets = r.assets.filter { $0.name != "BOOTX64.EFI" }
        do { _ = try await r.stager().stage(assets: assets, expectedVersion: "0.2.0", installed: "0.1.0", into: tmp()) { _ in }; XCTFail("no error") }
        catch { e = error as? StageError; XCTAssertEqual(e, .missingAsset("BOOTX64.EFI")) }
        r = release()
        do { _ = try await r.stager().stage(assets: r.assets.filter { $0.name != "manifest.json.sig" }, expectedVersion: "0.2.0", installed: nil, into: tmp()) { _ in }
            XCTFail("no error") } catch { XCTAssertEqual(error as? StageError, .missingAsset("manifest.json.sig")) }
    }

    func testABadSignatureOrAWrongKeyStopsBeforeAnyFile() async {
        var r = release(); r.served["manifest.json.sig"] = Data(Data(count: 64).base64EncodedString().utf8)
        var e = await stageError(r)
        if case .signature? = e {} else { XCTFail("\(String(describing: e))") }
        XCTAssertEqual(r.hits, ["manifest.json", "manifest.json.sig"])
        r = release(); r.served["manifest.json.sig"] = Data("%%%".utf8)
        e = await stageError(r)
        if case .signature? = e {} else { XCTFail("\(String(describing: e))") }
        r = release()
        let wrong = UpdateStager(transport: r.transport, key: Curve25519.Signing.PrivateKey().publicKey.rawRepresentation)
        do { _ = try await wrong.stage(assets: r.assets, expectedVersion: "0.2.0", installed: nil, into: tmp()) { _ in }; XCTFail("no error") }
        catch { if case .signature? = error as? StageError {} else { XCTFail("\(error)") } }
        XCTAssertFalse(r.hits.contains("xkc.bin"))
    }

    func testATamperedManifestStops() async {
        let r = release(); r.served["manifest.json"] = Data(String(decoding: r.served["manifest.json"]!, as: UTF8.self).replacingOccurrences(of: "0.2.0", with: "0.2.1").utf8)
        let e = await stageError(r)
        if case .signature? = e {} else { XCTFail("\(String(describing: e))") }
    }

    func testASignedButInvalidManifestStops() async {
        let r = release(); let bad = Data(#"{"format":2}"#.utf8)
        r.served["manifest.json"] = bad; r.served["manifest.json.sig"] = r.sign(bad)
        let e = await stageError(r)
        if case .manifest? = e {} else { XCTFail("\(String(describing: e))") }
    }

    func testTheVersionMustMatchTheReleaseAndMinFromIsHonoured() async {
        let r = release()
        var e = await stageError(r, version: "0.3.0")
        XCTAssertEqual(e, .versionMismatch(expected: "0.3.0", got: "0.2.0"))
        r.minFrom = "0.1.5"; r.publish()
        e = await stageError(r, installed: "0.1.0")
        XCTAssertEqual(e, .tooOld(needs: "0.1.5", have: "0.1.0"))
        e = await stageError(r, installed: "0.1.5"); XCTAssertNil(e)
        e = await stageError(r, installed: nil); XCTAssertNil(e, "unknown installed version does not block")
    }

    func testNetworkErrorsAreReported() async {
        let r = release()
        let t = DownloadTransport { _ in throw URLError(.notConnectedToInternet) }
        do { _ = try await UpdateStager(transport: t, key: r.key.publicKey.rawRepresentation).stage(assets: r.assets, expectedVersion: "0.2.0", installed: nil, into: tmp()) { _ in }
            XCTFail("no error") } catch { if case .network? = error as? StageError {} else { XCTFail("\(error)") } }
    }
}

final class Box<T>: @unchecked Sendable {
    private let lock = NSLock(); private var v: T
    init(_ v: T) { self.v = v }
    var value: T { lock.lock(); defer { lock.unlock() }; return v }
    func mutate(_ f: (inout T) -> Void) { lock.lock(); f(&v); lock.unlock() }
}

final class HelperChannelTests: XCTestCase {
    func dir() -> URL { FileManager.default.temporaryDirectory.appendingPathComponent("helper-\(UUID().uuidString)") }
    func paths(_ d: URL) -> HelperPaths {
        HelperPaths(requests: d.appendingPathComponent("requests"), status: d.appendingPathComponent("status.json"),
                    installJSON: d.appendingPathComponent("install.json"), preinstalledDaemon: d.appendingPathComponent("x.plist"))
    }

    func testRequestFormatAndAtomicWrite() throws {
        let d = dir()
        let when = Date(timeIntervalSince1970: 1_800_000_000.25)
        let ch = HelperChannel(paths: paths(d), now: { when })
        let (file, at) = try ch.write(HelperRequest(action: .apply, staged: "/Users/x/Library/Caches/Anathema/updates/0.2.0"))
        XCTAssertEqual(at, when)
        XCTAssertEqual(file.deletingLastPathComponent().lastPathComponent, "requests")
        let name = file.lastPathComponent
        XCTAssertTrue(name.hasPrefix("1800000000250-") && name.hasSuffix(".json"), name)
        XCTAssertNotNil(name.range(of: #"^\d+-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\.json$"#, options: .regularExpression))
        XCTAssertEqual(String(decoding: try Data(contentsOf: file), as: UTF8.self), #"{"action":"apply","staged":"/Users/x/Library/Caches/Anathema/updates/0.2.0"}"#)
        // nothing else is left behind, in particular no temp file
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: paths(d).requests.path), [name])
        let (rb, _) = try ch.write(HelperRequest(action: .rollback))
        XCTAssertEqual(String(decoding: try Data(contentsOf: rb), as: UTF8.self), #"{"action":"rollback"}"#)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: paths(d).requests.path).count, 2)
    }

    func testAnUnwritableFolderIsAnError() throws {
        let d = dir()
        try FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        try Data().write(to: paths(d).requests)   // a file where the folder should be
        XCTAssertThrowsError(try HelperChannel(paths: paths(d)).write(HelperRequest(action: .rollback))) {
            if case HelperError.cannotWriteRequest? = $0 as? HelperError {} else { XCTFail("\($0)") }
        }
    }

    func testStatusParsing() throws {
        let s = HelperStatus.parse(Data(#"{"state":"working","action":"apply","version":"0.2.0","message":"Copying files","step":"copy","progress":0.4,"at":"2026-12-15T10:00:03Z"}"#.utf8))!
        XCTAssertEqual(s.state, .working); XCTAssertEqual(s.action, .apply); XCTAssertEqual(s.step, "copy"); XCTAssertEqual(s.progress, 0.4)
        XCTAssertEqual(s.at, Date(timeIntervalSince1970: 1_797_328_803))
        XCTAssertEqual(HelperStatus.parse(Data(#"{"state":"rolled-back","action":"rollback"}"#.utf8))?.state, .rolledBack)
        XCTAssertEqual(HelperStatus.parse(Data(#"{"state":"weird"}"#.utf8))?.state, .unknown)
        XCTAssertEqual(HelperStatus.parse(Data(#"{"state":"working","progress":7,"at":"2026-12-15T10:00:03.250Z"}"#.utf8))?.progress, 1)
        XCTAssertNotNil(HelperStatus.parse(Data(#"{"state":"working","at":"2026-12-15T10:00:03.250Z"}"#.utf8))?.at)
        XCTAssertNil(HelperStatus.parse(Data("garbage".utf8)))
    }

    func testStaleStatusIsOlderThanTheRequest() {
        let requested = Date(timeIntervalSince1970: 1_800_000_000.7)
        XCTAssertTrue(HelperStatus(state: .done, at: Date(timeIntervalSince1970: 1_799_999_999)).isStale(since: requested))
        XCTAssertTrue(HelperStatus(state: .done).isStale(since: requested), "no time at all")
        // whole second clock in the helper: the same second is not stale
        XCTAssertFalse(HelperStatus(state: .working, at: Date(timeIntervalSince1970: 1_800_000_000)).isStale(since: requested))
        XCTAssertFalse(HelperStatus(state: .working, at: Date(timeIntervalSince1970: 1_800_000_005)).isStale(since: requested))
    }

    /// A clock that only moves when the poll loop sleeps.
    final class Clock: @unchecked Sendable {
        let lock = NSLock(); var t = Date(timeIntervalSince1970: 1_800_000_000); var sleeps = 0
        var now: Date { lock.lock(); defer { lock.unlock() }; return t }
        func advance(_ s: TimeInterval) { lock.lock(); t = t.addingTimeInterval(s); sleeps += 1; lock.unlock() }
    }

    func testWaitIgnoresOldStatusThenFollowsTheJob() async throws {
        let clock = Clock()
        let requested = clock.now
        let script: [HelperStatus?] = [
            HelperStatus(state: .done, action: .apply, at: requested.addingTimeInterval(-3600)),   // last week's job
            nil,
            HelperStatus(state: .working, action: .apply, step: "copy", progress: 0.5, at: requested),
            HelperStatus(state: .done, action: .rollback, at: requested.addingTimeInterval(1)),    // another action
            HelperStatus(state: .done, action: .apply, progress: 1, at: requested.addingTimeInterval(2)),
        ]
        let i = Box(0)
        let ch = HelperChannel(paths: .system, now: { clock.now }, sleep: { clock.advance($0) },
                               readStatus: { _, _ in let n = i.value; i.mutate { $0 += 1 }; return script[min(n, script.count - 1)] })
        let seen = Box<[HelperState]>([])
        let end = try await ch.wait(for: .apply, since: requested) { s in seen.mutate { $0.append(s.state) } }
        XCTAssertEqual(end.state, .done)
        XCTAssertEqual(seen.value, [.working, .done])
        XCTAssertEqual(clock.sleeps, 4)
    }

    func testWaitTimesOutAfterTenMinutes() async {
        let clock = Clock()
        let ch = HelperChannel(paths: .system, now: { clock.now }, sleep: { clock.advance($0) }, readStatus: { _, _ in nil })
        do { _ = try await ch.wait(for: .apply, since: clock.now) { _ in }; XCTFail("returned") }
        catch { XCTAssertEqual(error as? HelperError, .timedOut) }
        XCTAssertEqual(clock.sleeps, 1200)
    }

    func testTheDefaultReaderUsesTheStatusFile() async throws {
        let d = dir(); try FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        let clock = Clock()
        try Data(#"{"state":"failed","action":"apply","message":"disk full","at":"2027-01-15T08:00:00Z"}"#.utf8).write(to: paths(d).status)
        let ch = HelperChannel(paths: paths(d), now: { clock.now }, sleep: { clock.advance($0) })
        let end = try await ch.wait(for: .apply, since: Date(timeIntervalSince1970: 1_800_000_000)) { _ in }
        XCTAssertEqual(end.state, .failed); XCTAssertEqual(end.message, "disk full")
    }
}

final class InstallInfoTests: XCTestCase {
    let full = #"{"format":1,"system":"0.2.0","build":"abc1234","built":"2026-12-14","components":{"loader":"0.1.0","kexts":"0.2.0","kernel":"27.3 (26C5056a)"},"previous":{"system":"0.1.0","components":{"loader":"0.1.0"}},"updated":"2026-12-15T09:30:00Z"}"#

    func testParsing() throws {
        let i = try XCTUnwrap(InstallInfo.parse(Data(full.utf8)))
        XCTAssertEqual(i.system, "0.2.0"); XCTAssertEqual(i.systemText, "0.2.0 (abc1234)"); XCTAssertEqual(i.components["kexts"], "0.2.0")
        XCTAssertEqual(i.previous?.system, "0.1.0"); XCTAssertEqual(i.updated, Date(timeIntervalSince1970: 1_797_327_000))
        let n = try XCTUnwrap(InstallInfo.parse(Data(#"{"format":1,"system":"0.1.0","build":"abc1234","built":"2026-12-14","components":{},"previous":null,"updated":null}"#.utf8)))
        XCTAssertNil(n.previous); XCTAssertNil(n.updated)
        XCTAssertNil(InstallInfo.parse(Data(#"{"format":2,"system":"0.1.0"}"#.utf8))); XCTAssertNil(InstallInfo.parse(Data("x".utf8)))
        XCTAssertNil(InstallInfo.load(from: URL(fileURLWithPath: "/nonexistent/install.json")))
    }
}

final class FeedOverrideTests: XCTestCase {
    func defaults() -> UserDefaults { UserDefaults(suiteName: "feed-\(UUID().uuidString)")! }

    func testTheOverrideIsReadOnlyWhenItIsAWebAddress() {
        let d = defaults()
        XCTAssertEqual(SystemUpdate.feedURL(defaults: d), UpdateLogic.releasesURL)
        d.set("http://192.168.1.5:8000/releases.json", forKey: SystemUpdate.feedOverrideKey)
        XCTAssertEqual(SystemUpdate.feedURL(defaults: d).absoluteString, "http://192.168.1.5:8000/releases.json")
        for bad in ["file:///etc/passwd", "ftp://x/y", "nonsense", ""] {
            d.set(bad, forKey: SystemUpdate.feedOverrideKey)
            XCTAssertEqual(SystemUpdate.feedURL(defaults: d), UpdateLogic.releasesURL, bad)
        }
    }

    func testTheCheckerAsksTheOverrideAndAcceptsItsLocalLinksOnlyThen() async {
        let json = #"[{"tag_name":"system-v0.2.0","html_url":"http://10.0.2.2:8000/page","assets":[{"name":"manifest.json","browser_download_url":"http://10.0.2.2:8000/manifest.json"}]},"# + Feed.release + "]"
        let revoked = Feed()
        let seen = Box<[String]>([])
        let t = UpdateTransport { r in
            if let file = revoked.served[r.url!.lastPathComponent] { return (file, 200) }
            if r.url == UpdateLogic.revokedURL { return (Data(Feed.release.utf8), 200) }
            seen.mutate { $0.append(r.url!.absoluteString) }
            return (Data(json.utf8), 200)
        }
        let feed = URL(string: "http://10.0.2.2:8000/releases.json")!
        let over = UpdateChecker(appVersion: "0.1.0", bundle: BundleInfo(installer: "0.1.0"), transport: t, cacheFile: nil, flavor: .system, feedURL: feed,
                                 key: revoked.key.publicKey.rawRepresentation, serials: revoked.serials)
        guard case .available(let u) = await over.outcome() else { return XCTFail("not offered") }
        XCTAssertEqual(seen.value, [feed.absoluteString])
        XCTAssertEqual(u.assets?.map(\.name), ["manifest.json"])
        let normal = UpdateChecker(appVersion: "0.1.0", bundle: BundleInfo(installer: "0.1.0"), transport: t, cacheFile: nil, flavor: .system,
                                   key: revoked.key.publicKey.rawRepresentation, serials: revoked.serials)
        let normalOutcome = await normal.outcome()
        XCTAssertEqual(normalOutcome, .upToDate, "plain http links are not trusted on the real feed")
        XCTAssertEqual(seen.value.last, UpdateLogic.releasesURL.absoluteString)
    }
}

/// The format tools/release/sign-sums.sh writes (`openssl pkeyutl -sign -rawin`, base64), made with a throwaway key.
final class ReleaseSignatureTests: XCTestCase {
    func testAnOpenSSLSignatureFromTheReleaseScriptIsAccepted() throws {
        let key = try XCTUnwrap(Data(base64Encoded: "mO61iSUtkgTMwbqDB+ptdMAoz72hfr7YJH1x6PT/+JA="))
        let sums = Data("2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881  Anathema-macos-9.9.9.zip\n".utf8)
        let sig = "F8tA46VGx3QUCpaVBbTjKvvFyDz5L1XvxksJg0LuMdql0kt+blqJggeHmrT2Ls89JgvNahEvs8mI6GUiFuERDg==\n"
        XCTAssertNoThrow(try UpdateSignature.verify(manifest: sums, signatureText: sig, key: key))
        XCTAssertThrowsError(try UpdateSignature.verify(manifest: sums + Data([10]), signatureText: sig, key: key))
    }
}
