// swift-tools-version: 6.2
import PackageDescription
let package = Package(
    name: "VoxFlowWhisperKit",
    platforms: [.macOS(.v26)],
    products: [.library(name: "VoxFlowWhisperKit", type: .static, targets: ["VoxFlowWhisperKit"])],
    dependencies: [.package(url: "https://github.com/argmaxinc/argmax-oss-swift.git", exact: "1.1.0")],
    targets: [.target(name: "VoxFlowWhisperKit", dependencies: [.product(name: "WhisperKit", package: "argmax-oss-swift")])],
    swiftLanguageModes: [.v5]
)
