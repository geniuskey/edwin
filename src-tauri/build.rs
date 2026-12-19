/// Every command the pages call. Each window gets only its own, in
/// capabilities/: a guide bubble cannot start jobs or change settings.
const COMMANDS: &[&str] = &[
    "check_update",
    "install_update",
    "submit_request",
    "launcher_search",
    "launcher_open",
    "refresh_skills",
    "record_guide",
    "stop_recording",
    "save_recording",
    "start_guide",
    "list_jobs",
    "respond",
    "cancel_job",
    "clear_finished",
    "get_settings",
    "save_settings",
    "github_status",
    "github_connect",
    "github_disconnect",
    "set_llm_key",
    "llm_test",
    "llm_models",
    "open_browser",
    "warm_browser",
    "hide_window",
    "fit_window",
    "set_pinned",
    "set_autostart",
    "pick_folder",
    "open_url",
    "open_path",
    "quit",
    "desktop_guide_view",
    "desktop_guide_event",
    "desktop_guide_fit",
    "desktop_guide_move",
    "desktop_guide_copy",
    "desktop_guide_refocus",
];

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
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("tauri-build failed");
}
