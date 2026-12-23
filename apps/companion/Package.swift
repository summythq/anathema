// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "AnathemaCompanion",
    platforms: [.macOS(.v15)],
    products: [
        .executable(name: "AnathemaCompanion", targets: ["AnathemaCompanion"]),
    ],
    dependencies: [
        .package(path: "../../installers/macos"),
    ],
    targets: [
        .executableTarget(
            name: "AnathemaCompanion",
            dependencies: [
                .product(name: "AnathemaKit", package: "macos"),
                .product(name: "AnathemaUI", package: "macos"),
            ],
            resources: [.process("Resources")]
        ),
        .testTarget(
            name: "AnathemaCompanionTests",
            dependencies: ["AnathemaCompanion"]
        ),
    ],
    swiftLanguageModes: [.v6]
)
