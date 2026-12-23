// swift-tools-version:5.10
import PackageDescription

// built first with: cargo build --release -p rj-core
let core = "\(Context.packageDirectory)/../../target/release/librj_core.a"

let package = Package(
    name: "RJClipboard",
    platforms: [.macOS(.v14)],
    targets: [
        .systemLibrary(name: "CRJ"),
        .target(
            name: "RJKit",
            dependencies: ["CRJ"],
            linkerSettings: [.unsafeFlags([core]), .linkedLibrary("iconv")]
        ),
        .executableTarget(name: "RJClipboard", dependencies: ["RJKit"]),
        .testTarget(name: "RJKitTests", dependencies: ["RJKit"]),
    ]
)
