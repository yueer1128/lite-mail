fn main() {
    let manifest = tauri_build::AppManifest::new().commands(&[
        "inboxes",
        "schedule",
        "known_files",
        "cached_snippets",
        "folders",
        "edit_folder",
        "older",
        "messages",
        "body",
        "refresh",
        "add_provider",
        "configure",
        "probe",
        "remove_account",
        "clear_cached_bodies",
        "change_message",
        "batch_flags",
        "batch_move",
        "download_file",
        "drafts",
        "compose",
        "editor_data",
        "update_contact",
        "save_editor",
        "edit_file",
        "submit_editor",
        "switch_sender",
        "close_editor",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("Tauri manifest");
}
