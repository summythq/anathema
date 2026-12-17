import CryptoKit
import XCTest
@testable import AnathemaKit

private var fm: FileManager { .default }
/// A throwaway keypair for this test run.
private let testKey = Curve25519.Signing.PrivateKey()

private func temp(_ name: String = "t") -> URL {
    let u = fm.temporaryDirectory.appendingPathComponent("anaupd-\(name)-\(UUID().uuidString)")
    try! fm.createDirectory(at: u, withIntermediateDirectories: true)
    return u
}

private func shell(_ exe: String, _ args: [String], env: [String: String] = [:]) -> Int32 {
    let p = Process()
    p.executableURL = URL(fileURLWithPath: exe); p.arguments = args
    p.environment = ProcessInfo.processInfo.environment.merging(env) { $1 }
    try! p.run(); p.waitUntilExit()
    return p.terminationStatus
}

final class UpdateScriptTests: XCTestCase {
    struct Rig {
        var root: URL, target: URL, new: URL, backup: URL, log: URL, fakeOpen: URL, home: URL, pwn: URL, script: URL, deadPID: Int32
    }

    /// Names with spaces, quotes, $() and backticks everywhere.
    func rig() throws -> Rig {
        let root = temp("script")
        let weird = root.appendingPathComponent("My \"Apps\" & it's")
        let pwn = root.appendingPathComponent("pwned")
        let target = weird.appendingPathComponent("An'athema $(touch \(pwn.path)) `touch \(pwn.path)`.app")
        let stage = weird.appendingPathComponent(".Anathema-update stage")
        let new = stage.appendingPathComponent("Anathema.app")
        let backup = weird.appendingPathComponent(".Anathema-old \"x\".app")
        for d in [target, new] { try fm.createDirectory(at: d, withIntermediateDirectories: true) }
        try Data("old".utf8).write(to: target.appendingPathComponent("which"))
        try Data("new".utf8).write(to: new.appendingPathComponent("which"))
        let log = root.appendingPathComponent("open.log")
        let fakeOpen = root.appendingPathComponent("fake-open.sh")
        try Data("#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> \"\(log.path)\"; done\n".utf8).write(to: fakeOpen)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: fakeOpen.path)
        let home = root.appendingPathComponent("home")
        try fm.createDirectory(at: home, withIntermediateDirectories: true)
        let script = root.appendingPathComponent("update.sh")
        try Data(UpdateScript.text.utf8).write(to: script)
        // a process id that is certainly gone
        let p = Process(); p.executableURL = URL(fileURLWithPath: "/usr/bin/true"); try p.run(); p.waitUntilExit()
        return Rig(root: root, target: target, new: new, backup: backup, log: log, fakeOpen: fakeOpen, home: home, pwn: pwn,
                   script: script, deadPID: p.processIdentifier)
    }

    func runScript(_ r: Rig, running: String, wait: String = "2", page: String = "https://github.com/summythq/anathema/releases/tag/installer-v9.9.9") -> Int32 {
        shell("/bin/sh", [r.script.path, String(r.deadPID), r.new.path, r.target.path, r.backup.path, page],
              env: ["ANATHEMA_OPEN": r.fakeOpen.path, "ANATHEMA_RUNNING": running, "ANATHEMA_LAUNCH_WAIT": wait, "HOME": r.home.path])
    }

    func testSwapWithHostilePathsRunsNothingExtraAndKeepsTheOldAppInTheTrash() throws {
        let r = try rig(); defer { try? fm.removeItem(at: r.root) }
        XCTAssertEqual(runScript(r, running: "/usr/bin/true"), 0)
        XCTAssertEqual(try String(contentsOf: r.target.appendingPathComponent("which")), "new")
        XCTAssertFalse(fm.fileExists(atPath: r.pwn.path), "a path was run as shell text")
        XCTAssertFalse(fm.fileExists(atPath: r.backup.path), "the old app moved to the Trash")
        let trash = try fm.contentsOfDirectory(atPath: r.home.appendingPathComponent(".Trash").path)
        XCTAssertEqual(trash.count, 1)
        XCTAssertEqual(try String(contentsOf: r.home.appendingPathComponent(".Trash/\(trash[0])/which")), "old")
        XCTAssertEqual(try String(contentsOf: r.log).split(separator: "\n").map(String.init), ["-n", r.target.path])
        XCTAssertFalse(fm.fileExists(atPath: r.new.deletingLastPathComponent().path), "the staging folder is gone")
        XCTAssertFalse(fm.fileExists(atPath: r.script.path), "the script removes itself")
    }

    func testIfTheNewAppNeverStartsTheOldOneComesBackAndThePageOpens() throws {
        let r = try rig(); defer { try? fm.removeItem(at: r.root) }
        let page = "https://github.com/summythq/anathema/releases/tag/installer-v9.9.9"
        XCTAssertEqual(runScript(r, running: "/usr/bin/false", wait: "1", page: page), 1)
        XCTAssertEqual(try String(contentsOf: r.target.appendingPathComponent("which")), "old")
        XCTAssertFalse(fm.fileExists(atPath: r.backup.path))
        XCTAssertEqual(try String(contentsOf: r.log).split(separator: "\n").map(String.init), ["-n", r.target.path, "-n", r.target.path, page])
        XCTAssertFalse(fm.fileExists(atPath: r.pwn.path))
    }

    func testIfTheSwapCannotStartNothingChangesAndThePageOpens() throws {
        let r = try rig(); defer { try? fm.removeItem(at: r.root) }
        try fm.removeItem(at: r.target)   // nothing to move: the first mv fails
        XCTAssertEqual(runScript(r, running: "/usr/bin/true"), 1)
        XCTAssertTrue(try String(contentsOf: r.log).contains("installer-v9.9.9"))
        XCTAssertFalse(fm.fileExists(atPath: r.pwn.path))
    }

    func testTheScriptTextHasNoPathsInIt() {
        XCTAssertFalse(UpdateScript.text.contains("/Applications"))
        XCTAssertTrue(UpdateScript.text.hasPrefix("#!/bin/sh"))
    }

    func testDetachedCommandPassesEverythingAsPositionalArguments() {
        let script = URL(fileURLWithPath: "/tmp/a b/it's \"x\".sh")
        let c = UpdateInstaller.detachedCommand(script: script, args: ["1", "/Apps/My \"App\".app", "$(rm -rf /)"])
        XCTAssertEqual(c.exe, "/bin/sh")
        XCTAssertEqual(c.args[0], "-c")
        XCTAssertFalse(c.args[1].contains("rm -rf"), "the text of the command holds no argument")
        XCTAssertFalse(c.args[1].contains("a b"))
        XCTAssertEqual(Array(c.args[2...]), [script.path, "1", "/Apps/My \"App\".app", "$(rm -rf /)"])
        // run it for real with an echo script
        let root = temp("detach"); defer { try? fm.removeItem(at: root) }
        let out = root.appendingPathComponent("out with space.txt")
        let s = root.appendingPathComponent("it's s.sh")
        try! Data("#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> \"\(out.path)\"; done\n".utf8).write(to: s)
        let hostile = "$(touch \(root.path)/boom) \"q\" 'r'"
        XCTAssertNoThrow(try UpdateInstaller.launchDetached(s, [hostile, "two words"]))
        for _ in 0..<50 where !fm.fileExists(atPath: out.path) { Thread.sleep(forTimeInterval: 0.1) }
        Thread.sleep(forTimeInterval: 0.2)
        XCTAssertEqual(try? String(contentsOf: out).split(separator: "\n").map(String.init), [hostile, "two words"])
        XCTAssertFalse(fm.fileExists(atPath: root.appendingPathComponent("boom").path))
    }
}

