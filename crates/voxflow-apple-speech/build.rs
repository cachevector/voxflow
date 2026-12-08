fn main() {
    println!("cargo:rerun-if-changed=swift/Sources");
    println!("cargo:rerun-if-changed=swift/Package.swift");
    println!("cargo:rerun-if-changed=swift-whisperkit/Package.swift");
    println!("cargo:rerun-if-changed=swift-whisperkit/Sources");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let linker = swift_rs::SwiftLinker::new("26.0").with_package("VoxFlowAppleSpeech", "swift");
        let linker = if std::env::var_os("CARGO_FEATURE_WHISPERKIT").is_some() {
            linker.with_package("VoxFlowWhisperKit", "swift-whisperkit")
        } else {
            linker
        };
        linker.link();
        println!("cargo:rustc-link-lib=framework=Speech");
        println!("cargo:rustc-link-lib=framework=AVFoundation");
    }
}
