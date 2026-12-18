import CryptoKit
import Foundation
import Security

/// Checks that need no command line tools: CryptoKit for hashes, Security.framework for signatures.
public enum FileHash {
    /// sha256 of a file, read in 1 MB pieces.
    public static func sha256Hex(of file: URL) throws -> String {
        let h = try FileHandle(forReadingFrom: file)
        defer { try? h.close() }
        var hasher = SHA256()
        while let chunk = try h.read(upToCount: 1 << 20), !chunk.isEmpty { hasher.update(data: chunk) }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }

    public static func sha256Hex(of data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }
}

public enum CodeSignature {
    static func staticCode(_ url: URL) -> SecStaticCode? {
        var code: SecStaticCode?
        guard SecStaticCodeCreateWithPath(url as CFURL, [], &code) == errSecSuccess else { return nil }
        return code
    }

    /// The same bar as `codesign --verify --deep --strict`: every nested part is checked and nothing may be altered.
    public static func isValid(_ url: URL) -> Bool {
        guard let code = staticCode(url) else { return false }
        let flags = SecCSFlags(rawValue: kSecCSCheckAllArchitectures | kSecCSStrictValidate | kSecCSCheckNestedCode)
        return SecStaticCodeCheckValidity(code, flags, nil) == errSecSuccess
    }

    /// The Team ID the code is signed with. Nil for ad hoc and unsigned code, and for Apple's own.
    public static func teamID(_ url: URL) -> String? {
        guard let code = staticCode(url) else { return nil }
        var info: CFDictionary?
        guard SecCodeCopySigningInformation(code, SecCSFlags(rawValue: kSecCSSigningInformation), &info) == errSecSuccess,
              let dict = info as? [String: Any] else { return nil }
        return dict[kSecCodeInfoTeamIdentifier as String] as? String
    }

    public enum Verdict: Equatable, Sendable { case ok, invalid, wrongTeam }

    /// A new app passes when its signature is valid and, if the running app has a Team ID, carries the same one.
    public static func check(newApp: URL, runningApp: URL) -> Verdict {
        guard isValid(newApp) else { return .invalid }
        if let running = teamID(runningApp), teamID(newApp) != running { return .wrongTeam }
        return .ok
    }
}
