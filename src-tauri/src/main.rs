// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod commands;
mod job;
mod library;
mod prober;
mod protocol;
mod settings;
mod sharing;
mod state;
mod stream;

use tauri::Manager;

fn main() {
    job::kill_children_on_exit();
    tauri::Builder::default()
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_denylist(&[commands::PROPERTIES_LABEL])
                .build(),
        )
        .plugin(tauri_plugin_clipboard_manager::init())
        .register_asynchronous_uri_scheme_protocol("thumb", protocol::thumb)
        .register_asynchronous_uri_scheme_protocol("clip", protocol::clip)
        .register_asynchronous_uri_scheme_protocol("audio", audio::protocol)
        .setup(|app| {
            let (state, rescan_rx) = state::AppState::init()?;
            app.manage(state);
            library::start(app.handle().clone(), rescan_rx);
            prober::start(app.handle().clone());
            sharing::startup_check(app.handle().clone());
            sharing::start_cleanup(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::set_visible,
            commands::rescan,
            commands::reveal,
            commands::keyframes,
            commands::warm_clip,
            audio::cancel_audio,
            audio::prepare_audio,
            commands::clip_properties,
            commands::open_properties,
            settings::get_settings,
            settings::test_connection,
            settings::detect_folder,
            settings::save_settings,
            settings::test_encoders,
            sharing::share_clip,
            sharing::list_shares,
            sharing::copy_share,
            sharing::revoke_share,
            sharing::cancel_share
        ])
        .run(tauri::generate_context!())
        .expect("q-share failed to start");
}
