// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "Anathema",
    platforms: [.macOS(.v13)],
    products: [
        .executable(name: "Anathema", targets: ["Anathema"]),
    ],
    targets: [
        .target(
            name: "AnathemaKit",
            resources: [.copy("Resources/compat.json"), .copy("Resources/limits.json")]
        ),
        .executableTarget(
            name: "Anathema",
            dependencies: ["AnathemaKit"],
            resources: [.copy("Resources/Fonts")]
        ),
        .testTarget(
            name: "AnathemaKitTests",
            dependencies: ["AnathemaKit"]
        ),
        .testTarget(
            name: "AnathemaAppTests",
            dependencies: ["Anathema"]
        ),
    ],
    swiftLanguageModes: [.v5]
)
