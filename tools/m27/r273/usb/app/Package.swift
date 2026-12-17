// swift-tools-version: 6.0
// M27Installer, the disk installer on the USB stick. build.sh turns it into M27Installer.app.
import PackageDescription

let package = Package(
    name: "M27Installer",
    platforms: [.macOS("26.0")],
    dependencies: [.package(path: "../../../../../installers/macos")],
    targets: [
        // gates, disk parsing and the other decisions: no UI, no process of its own, so tests can feed it anything
        .target(name: "M27InstallerKit"),
        .executableTarget(
            name: "M27Installer",
            dependencies: ["M27InstallerKit", .product(name: "AnathemaUI", package: "macos")]
        ),
        .testTarget(name: "M27InstallerKitTests", dependencies: ["M27InstallerKit"]),
    ],
    swiftLanguageModes: [.v6]
)
