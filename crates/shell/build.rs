fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let source = "src/macos";
    for file in ["native.h", "movie.h", "shell.m", "capture.m", "clip.m", "editor.m", "graphics.m", "movie.m", "http.m"] {
        println!("cargo:rerun-if-changed={source}/{file}");
    }
    cc::Build::new()
        .files(["src/macos/shell.m", "src/macos/capture.m", "src/macos/clip.m", "src/macos/editor.m", "src/macos/graphics.m", "src/macos/movie.m", "src/macos/http.m"])
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .flag("-mmacosx-version-min=15.2")
        .compile("glint_macos");
    for framework in ["AppKit", "ApplicationServices", "AudioToolbox", "Carbon", "CFNetwork", "CoreGraphics", "CoreImage", "CoreMedia", "CoreText", "CoreVideo", "ScreenCaptureKit", "ServiceManagement", "AVFoundation", "ImageIO", "MediaToolbox", "UniformTypeIdentifiers", "VideoToolbox"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
