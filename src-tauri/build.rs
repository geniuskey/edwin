fn main() {
    // tauri-build embeds icons/icon.ico in the exe but does not watch it.
    println!("cargo:rerun-if-changed=icons");
    println!("cargo:rerun-if-env-changed=EDWIN_EDITION_FILE");
    println!("cargo:rustc-check-cfg=cfg(edwin_edition)");
    if let Some(file) = std::env::var_os("EDWIN_EDITION_FILE") {
        let path = std::path::PathBuf::from(file);
        println!("cargo:rerun-if-changed={}", path.display());
        println!("cargo:rustc-env=EDWIN_EDITION_FILE={}", path.display());
        println!("cargo:rustc-cfg=edwin_edition");
    }
    tauri_build::build()
}
