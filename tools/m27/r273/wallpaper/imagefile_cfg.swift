import Foundation
struct Cfg: Encodable {
    let type = "imageFile"
    let dateAdded: Date
    let originalURL: URL
    let originalURLBookmarkData: Data
    let copyURL: URL
    let cloneURL: URL
    let originatingBundleIdentifier = "com.apple.systempreferences"
    let originatingBundleName = "System Settings"
}
let u = URL(fileURLWithPath: "/System/Library/Desktop Pictures/Solid Colors/Electric Blue.png")
let bm = (try? u.bookmarkData(options: [], includingResourceValuesForKeys: nil, relativeTo: nil)) ?? Data()
let e = PropertyListEncoder(); e.outputFormat = .binary
let d = try e.encode(Cfg(dateAdded: Date(timeIntervalSince1970: 1796500000), originalURL: u, originalURLBookmarkData: bm, copyURL: u, cloneURL: u))
try d.write(to: URL(fileURLWithPath: CommandLine.arguments[1]))
print("bookmark", bm.count, "cfg", d.count)