final class UpdateInstallerTests: XCTestCase {
    /// A real zip of a fake Anathema.app, and the pieces to install it into a temp folder.
    struct Setup {
        var root: URL, appURL: URL, zip: URL, sums: URL, update: AvailableUpdate, zipHash: String
    }

    func setup(sumsHash: String? = nil, includeLine: Bool = true, appName: String = "Anathema.app") throws -> Setup {
        let root = temp("install")
        let src = root.appendingPathComponent("src/Anathema.app/Contents")
        try fm.createDirectory(at: src, withIntermediateDirectories: true)
        try Data("new".utf8).write(to: src.appendingPathComponent("marker"))
        let zip = root.appendingPathComponent("Anathema-macos-9.9.9.zip")
        XCTAssertEqual(shell("/usr/bin/ditto", ["-c", "-k", "--keepParent", root.appendingPathComponent("src/Anathema.app").path, zip.path]), 0)
        let hash = try UpdateInstaller.sha256Hex(of: zip)
        let sums = root.appendingPathComponent("SHA256SUMS")
        let line = "version: 9.9.9\n" + (includeLine ? "\(sumsHash ?? hash)  Anathema-macos-9.9.9.zip\n" : "\(hash)  other.zip\n")
        try Data(line.utf8).write(to: sums)
        try Data((try testKey.signature(for: Data(line.utf8)).base64EncodedString() + "\n").utf8)
            .write(to: root.appendingPathComponent("SHA256SUMS.sig"))
        let apps = root.appendingPathComponent("Apps")
        try fm.createDirectory(at: apps.appendingPathComponent(appName), withIntermediateDirectories: true)
        let update = AvailableUpdate(version: "9.9.9", page: URL(string: "https://github.com/summythq/anathema/releases/tag/installer-v9.9.9")!,
                                     assetName: "Anathema-macos-9.9.9.zip",
                                     assetURL: URL(string: "https://github.com/x/Anathema-macos-9.9.9.zip")!,
                                     sumsURL: URL(string: "https://github.com/x/SHA256SUMS")!,
                                     sigURL: URL(string: "https://github.com/x/SHA256SUMS.sig")!)
        return Setup(root: root, appURL: apps.appendingPathComponent(appName), zip: zip, sums: sums, update: update, zipHash: hash)
    }

