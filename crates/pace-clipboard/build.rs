//! On a Mac, the thin shim that holds a pasteboard promise (`src/mac.rs`).

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=shim/keeper.m");
        cc::Build::new()
            .file("shim/keeper.m")
            .flag("-fobjc-arc")
            .compile("pace_clip_keeper");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
}
