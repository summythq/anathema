// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "Anathema",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "Anathema", targets: ["Anathema"]),
        .library(name: "AnathemaKit", targets: ["AnathemaKit"]),
        .library(name: "AnathemaUI", targets: ["AnathemaUI"]),
    ],
    targets: [
        .target(
            name: "AnathemaKit",
            resources: [.copy("Resources/compat.json"), .copy("Resources/limits.json")]
        ),
        .target(
            name: "AnathemaUI",
            dependencies: ["AnathemaKit"],
            resources: [.copy("Resources/Fonts"), .copy("Resources/Art")]
        ),
        .executableTarget(
            name: "Anathema",
            dependencies: ["AnathemaKit", "AnathemaUI"]
        ),
        .testTarget(
            name: "AnathemaKitTests",
            dependencies: ["AnathemaKit"]
        ),
        .testTarget(
            name: "AnathemaAppTests",
            dependencies: ["Anathema", "AnathemaUI"]
        ),
    ],
    swiftLanguageModes: [.v6]
)
