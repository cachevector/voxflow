// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "VoxFlowAppleSpeech",
    platforms: [.macOS(.v26)],
    products: [.library(name: "VoxFlowAppleSpeech", type: .static, targets: ["VoxFlowAppleSpeech"])],
    targets: [.target(name: "VoxFlowAppleSpeech")],
    swiftLanguageModes: [.v5]
)
