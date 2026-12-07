fn main() {
    let build = std::env::var("ULTRATONE_BUILD").unwrap_or_else(|_| "0".into());
    let build: u64 = build.parse().expect("numeric ULTRATONE_BUILD");
    println!("cargo:rerun-if-env-changed=ULTRATONE_BUILD");
    println!("cargo:rustc-env=ULTRATONE_BUILD={build}");
    let resource = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/ultratone.res");
    println!("cargo:rerun-if-changed=assets/ultratone.res");
    println!("cargo:rustc-link-arg={}", resource.display());
}