    func installer(_ s: Setup, codesign: @escaping @Sendable (String, [String]) -> (status: Int32, output: String),
                   launched: Counter = Counter(), launchFails: Bool = false) -> UpdateInstaller {
        let zip = s.zip, sums = s.sums
        return UpdateInstaller(
            download: { url, dest in
                switch url.lastPathComponent {
                case "SHA256SUMS": try fm.copyItem(at: sums, to: dest)
                case "SHA256SUMS.sig": try fm.copyItem(at: sums.appendingPathExtension("sig"), to: dest)
                default: try fm.copyItem(at: zip, to: dest)
                }
            },
            run: { exe, args in exe == "/usr/bin/codesign" ? codesign(exe, args) : UpdateInstaller.runProcess(exe, args) },
            launchScript: { script, args in
                if launchFails { throw URLError(.cannotCreateFile) }
                launched.hit(args.joined(separator: "|"))
                XCTAssertTrue(fm.fileExists(atPath: script.path))
                try? fm.removeItem(at: script)
            },
            tempRoot: s.root,
            key: testKey.publicKey.rawRepresentation,
            appVersion: "1.0.0")
    }

    let okSign: @Sendable (String, [String]) -> (status: Int32, output: String) = { _, args in
        args.first == "-dv" ? (0, "TeamIdentifier=TEAM123\n") : (0, "")
    }

    func isPage(_ o: UpdateOutcome) -> String? { if case .openPage(_, let why) = o { return why } else { return nil } }

