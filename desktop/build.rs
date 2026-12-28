fn main() {
    let manifest = tauri_build::AppManifest::new()
        .commands(&["inboxes", "messages", "body", "refresh", "add_qq"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("Tauri manifest");
}
