fn main() {
    println!("cargo:rerun-if-changed=shim/macos_lamp.m");
    println!("cargo:rerun-if-changed=shim/macos_link.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("shim/macos_lamp.m")
            .file("shim/macos_link.m")
            .flag("-fobjc-arc")
            .compile("pace_sign_lamp");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=QuartzCore");
    }
}