    func testGoodUpdateStagesNextToTheAppAndStartsTheScript() async throws {
        let s = try setup(); defer { try? fm.removeItem(at: s.root) }
        let launched = Counter()
        let out = await installer(s, codesign: okSign, launched: launched).install(s.update, appURL: s.appURL, pid: 4242)
        XCTAssertEqual(out, .relaunching)
        XCTAssertEqual(launched.count, 1)
        let args = launched.seen[0].split(separator: "|", omittingEmptySubsequences: false).map(String.init)
        XCTAssertEqual(args[0], "4242")
        XCTAssertTrue(args[1].hasSuffix("/Anathema.app"))
        XCTAssertEqual(URL(fileURLWithPath: args[1]).deletingLastPathComponent().deletingLastPathComponent().path, s.appURL.deletingLastPathComponent().path,
                       "staged inside the app's own folder so the swap is a rename")
        XCTAssertEqual(try String(contentsOf: URL(fileURLWithPath: args[1]).appendingPathComponent("Contents/marker")), "new")
        XCTAssertEqual(args[2], s.appURL.path)
        XCTAssertEqual(args[4], s.update.page.absoluteString)
        XCTAssertTrue(fm.fileExists(atPath: s.appURL.path), "the old app is untouched until the script runs")
    }

    func testChecksumMismatchMissingLineAndCorruptionRefuse() async throws {
        for (name, s) in [("mismatch", try setup(sumsHash: String(repeating: "0", count: 64))), ("missing", try setup(includeLine: false))] {
            defer { try? fm.removeItem(at: s.root) }
            let launched = Counter()
            let out = await installer(s, codesign: okSign, launched: launched).install(s.update, appURL: s.appURL, pid: 1)
            XCTAssertNotNil(isPage(out), name)
            XCTAssertEqual(launched.count, 0, name)
            XCTAssertEqual(try fm.contentsOfDirectory(atPath: s.appURL.deletingLastPathComponent().path), ["Anathema.app"], "\(name): nothing left behind")
        }
    }

    func testBadSignatureAndWrongTeamRefuse() async throws {
        let s = try setup(); defer { try? fm.removeItem(at: s.root) }
        let bad: @Sendable (String, [String]) -> (status: Int32, output: String) = { _, a in a.first == "--verify" ? (1, "invalid") : (0, "TeamIdentifier=T\n") }
        var launched = Counter()
        var out = await installer(s, codesign: bad, launched: launched).install(s.update, appURL: s.appURL, pid: 1)
        XCTAssertEqual(isPage(out), "the new app's signature is not valid"); XCTAssertEqual(launched.count, 0)

        // running app has a Team ID, the new one has another
        let teams: @Sendable (String, [String]) -> (status: Int32, output: String) = { _, a in
            if a.first == "-dv" { return (0, a.last!.contains("Apps/Anathema.app") ? "TeamIdentifier=OLDTEAM\n" : "TeamIdentifier=NEWTEAM\n") }
            return (0, "")
        }
        launched = Counter()
        out = await installer(s, codesign: teams, launched: launched).install(s.update, appURL: s.appURL, pid: 1)
        XCTAssertEqual(isPage(out), "the new app is signed by someone else"); XCTAssertEqual(launched.count, 0)

        // ad-hoc running app: any valid signature passes
        let adhoc: @Sendable (String, [String]) -> (status: Int32, output: String) = { _, a in
            a.first == "-dv" ? (0, "TeamIdentifier=not set\n") : (0, "")
        }
        launched = Counter()
        out = await installer(s, codesign: adhoc, launched: launched).install(s.update, appURL: s.appURL, pid: 1)
        XCTAssertEqual(out, .relaunching)
    }

