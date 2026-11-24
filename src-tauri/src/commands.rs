use qshare_core::db::ClipRow;
use qshare_core::watch::is_network_path;
use serde::Serialize;
use tauri::State;

use crate::state::AppState;

#[derive(Serialize)]
pub struct FolderInfo {
    path: String,
    network: bool,
    error: Option<String>,
}

#[derive(Serialize)]
pub struct Bootstrap {
    folders: Vec<FolderInfo>,
    thumbnails: bool,
    rows: Vec<ClipRow>,
    errors: Vec<String>,
}

#[tauri::command]
pub fn bootstrap(state: State<'_, AppState>) -> Result<Bootstrap, String> {
    let rows = state.db.lock().unwrap().all().map_err(|e| e.to_string())?;
    let errs = state.folder_errors.lock().unwrap().clone();
    let folders = state
        .settings
        .folders
        .iter()
        .enumerate()
        .map(|(i, f)| FolderInfo {
            path: f.windows_path.to_string_lossy().into_owned(),
            network: is_network_path(&f.windows_path),
            error: errs.get(i).cloned().flatten(),
        })
        .collect();
    Ok(Bootstrap { folders, thumbnails: state.settings.ui.thumbnails, rows, errors: state.startup_errors.clone() })
}

/// Rows currently on screen; the prober handles these first.
#[tauri::command]
pub fn set_visible(state: State<'_, AppState>, ids: Vec<i64>) {
    state.queue.set_visible(ids);
}

#[tauri::command]
pub fn rescan(state: State<'_, AppState>) {
    let _ = state.rescan_tx.send(None);
}
