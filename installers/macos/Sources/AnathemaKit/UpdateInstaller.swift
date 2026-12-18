import CryptoKit
import Foundation

public enum UpdateOutcome: Equatable, Sendable {
    /// The swap script is running and waiting for this app to quit.
    case relaunching
    /// The update could not be done here: open this page instead.
    case openPage(URL, reason: String)
    /// The release has no good signature, or its signed version is missing, not newer than this app or not the one
    /// offered. Nothing was installed; the page is offered, not opened.
    case unsigned(URL)
}

/// The swap, as a script that outlives the app. Nothing is put into the text: every path arrives as an argument,
/// so spaces, quotes and `$` in paths cannot change what it runs.
///   update.sh PID NEWAPP TARGETAPP BACKUPAPP RELEASEPAGE
/// The old app stays at BACKUPAPP until the new one is seen running, then goes to the Trash. Any failure puts the
/// old app back and opens the release page.
public enum UpdateScript {
    public static let text = #"""
    #!/bin/sh
    pid="$1"; new="$2"; target="$3"; backup="$4"; page="$5"
    rm -f "$0"
    open_cmd="${ANATHEMA_OPEN:-/usr/bin/open}"
    stage="$(dirname "$new")"

    fallback() { "$open_cmd" "$page"; exit 1; }

    is_running() {
      if [ -n "$ANATHEMA_RUNNING" ]; then "$ANATHEMA_RUNNING" "$target"; return $?; fi
      pat="$(printf '%s' "$target/Contents/MacOS/" | sed 's/[][\.*^$+?(){}|\\]/\\&/g')"
      pgrep -f -- "$pat" > /dev/null 2>&1
    }

    # Wait for the app to quit (up to a minute). If it never does, change nothing.
    i=0
    while kill -0 "$pid" 2> /dev/null; do
      sleep 0.2; i=$((i + 1))
      if [ "$i" -gt 300 ]; then rm -rf "$stage"; exit 0; fi
    done

    rm -rf "$backup"
    if ! mv "$target" "$backup"; then rm -rf "$stage"; fallback; fi
    if ! mv "$new" "$target"; then mv "$backup" "$target"; rm -rf "$stage"; fallback; fi
    rm -rf "$stage"

    "$open_cmd" -n "$target"
    i=0
    while [ "$i" -le "${ANATHEMA_LAUNCH_WAIT:-100}" ]; do
      if is_running; then
        mkdir -p "$HOME/.Trash"
        mv "$backup" "$HOME/.Trash/$(basename "$backup")" 2> /dev/null
        exit 0
      fi
      sleep 0.2; i=$((i + 1))
    done

