// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "SwiftTransportTests",
    platforms: [.macOS(.v13)],
    targets: [
        .systemLibrary(name: "CTransportProtocol"),
        .target(name: "EvenRealitiesCore", dependencies: ["CTransportProtocol"]),
        .target(name: "EvenRealities", dependencies: ["EvenRealitiesCore"]),
        .testTarget(name: "EvenRealitiesTests", dependencies: ["EvenRealities", "EvenRealitiesCore"]),
    ]
)
