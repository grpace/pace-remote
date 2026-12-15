//! A WGSL compute shader to SPIR-V, written out as a C header:
//! `pace-shaders SHADER.wgsl NAME > NAME.h` declares `NAME`, the words.

use naga::{back::spv, valid};

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(path), Some(name)) = (args.next(), args.next()) else {
        eprintln!("usage: pace-shaders SHADER.wgsl NAME");
        std::process::exit(2);
    };
    let source = std::fs::read_to_string(&path).unwrap_or_else(|e| fail(&format!("{path}: {e}")));
    let module = naga::front::wgsl::parse_str(&source)
        .unwrap_or_else(|e| fail(&e.emit_to_string_with_path(&source, &path)));
    let info = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| fail(&e.emit_to_string_with_path(&source, &path)));
    let options = spv::Options {
        // Vulkan 1.0's SPIR-V: every driver takes it.
        lang_version: (1, 0),
        flags: spv::WriterFlags::empty(),
        ..Default::default()
    };
    let pipeline = spv::PipelineOptions {
        shader_stage: naga::ShaderStage::Compute,
        entry_point: "main".into(),
    };
    let words = spv::write_vec(&module, &info, &options, Some(&pipeline))
        .unwrap_or_else(|e| fail(&format!("{path}: {e}")));
    println!("// Generated from {path} by scripts/shaders.sh. Do not edit.");
    println!("static const uint32_t {name}[] = {{");
    for chunk in words.chunks(6) {
        let line: Vec<String> = chunk.iter().map(|w| format!("0x{w:08x}")).collect();
        println!("    {},", line.join(", "));
    }
    println!("}};");
}

fn fail(why: &str) -> ! {
    eprintln!("{why}");
    std::process::exit(1);
}
