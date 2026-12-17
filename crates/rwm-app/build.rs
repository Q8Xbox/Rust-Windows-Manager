fn main() {
    slint_build::compile_with_config(
        "ui/app.slint",
        slint_build::CompilerConfiguration::new().with_style("fluent".into()),
    )
    .unwrap();
    // Program icon and version details shown by Explorer; the version comes from Cargo.toml.
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon = manifest_dir.join("assets").join("app.ico").to_string_lossy().replace('\\', "\\\\");
    let rc = std::fs::read_to_string(manifest_dir.join("assets").join("app.rc"))
        .unwrap()
        .replace("RWM_VER_COMMAS", &format!("{},0", version.replace('.', ",")))
        .replace("RWM_VER_DOTS", &version)
        .replace("RWM_ICON", &icon);
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("app.rc");
    std::fs::write(&out, rc).unwrap();
    embed_resource::compile(&out, embed_resource::NONE).manifest_optional().unwrap();
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
}
