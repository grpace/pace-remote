use std::{
    env,
    path::{Path, PathBuf},
};

fn main() {
    println!("cargo:rerun-if-changed=shim/decode.c");
    println!("cargo:rerun-if-changed=shim/present_vk.c");
    println!("cargo:rerun-if-changed=shim/yuv444_spv.h");
    println!("cargo:rerun-if-changed=shim/scale_spv.h");
    println!("cargo:rerun-if-changed=shim/scale_gl.c");
    println!("cargo:rerun-if-changed=shim/present_d3d11.c");
    println!("cargo:rerun-if-changed=shim/scale_d3d11.c");
    println!("cargo:rerun-if-changed=shim/present_mtl.m");
    println!("cargo:rerun-if-changed=shim/decode_vt.c");
    println!("cargo:rerun-if-changed=shim/metered_mac.m");
    println!("cargo:rerun-if-changed=shim/front_mac.m");
    println!("cargo:rerun-if-changed=shim/drag_mac.m");
    println!("cargo:rerun-if-changed=../../.deps");

    let mut build = cc::Build::new();
    build
        .file("shim/decode.c")
        .file("shim/present_vk.c")
        .file("shim/scale_gl.c")
        .warnings(true);

    // Build scripts run on the build machine, so the target is read from
    // the environment, not from cfg!.
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        embed_icon();
    }
    let deps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.deps");
    // Where FFmpeg's headers are, for every shim that reads a frame.
    let mut ffmpeg_headers: Vec<PathBuf> = Vec::new();

    let mut link_search: Vec<PathBuf> = Vec::new();
    let mut link_libs: Vec<&str> = Vec::new();
    let mut use_pkg_config = false;

    if target_os == "windows" {
        // Prebuilt SDL3 and FFmpeg from scripts/fetch-windows-deps.sh.
        let ffmpeg = deps.join("windows/ffmpeg");
        let sdl = deps.join("windows/sdl3/lib/x64");
        if !ffmpeg.join("include/libavcodec/avcodec.h").exists() || !sdl.join("SDL3.lib").exists() {
            panic!("Windows libraries not found. Run scripts/fetch-windows-deps.sh first");
        }
        ffmpeg_headers.push(ffmpeg.join("include"));
        link_search.push(ffmpeg.join("lib"));
        link_search.push(sdl);
        link_libs.extend(["avcodec", "avutil"]);
        // Decoded pictures stay on the GPU through the renderer's own
        // Direct3D 11 device.
        build.file("shim/present_d3d11.c");
        build.file("shim/scale_d3d11.c");
    } else if deps
        .join("usr/include/ffmpeg/libavcodec/avcodec.h")
        .exists()
    {
        // Headers unpacked by scripts/fetch-dev-deps.sh win over the
        // system's.
        ffmpeg_headers.push(deps.join("usr/include/ffmpeg"));
        link_search.push(deps.join("usr/lib64"));
        link_libs.extend(["avcodec", "avutil"]);
    } else {
        use_pkg_config = true;
        for name in ["libavcodec", "libavutil"] {
            let lib = pkg_config::Config::new()
                .cargo_metadata(false)
                .probe(name)
                .unwrap_or_else(|e| {
                    panic!(
                        "FFmpeg development files not found ({e}). Install ffmpeg-devel, \
                         or run scripts/fetch-dev-deps.sh"
                    )
                });
            ffmpeg_headers.extend(lib.include_paths);
        }
    }
    build.includes(&ffmpeg_headers);
    // Presenting from the GPU with Vulkan needs its headers at build time
    // (the loader is found at run time, through FFmpeg). Linux only;
    // without them the viewer copies pictures through system memory.
    if target_os == "linux" {
        let header = "vulkan/vulkan.h";
        // A build for another processor against a system's own root
        // folder (scripts/package.sh --arch, on Fedora) finds them there,
        // never among this machine's headers.
        println!("cargo:rerun-if-env-changed=PKG_CONFIG_SYSROOT_DIR");
        let system = env::var_os("PKG_CONFIG_SYSROOT_DIR").map_or_else(
            || PathBuf::from("/usr/include"),
            |root| PathBuf::from(root).join("usr/include"),
        );
        let found = [deps.join("usr/include"), system]
            .into_iter()
            .find(|dir| dir.join(header).exists());
        match found {
            Some(dir) => {
                build.include(dir).define("PACE_HAVE_VULKAN", None);
            }
            None => println!(
                "cargo:warning=Vulkan headers not found (vulkan-headers): \
                 the viewer will copy decoded pictures through system memory"
            ),
        }
    }
    build.compile("pace_decode");

    // Emit FFmpeg link flags after libpace_decode.a so linkers using
    // --as-needed resolve symbols from pace_decode against libavcodec/libavutil.
    for dir in &link_search {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    for lib in &link_libs {
        println!("cargo:rustc-link-lib={lib}");
    }
    if use_pkg_config {
        for name in ["libavcodec", "libavutil"] {
            pkg_config::probe_library(name).unwrap_or_else(|e| {
                panic!(
                    "FFmpeg development files not found ({e}). Install ffmpeg-devel, \
                     or run scripts/fetch-dev-deps.sh"
                )
            });
        }
    }

    if target_os == "macos" {
        // Presenting from the GPU with Metal, and asking the system about
        // the network path, need Objective-C; VideoToolbox's own session
        // is plain C.
        cc::Build::new()
            .file("shim/present_mtl.m")
            .file("shim/decode_vt.c")
            .file("shim/metered_mac.m")
            .file("shim/front_mac.m")
            .file("shim/drag_mac.m")
            .includes(&ffmpeg_headers)
            .flag("-fobjc-arc")
            .warnings(true)
            .compile("pace_present_mtl");
        for framework in [
            "AppKit",
            "CoreMedia",
            "CoreVideo",
            "Foundation",
            "IOSurface",
            "UniformTypeIdentifiers",
            "Metal",
            "Network",
            "QuartzCore",
            "VideoToolbox",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}

/// Embeds the kit's program icon in `pace-viewer.exe`, so Explorer, the title
/// bar and the taskbar show it. Only the program: the library goes into the
/// app, which embeds its own.
fn embed_icon() {
    let ico = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand/icon/pace-remote.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    let ico = ico.canonicalize().expect("the kit's icon is in brand/icon");
    let out = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let rc = out.join("pace-viewer.rc");
    // A resource script names the icon file; forward slashes work for both
    // rc.exe and llvm-rc.
    std::fs::write(
        &rc,
        format!(
            "1 ICON \"{}\"\n",
            ico.display().to_string().replace('\\', "/")
        ),
    )
    .expect("OUT_DIR is writable");
    embed_resource::compile_for(&rc, ["pace-viewer"], embed_resource::NONE)
        .manifest_optional()
        .expect("the program icon could not be embedded");
}
