fn main() {
    let build = std::env::var("ULTRATONE_BUILD").unwrap_or_else(|_| "0".into());
    let build: u64 = build.parse().expect("numeric ULTRATONE_BUILD");
    println!("cargo:rerun-if-env-changed=ULTRATONE_BUILD");
    println!("cargo:rustc-env=ULTRATONE_BUILD={build}");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        let resource = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/ultratone.res");
        println!("cargo:rerun-if-changed=assets/ultratone.res");
        println!("cargo:rustc-link-arg={}", resource.display());
    } else if target_os == "macos" {
        for fw in [
            "AppKit",
            "AudioToolbox",
            "AVFoundation",
            "CoreAudio",
            "CoreFoundation",
            "CoreGraphics",
            "CoreMedia",
            "CoreText",
            "CoreVideo",
            "Foundation",
            "QuartzCore",
        ] {
            println!("cargo:rustc-link-lib=framework={fw}");
        }
        println!("cargo:rustc-link-lib=objc");
    }
}
