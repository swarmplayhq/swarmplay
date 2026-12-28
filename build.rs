fn main() {
    slint_build::compile_with_config(
        "ui/app.slint",
        slint_build::CompilerConfiguration::new()
            .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles)
            // The translations (src/i18n.rs): one .po per language, shared with Rust's tr!. No
            // per-component context, so a text is translated once wherever it appears.
            .with_bundled_translations("i18n")
            .with_default_translation_context(slint_build::DefaultTranslationContext::None),
    )
    .expect("Slint UI failed to compile");

    // The PS4 RuTracker snapshot is bundled when it has been collected; until then the
    // launcher simply has no PS4 catalog (an empty file here).
    let source = std::path::Path::new("assets/rutracker/ps4-topics.json");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("ps4-topics.json");
    std::fs::write(&out, std::fs::read(source).unwrap_or_default()).expect("could not stage the PS4 catalog");
    println!("cargo:rerun-if-changed=assets/rutracker/ps4-topics.json");

    // The PKG extractor's write guard (src/pkgguard.c), embedded and preloaded at run time.
    // An LD_PRELOAD library is Linux's: elsewhere the file is empty and PS4 PKG installs are off
    // (src/pkgx.rs, docs/WINDOWS.md).
    let guard = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("pkgguard.so");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
        let status = std::process::Command::new(&cc)
            .args(["-shared", "-fPIC", "-O2", "-Wall", "-Wextra", "-Werror", "-o"])
            .arg(&guard)
            .arg("src/pkgguard.c")
            .args(["-ldl", "-lpthread"])
            .status()
            .unwrap_or_else(|e| panic!("could not run the C compiler ({cc}): {e}"));
        assert!(status.success(), "building src/pkgguard.c failed");
    } else {
        std::fs::write(&guard, b"").expect("could not stage the empty PKG guard");
    }
    println!("cargo:rerun-if-changed=src/pkgguard.c");
    frame_generation();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=i18n");

    // Rust's texts (tr!, src/i18n.rs) read each language as a .mo made here from the same .po
    // the window uses. (tr's own .po reader ignores in-memory content in rspolib 0.1.2.)
    for lang in ["pt_BR"] {
        use rspolib::SaveAsMOFile;
        let po = format!("i18n/{lang}/LC_MESSAGES/swarmplay.po");
        let mut file = rspolib::pofile(po.as_str()).unwrap_or_else(|e| panic!("{po}: {e}"));
        // "nplurals=2; plural=(n > 1);" → "nplurals=2;plural=(n > 1);": tr 0.1.11 doesn't trim the
        // parts, so " plural" wouldn't be found and every language would get English's plurals.
        if let Some(rule) = file.metadata.get_mut("Plural-Forms") {
            *rule = rule.split(';').map(str::trim).collect::<Vec<_>>().join(";");
        }
        let mo = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join(format!("{lang}.mo"));
        file.save_as_mofile(mo.to_str().unwrap());
    }

    // Windows: the exe gets SwarmPlay's icon (Explorer, the taskbar, shortcuts) and its version
    // (Properties → Details). Made where the build runs on Windows; a cross build goes without.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources();
    }
}

/// Frame generation's Vulkan layer (framegen/, docs/FRAMEGEN.md), embedded and loaded into games at
/// run time (src/framegen.rs). Its own package, built here in a folder of its own, always optimised.
/// Linux on x86-64 only: elsewhere the file is empty and the setting isn't there.
fn frame_generation() {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let so = out.join("swarmplay_framegen.so");
    for f in ["src", "shaders", "build.rs", "Cargo.toml", "Cargo.lock"] { println!("cargo:rerun-if-changed=framegen/{f}"); }
    let target = std::env::var("TARGET").unwrap();
    if !(target.starts_with("x86_64") && target.contains("linux")) {
        return std::fs::write(&so, b"").expect("could not stage the empty frame generation layer");
    }
    let dir = out.join("framegen");
    let status = std::process::Command::new(std::env::var("CARGO").unwrap())
        .args(["build", "--release", "--locked", "--lib", "--manifest-path", "framegen/Cargo.toml", "--target", &target, "--target-dir"])
        .arg(&dir)
        .status()
        .unwrap_or_else(|e| panic!("could not run cargo for framegen/: {e}"));
    assert!(status.success(), "building framegen/ failed");
    std::fs::copy(dir.join(&target).join("release/libswarmplay_framegen.so"), &so).expect("could not stage the frame generation layer");
}

#[cfg(windows)]
fn windows_resources() {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let icon = std::fs::canonicalize("assets/swarmplay.ico").expect("assets/swarmplay.ico");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let mut parts: Vec<u32> = version.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok()).take(3).collect();
    parts.resize(4, 0);
    let numbers = parts.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    // rc.exe reads `\\` as one backslash in a quoted path; canonicalize's `\\?\` it doesn't know.
    let icon = icon.to_string_lossy().trim_start_matches(r"\\?\").replace('\\', r"\\");
    let rc = format!(r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "SwarmPlay"
      VALUE "FileDescription", "SwarmPlay"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "swarmplay"
      VALUE "OriginalFilename", "swarmplay.exe"
      VALUE "ProductName", "SwarmPlay"
      VALUE "ProductVersion", "{version}"
      VALUE "LegalCopyright", "MIT License"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#);
    let path = out.join("swarmplay.rc");
    std::fs::write(&path, rc).unwrap();
    embed_resource::compile(&path, embed_resource::NONE).manifest_required().unwrap();
    println!("cargo:rerun-if-changed=assets/swarmplay.ico");
}
