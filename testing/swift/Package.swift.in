// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "EvenRealities",
    platforms: [.iOS(.v16), .macOS(.v13)],
    products: [
        .library(name: "EvenRealities", targets: ["EvenRealities"]),
        .library(name: "EvenRealitiesTesting", targets: ["EvenRealitiesTesting"]),
    ],
    targets: [
        .binaryTarget(name: "EvenRealitiesCoreFFI", path: "Generated/EvenRealitiesCoreFFI.xcframework"),
        .target(name: "EvenRealitiesCore", dependencies: ["EvenRealitiesCoreFFI"], path: "Generated/EvenRealitiesCore"),
        .target(name: "EvenRealities", dependencies: ["EvenRealitiesCore"]),
        .target(name: "EvenRealitiesTesting"),
        .testTarget(name: "EvenRealitiesTests", dependencies: ["EvenRealities", "EvenRealitiesTesting"]),
    ]
)
