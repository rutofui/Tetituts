// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "MacProbe",
    platforms: [.macOS(.v12)],
    targets: [.executableTarget(name: "MacProbe")]
)