    func testCannotReplaceCasesOpenThePage() async throws {
        let s = try setup(); defer { try? fm.removeItem(at: s.root) }
        let launched = Counter()
        let inst = installer(s, codesign: okSign, launched: launched)
        var out = await inst.install(s.update, appURL: URL(fileURLWithPath: "/private/var/folders/x/AppTranslocation/ABC/d/Anathema.app"), pid: 1)
        XCTAssertEqual(isPage(out), "the app is translocated")
        out = await inst.install(s.update, appURL: URL(fileURLWithPath: "/usr/bin/true"), pid: 1)
        XCTAssertEqual(isPage(out), "not running from an app")
        out = await inst.install(s.update, appURL: URL(fileURLWithPath: "/System/Applications/Chess.app"), pid: 1)
        XCTAssertNotNil(isPage(out), "a read-only folder")
        var noFiles = s.update; noFiles.assetURL = nil
        out = await inst.install(noFiles, appURL: s.appURL, pid: 1)
        XCTAssertNotNil(isPage(out))
        XCTAssertEqual(launched.count, 0)
    }

    func testDownloadFailureAndScriptFailureFallBackAndLeaveNothing() async throws {
        let s = try setup(); defer { try? fm.removeItem(at: s.root) }
        let failing = UpdateInstaller(download: { _, _ in throw URLError(.timedOut) }, run: UpdateInstaller.runProcess,
                                      launchScript: { _, _ in XCTFail("must not start") }, tempRoot: s.root)
        let out = await failing.install(s.update, appURL: s.appURL, pid: 1)
        XCTAssertEqual(isPage(out), "the download failed")
        let out2 = await installer(s, codesign: okSign, launchFails: true).install(s.update, appURL: s.appURL, pid: 1)
        XCTAssertEqual(isPage(out2), "the update could not be started")
        XCTAssertEqual(try fm.contentsOfDirectory(atPath: s.appURL.deletingLastPathComponent().path), ["Anathema.app"])
    }

    func testOnlyAGoodSignatureOnTheSumsInstalls() async throws {
        let s = try setup(); defer { try? fm.removeItem(at: s.root) }
        let sigFile = s.sums.appendingPathExtension("sig")
        let launched = Counter()
        func refused(_ inst: UpdateInstaller, _ update: AvailableUpdate, _ name: String) async throws {
            let out = await inst.install(update, appURL: s.appURL, pid: 1)
            XCTAssertEqual(out, .unsigned(update.page), name)
            XCTAssertEqual(launched.count, 0, name)
            XCTAssertEqual(try fm.contentsOfDirectory(atPath: s.appURL.deletingLastPathComponent().path), ["Anathema.app"], name)
        }
        var missing = s.update; missing.sigURL = nil
        try await refused(installer(s, codesign: okSign, launched: launched), missing, "no signature")

        var other = installer(s, codesign: okSign, launched: launched)
        other.key = Curve25519.Signing.PrivateKey().publicKey.rawRepresentation
        try await refused(other, s.update, "signed by someone else")

        for bad in [try testKey.signature(for: Data("something else".utf8)).base64EncodedString(), "not base64", ""] {
            try Data(bad.utf8).write(to: sigFile)
            try await refused(installer(s, codesign: okSign, launched: launched), s.update, "bad signature \(bad)")
        }
        // the list edited after it was signed, with its real signature still beside it
        let signed = try Data(contentsOf: s.sums)
        try Data((try testKey.signature(for: signed).base64EncodedString() + "\n").utf8).write(to: sigFile)
        try (signed + Data("0000  extra.zip\n".utf8)).write(to: s.sums)
        try await refused(installer(s, codesign: okSign, launched: launched), s.update, "tampered SHA256SUMS")
        XCTAssertEqual(InstallerSignature.projectKey.count, 32)
        XCTAssertNoThrow(try Curve25519.Signing.PublicKey(rawRepresentation: InstallerSignature.projectKey))
    }

