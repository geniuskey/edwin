fn main() {
    // tauri-build embeds icons/icon.ico in the exe but does not watch it.
    println!("cargo:rerun-if-changed=icons");
    tauri_build::build()
}
