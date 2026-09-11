fn main() {
    println!("cargo:rerun-if-changed=swift/Sources/VoxFlowAppleSpeech/Bridge.swift");
    println!("cargo:rerun-if-changed=swift/Package.swift");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        swift_rs::SwiftLinker::new("26.0")
            .with_package("VoxFlowAppleSpeech", "swift")
            .link();
        println!("cargo:rustc-link-lib=framework=Speech");
        println!("cargo:rustc-link-lib=framework=AVFoundation");
    }
}
