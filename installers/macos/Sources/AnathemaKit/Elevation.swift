import Foundation

/// How the app writes: the helper runs as the person, and macOS's `authopen` asks for the password and hands it the open
/// drive. Not through a root shell: macOS refuses that one access to a removable drive, whatever its rights.
public enum Elevation {
    /// The arguments of `anathema-flash write`. `macOS` is the copy to put on the drive too.
    public static func writeArguments(image: String, sha256: String, drive: Drive, macOS: String? = nil) -> [String] {
        ["write", "--json", "--authopen", "--image", image, "--sha256", sha256, "--disk", drive.id, "--model", drive.model,
         "--size", String(drive.size), "--identity", drive.identity, "--confirm", drive.confirm]
            + (macOS.map { ["--macos", $0] } ?? [])
    }
}
