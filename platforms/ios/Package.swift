// swift-tools-version:5.9
import PackageDescription

// The engine itself comes from ./build-native.sh, which has to run before this package is built.
let package = Package(
    name: "TinyBrowser",
    platforms: [.iOS(.v15)],
    products: [.library(name: "TinyBrowser", targets: ["TinyBrowser"])],
    targets: [
        .binaryTarget(name: "TinyBrowserCore", path: "build/TinyBrowserCore.xcframework"),
        .target(name: "TinyBrowser", dependencies: ["TinyBrowserCore"]),
        .testTarget(name: "TinyBrowserTests", dependencies: ["TinyBrowser"]),
    ]
)