    # The new app never started: put the old one back.
    rm -rf "$target"
    mv "$backup" "$target"
    "$open_cmd" -n "$target"
    fallback
    """#
}

/// Download, check, stage, then hand over to the swap script. Everything that can go wrong ends in `.openPage`.
public struct UpdateInstaller: Sendable {
    public var download: @Sendable (URL, URL) async throws -> Void
    public var run: @Sendable (String, [String]) -> (status: Int32, output: String)
    public var launchScript: @Sendable (URL, [String]) throws -> Void
    public var tempRoot: URL
    /// The raw Ed25519 public key SHA256SUMS must be signed with.
    public var key: Data
    /// The running app's version: an update must be newer. Unknown refuses every update.
    public var appVersion: String?

    public init(download: @escaping @Sendable (URL, URL) async throws -> Void = UpdateInstaller.networkDownload,
                run: @escaping @Sendable (String, [String]) -> (status: Int32, output: String) = UpdateInstaller.runProcess,
                launchScript: @escaping @Sendable (URL, [String]) throws -> Void = UpdateInstaller.launchDetached,
                tempRoot: URL = FileManager.default.temporaryDirectory,
                key: Data = InstallerSignature.projectKey,
                appVersion: String? = AppVersion.current) {
        self.appVersion = appVersion
        self.download = download; self.run = run; self.launchScript = launchScript; self.tempRoot = tempRoot; self.key = key
    }

    public static let networkDownload: @Sendable (URL, URL) async throws -> Void = { url, dest in
        var request = URLRequest(url: url)
        request.timeoutInterval = 30
        let (tmp, response) = try await URLSession.shared.download(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200 else { throw URLError(.badServerResponse) }
        try? FileManager.default.removeItem(at: dest)
        try FileManager.default.moveItem(at: tmp, to: dest)
    }

    public static let runProcess: @Sendable (String, [String]) -> (status: Int32, output: String) = { exe, args in
        let p = Process()
        p.executableURL = URL(fileURLWithPath: exe)
        p.arguments = args
        let pipe = Pipe()
        p.standardOutput = pipe; p.standardError = pipe
        do { try p.run() } catch { return (-1, "\(error)") }
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        return (p.terminationStatus, String(decoding: data, as: UTF8.self))
    }

    /// The command that starts the script detached. The script's path and arguments are positional parameters
    /// of the outer shell, never part of its text.
    public static func detachedCommand(script: URL, args: [String]) -> (exe: String, args: [String]) {
        ("/bin/sh", ["-c", "nohup /bin/sh \"$0\" \"$@\" > /dev/null 2>&1 &", script.path] + args)
    }

    public static let launchDetached: @Sendable (URL, [String]) throws -> Void = { script, args in
        let c = detachedCommand(script: script, args: args)
        let p = Process()
        p.executableURL = URL(fileURLWithPath: c.exe)
        p.arguments = c.args
        p.standardInput = FileHandle.nullDevice; p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice
        try p.run()
        p.waitUntilExit()
        guard p.terminationStatus == 0 else { throw URLError(.cannotCreateFile) }
    }

    public static func sha256Hex(of file: URL) throws -> String {
        let h = try FileHandle(forReadingFrom: file)
        defer { try? h.close() }
        var hasher = SHA256()
        while let chunk = try h.read(upToCount: 1 << 20), !chunk.isEmpty { hasher.update(data: chunk) }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }

    public static func teamID(in codesignOutput: String) -> String? {
        for line in codesignOutput.split(whereSeparator: \.isNewline) where line.hasPrefix("TeamIdentifier=") {
            let v = line.dropFirst("TeamIdentifier=".count).trimmingCharacters(in: .whitespaces)
            return v.isEmpty || v == "not set" ? nil : v
        }
        return nil
    }

    /// Why this app cannot replace itself, or nil when it can.
    public static func cannotReplace(appURL: URL) -> String? {
        if appURL.pathExtension != "app" { return "not running from an app" }
        if appURL.path.contains("/AppTranslocation/") { return "the app is translocated" }
        if appURL.path.hasPrefix("/Volumes/"), !FileManager.default.isWritableFile(atPath: appURL.deletingLastPathComponent().path) {
            return "the folder is read-only"
        }
        guard FileManager.default.isWritableFile(atPath: appURL.deletingLastPathComponent().path) else { return "the folder is not writable" }
        return nil
    }

    public func install(_ update: AvailableUpdate, appURL: URL, pid: Int32) async -> UpdateOutcome {
        func page(_ why: String) -> UpdateOutcome { .openPage(update.page, reason: why) }
        guard let assetURL = update.assetURL, let sumsURL = update.sumsURL else { return page("the release has no file for this Mac") }
        if let why = Self.cannotReplace(appURL: appURL) { return page(why) }
        guard let sigURL = update.sigURL else { return .unsigned(update.page) }

        let work = tempRoot.appendingPathComponent("anathema-update-\(UUID().uuidString)")
        let parent = appURL.deletingLastPathComponent()
        let stage = parent.appendingPathComponent(".Anathema-update-\(UUID().uuidString)")
        var keepStage = false
        defer {
            try? FileManager.default.removeItem(at: work)
            if !keepStage { try? FileManager.default.removeItem(at: stage) }
        }
        do {
            try FileManager.default.createDirectory(at: work, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
            let zip = work.appendingPathComponent(update.assetName)
            let sumsFile = work.appendingPathComponent("SHA256SUMS")
            let sigFile = work.appendingPathComponent(UpdateLogic.sigName)
            try await download(sumsURL, sumsFile)
            try await download(sigURL, sigFile)
            let sumsData = try Data(contentsOf: sumsFile)
            let signature = String(decoding: try Data(contentsOf: sigFile), as: UTF8.self)
            guard InstallerSignature.isValid(sums: sumsData, signatureText: signature, key: key) else { return .unsigned(update.page) }
            // An older release has a good signature too: the signed version says which one this is.
            guard let version = UpdateLogic.sumsVersion(sumsData), let own = appVersion.flatMap({ SemVer($0) }),
                  version > own, version == SemVer(update.version) else { return .unsigned(update.page) }
            try await download(assetURL, zip)

            let sums = UpdateLogic.parseSums(String(decoding: sumsData, as: UTF8.self))
            do { try UpdateLogic.verify(hash: try Self.sha256Hex(of: zip), asset: update.assetName, sums: sums) } catch {
                return page("the download did not match its checksum")
            }

            try FileManager.default.createDirectory(at: stage, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
            guard run("/usr/bin/ditto", ["-x", "-k", zip.path, stage.path]).status == 0 else { return page("the download could not be unpacked") }
            let newApp = stage.appendingPathComponent("Anathema.app")
            guard FileManager.default.fileExists(atPath: newApp.path) else { return page("the download had no app in it") }

            guard run("/usr/bin/codesign", ["--verify", "--deep", "--strict", newApp.path]).status == 0 else {
                return page("the new app's signature is not valid")
            }
            let running = Self.teamID(in: run("/usr/bin/codesign", ["-dv", "--verbose=4", appURL.path]).output)
            if let running, Self.teamID(in: run("/usr/bin/codesign", ["-dv", "--verbose=4", newApp.path]).output) != running {
                return page("the new app is signed by someone else")
            }

            let script = work.appendingPathComponent("update.sh")
            try Data(UpdateScript.text.utf8).write(to: script)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)
            // The script outlives this call, so it gets its own copy outside the folder that is cleaned up here.
            let keep = tempRoot.appendingPathComponent("anathema-update-script-\(UUID().uuidString).sh")
            try FileManager.default.copyItem(at: script, to: keep)
            let backup = parent.appendingPathComponent(".Anathema-old-\(UUID().uuidString).app")
            keepStage = true
            do {
                try launchScript(keep, [String(pid), newApp.path, appURL.path, backup.path, update.page.absoluteString])
            } catch {
                keepStage = false
                return page("the update could not be started")
            }
            return .relaunching
        } catch {
            return page("the download failed")
        }
    }
}
