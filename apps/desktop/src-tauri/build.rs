fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "connect_hub",
            "disconnect_hub",
            "connection_info",
            "hub_request",
            "start_file_watch",
            "list_file_watches",
            "stop_file_watch",
            "autostart_status",
            "set_autostart",
            "pick_edit_file",
            "preview_file_edit",
            "apply_file_edit",
            "undo_file_edit",
            "get_chat_models",
            "stream_chat",
            "cancel_chat",
            "open_pi_viewer",
            "open_source_url",
        ]),
    ))
    .expect("invalid RecallOS desktop configuration");
}
