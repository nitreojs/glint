fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let source = "src/macos";
    for file in ["native.h", "shell.m", "capture.m"] {
        println!("cargo:rerun-if-changed={source}/{file}");
    }
    cc::Build::new()
        .files(["src/macos/shell.m", "src/macos/capture.m"])
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .flag("-mmacosx-version-min=15.2")
        .compile("glint_macos");
    for framework in ["AppKit", "Carbon", "CoreGraphics", "CoreMedia", "ScreenCaptureKit", "AVFoundation", "ImageIO", "UniformTypeIdentifiers"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
