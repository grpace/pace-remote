fn main() {
    println!("cargo:rerun-if-changed=shim/nvenc.c");
    println!("cargo:rerun-if-changed=shim/openh264.c");
    println!("cargo:rerun-if-changed=shim/pipewire.c");
    println!("cargo:rerun-if-changed=shim/kms_egl.c");
    println!("cargo:rerun-if-changed=shim/macos.m");
    println!("cargo:rerun-if-changed=shim/macos_sign.m");
    println!("cargo:rerun-if-changed=shim/macos_microphone.c");
    println!("cargo:rerun-if-changed=shim/microphone_driver.c");
    println!("cargo:rerun-if-changed=shim/microphone_driver_check.c");
    println!("cargo:rerun-if-changed=shim/vaapi.c");
    println!("cargo:rerun-if-changed=shim/amf.c");
    println!("cargo:rerun-if-changed=../../third_party/nv-codec-headers/nvEncodeAPI.h");
    println!("cargo:rerun-if-changed=../../third_party/openh264");
    println!("cargo:rerun-if-changed=../../third_party/libva");
    println!("cargo:rerun-if-changed=../../third_party/amf");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    // The software encoder's shim is portable C and builds everywhere; it
    // opens OpenH264 at run time.
    cc::Build::new()
        .file("shim/openh264.c")
        .include("../../third_party/openh264")
        .warnings(true)
        .compile("pace_openh264");

    if os == "linux" {
        cc::Build::new()
            .file("shim/nvenc.c")
            .include("../../third_party/nv-codec-headers")
            .warnings(true)
            .compile("pace_nvenc");

        // AMD and Intel GPUs encode through VA-API. Only libva's headers
        // are compiled in; the library is opened at run time.
        cc::Build::new()
            .file("shim/vaapi.c")
            .include("../../third_party/libva")
            .warnings(true)
            .compile("pace_vaapi");

        // Wayland capture reads PipeWire. Only its headers are needed here:
        // the library is opened at run time.
        let mut pipewire = cc::Build::new();
        pipewire.file("shim/pipewire.c").warnings(true);
        for dir in pkg_config_includes("libpipewire-0.3") {
            pipewire.include(dir);
        }
        pipewire.compile("pace_pipewire");

        // The system service reads a GPU's framebuffer through its
        // driver. No header of EGL's is needed: the shim declares the few
        // names it uses and opens the libraries at run time.
        cc::Build::new()
            .file("shim/kms_egl.c")
            .warnings(true)
            .compile("pace_kms_egl");
    }
    if os == "windows" {
        // NVIDIA and AMD GPUs encode through their makers' own interfaces,
        // on a Direct3D 11 device. Their libraries come with the graphics
        // driver and are opened at run time.
        cc::Build::new()
            .file("shim/nvenc.c")
            .include("../../third_party/nv-codec-headers")
            .warnings(true)
            .compile("pace_nvenc");
        cc::Build::new()
            .file("shim/amf.c")
            .include("../../third_party/amf")
            .warnings(true)
            .compile("pace_amf");
    }
    if os == "macos" {
        // ScreenCaptureKit, VideoToolbox and AppKit need Objective-C.
        cc::Build::new()
            .file("shim/macos.m")
            .file("shim/macos_sign.m")
            .flag("-fobjc-arc")
            .warnings(true)
            .compile("pace_macos");
        // A viewer's microphone: the host's side of it (plain Core Audio),
        // and the check its test runs on the plug-in below.
        cc::Build::new()
            .file("shim/macos_microphone.c")
            .file("shim/microphone_driver_check.c")
            .warnings(true)
            .compile("pace_macos_microphone");
        microphone_driver();
        for framework in [
            "AppKit",
            "ApplicationServices",
            "CoreAudio",
            "CoreFoundation",
            "CoreGraphics",
            "CoreMedia",
            "CoreVideo",
            "Foundation",
            "IOKit",
            "ImageIO",
            "ScreenCaptureKit",
            "Security",
            "VideoToolbox",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
    if os == "linux" || os == "macos" {
        println!("cargo:rustc-link-lib=dl");
    }
}

/// Links Pace Remote Microphone's plug-in (shim/microphone_driver.c) as the
/// loadable program of an audio server plug-in's bundle, which the host
/// carries and `pace share microphone on` puts in place
/// (src/macos/microphone_driver.rs). It exports its factory and nothing
/// else.
fn microphone_driver() {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let driver = out.join("PaceRemoteMicrophone");
    let status = cc::Build::new()
        .warnings(true)
        .get_compiler()
        .to_command()
        .args(["-bundle", "-fvisibility=hidden", "-o"])
        .arg(&driver)
        .arg("shim/microphone_driver.c")
        .args(["-framework", "CoreAudio", "-framework", "CoreFoundation"])
        .status()
        .expect("the C compiler runs");
    assert!(
        status.success(),
        "Pace Remote Microphone's plug-in did not build (shim/microphone_driver.c)"
    );
    println!(
        "cargo:rustc-env=PACE_MICROPHONE_DRIVER={}",
        driver.display()
    );
}

/// The include directories pkg-config gives for `package`.
fn pkg_config_includes(package: &str) -> Vec<String> {
    let out = std::process::Command::new("pkg-config")
        .args(["--cflags-only-I", package])
        .output();
    match out {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .filter_map(|flag| flag.strip_prefix("-I").map(str::to_owned))
            .collect(),
        _ => panic!(
            "the PipeWire development headers were not found (pkg-config {package}): \
             install pipewire-devel (Fedora) or libpipewire-0.3-dev (Debian, Ubuntu)"
        ),
    }
}
