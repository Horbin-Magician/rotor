fn main() {
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/audio/capture.m");
        println!("cargo:rerun-if-changed=src/video/audio.m");
        cc::Build::new()
            .file("src/audio/capture.m")
            .file("src/video/audio.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .flag("-mmacosx-version-min=15.0")
            .compile("rotor_audio");
        for framework in ["AVFoundation", "CoreMedia", "ScreenCaptureKit"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
