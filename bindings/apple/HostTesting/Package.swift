// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "EvenRealitiesHostTesting",
    platforms: [.macOS(.v13)],
    products: [.library(name: "EvenRealitiesHostTesting", targets: ["EvenRealitiesHostTesting"])],
    dependencies: [.package(path: "..")],
    targets: [
        .binaryTarget(name: "EvenTestingFFI", path: "Generated/EvenTestingFFI.xcframework"),
        .target(name: "EvenTesting", dependencies: ["EvenTestingFFI"], path: "Generated/EvenTesting"),
        .target(name: "EvenRealitiesHostTesting", dependencies: ["EvenTesting", .product(name: "EvenRealitiesTesting", package: "apple")]),
        .testTarget(name: "EvenRealitiesHostTestingTests", dependencies: ["EvenRealitiesHostTesting", .product(name: "EvenRealities", package: "apple")]),
    ]
)
