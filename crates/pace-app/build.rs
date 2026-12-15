//! On Windows, embeds the kit's program icon (`brand/icon/pace-remote.ico`)
//! in `pace-remote.exe`, so Explorer and the taskbar show it.

use std::path::PathBuf;

fn main() {
    let ico = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../brand/icon/pace-remote.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = ico.canonicalize().expect("the kit's icon is in brand/icon");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let rc = out.join("pace-remote.rc");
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
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .expect("the program icon could not be embedded");
}