    func testTheSignedVersionMustBeThereNewerAndTheOfferedOne() async throws {
        let s = try setup(); defer { try? fm.removeItem(at: s.root) }
        let line = "\(s.zipHash)  Anathema-macos-9.9.9.zip\n"
        let launched = Counter()
        func run(_ sums: String, app: String? = "1.0.0") async throws -> UpdateOutcome {
            try Data(sums.utf8).write(to: s.sums)
            try Data((try testKey.signature(for: Data(sums.utf8)).base64EncodedString() + "\n").utf8)
                .write(to: s.sums.appendingPathExtension("sig"))
            var inst = installer(s, codesign: okSign, launched: launched)
            inst.appVersion = app
            return await inst.install(s.update, appURL: s.appURL, pid: 1)
        }
        func refused(_ sums: String, app: String? = "1.0.0") async throws {
            let out = try await run(sums, app: app)
            XCTAssertEqual(out, .unsigned(s.update.page), "\(sums.debugDescription) on \(app ?? "nil")")
            XCTAssertEqual(launched.count, 0)
            XCTAssertEqual(try fm.contentsOfDirectory(atPath: s.appURL.deletingLastPathComponent().path), ["Anathema.app"])
        }
        // no version line, or not on line 1
        try await refused(line)
        try await refused(line + "version: 9.9.9\n")
        for bad in ["version: 9.9.9-test\n", "version: 9.9\n", "version: v9.9.9\n", "version:9.9.9\n", "Version: 9.9.9\n",
                    "version:  9.9.9\n", "version: 9.9.9 \n", "version: 9.9.9\r\n", "version: \n"] {
            try await refused(bad + line)
        }
        try await refused("version: 9.9.9")
        // not newer than the running app
        let good = "version: 9.9.9\n" + line
        try await refused(good, app: "9.9.9")
        try await refused(good, app: "10.0.0")
        try await refused(good, app: nil)
        // newer, but not the release that was offered
        try await refused("version: 9.9.8\n" + line)
        try await refused("version: 10.0.0\n" + line)
        // the version line is not a checksum line
        XCTAssertEqual(UpdateLogic.parseSums(good), UpdateLogic.parseSums(line))
        XCTAssertEqual(UpdateLogic.sumsVersion(Data(good.utf8)), SemVer(9, 9, 9))
        let out = try await run(good)
        XCTAssertEqual(out, .relaunching)
        XCTAssertEqual(launched.count, 1)
    }

    /// What tools/release/sign-sums.sh writes (`openssl pkeyutl -sign -rawin`, one line of base64 and a newline),
    /// made with a throwaway key.
    func testTheReleaseScriptsSignatureIsAcceptedWithItsTrailingNewline() throws {
        let key = try XCTUnwrap(Data(base64Encoded: "mO61iSUtkgTMwbqDB+ptdMAoz72hfr7YJH1x6PT/+JA="))
        let sums = Data("2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881  Anathema-macos-9.9.9.zip\n".utf8)
        let sig = "F8tA46VGx3QUCpaVBbTjKvvFyDz5L1XvxksJg0LuMdql0kt+blqJggeHmrT2Ls89JgvNahEvs8mI6GUiFuERDg=="
        XCTAssertTrue(InstallerSignature.isValid(sums: sums, signatureText: sig + "\n", key: key))
        XCTAssertTrue(InstallerSignature.isValid(sums: sums, signatureText: sig, key: key))
        XCTAssertFalse(InstallerSignature.isValid(sums: sums + Data([10]), signatureText: sig + "\n", key: key))
    }

    func testHashingAndTeamParsing() throws {
        let f = temp("hash").appendingPathComponent("x"); defer { try? fm.removeItem(at: f.deletingLastPathComponent()) }
        try Data("abc".utf8).write(to: f)
        XCTAssertEqual(try UpdateInstaller.sha256Hex(of: f), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        XCTAssertEqual(UpdateInstaller.teamID(in: "Identifier=x\nTeamIdentifier=ABCDE12345\n"), "ABCDE12345")
        XCTAssertNil(UpdateInstaller.teamID(in: "TeamIdentifier=not set\n"))
        XCTAssertNil(UpdateInstaller.teamID(in: "nothing"))
    }
}
