//! The shaders (WGSL) to SPIR-V, checked by naga: a mistake in one fails the build, not a game.
use naga::{back::spv, front::wgsl, valid};

fn main() {
    println!("cargo:rerun-if-changed=shaders");
    println!("cargo:rerun-if-changed=build.rs");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let common = std::fs::read_to_string("shaders/common.wgsl").unwrap();
    for name in ["down", "flow", "smooth", "cut", "interp"] {
        let source = common.clone() + &std::fs::read_to_string(format!("shaders/{name}.wgsl")).unwrap();
        let module = wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&source)));
        let info = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all()).validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&source)));
        let options = spv::Options {
            // 1.0 runs on any Vulkan a game asked for.
            lang_version: (1, 0),
            flags: spv::WriterFlags::empty(),
            // Every index is clamped or tested in the shaders themselves.
            bounds_check_policies: naga::proc::BoundsCheckPolicies::default(),
            zero_initialize_workgroup_memory: spv::ZeroInitializeWorkgroupMemoryMode::None,
            force_loop_bounding: false,
            emit_int_div_checks: false,
            ..Default::default()
        };
        let pipeline = spv::PipelineOptions { shader_stage: naga::ShaderStage::Compute, entry_point: "main".into() };
        let words = spv::write_vec(&module, &info, &options, Some(&pipeline)).unwrap_or_else(|e| panic!("{name}: {e}"));
        std::fs::write(out.join(format!("{name}.spv")), words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
    }
}
