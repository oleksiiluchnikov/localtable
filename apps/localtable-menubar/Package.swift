// swift-tools-version: 6.0

import PackageDescription

let package = Package(
    name: "LocaltableMenuBar",
    platforms: [
        .macOS(.v13),
    ],
    products: [
        .executable(
            name: "LocaltableMenuBar",
            targets: ["LocaltableMenuBar"]
        ),
    ],
    targets: [
        .executableTarget(
            name: "LocaltableMenuBar",
            path: "Sources/LocaltableMenuBar"
        ),
    ]
)
