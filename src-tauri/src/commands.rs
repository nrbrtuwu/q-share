use std::time::UNIX_EPOCH;

use qshare_core::db::{ClipRow, ClipState};
use qshare_core::media::probe;
use qshare_core::watch::is_network_path;
use serde::Serialize;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};

use crate::state::AppState;

pub const PROPERTIES_LABEL: &str = "properties";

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
    /// Startup File Browser check result, if it already failed.
    server_error: Option<String>,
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
    Ok(Bootstrap {
        folders,
        thumbnails: state.settings.ui.thumbnails,
        rows,
        errors: state.startup_errors.clone(),
        server_error: state.server_error.lock().unwrap().clone(),
    })
}

/// Tiles currently on screen; the prober handles these first.
#[tauri::command]
pub fn set_visible(state: State<'_, AppState>, ids: Vec<i64>) {
    state.queue.set_visible(ids);
}

#[tauri::command]
pub fn rescan(state: State<'_, AppState>) {
    let _ = state.rescan_tx.send(None);
}

fn get_row(app: &AppHandle, id: i64) -> Result<ClipRow, String> {
    app.state::<AppState>()
        .db
        .lock()
        .unwrap()
        .get(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "This clip is no longer in the folder.".to_string())
}

/// Prefetch the start and the index of a clip the user selected, so the
/// player can show it without waiting for the network.
#[tauri::command]
pub fn warm_clip(app: AppHandle, id: i64) -> Result<(), String> {
    let row = get_row(&app, id)?;
    let stream = app
        .state::<AppState>()
        .stream_for(id, &row.path, row.size as u64)
        .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn(async move { stream.warm().await });
    Ok(())
}

/// Keyframe times (seconds) for fast seeking; None for files without an MP4 index.
#[tauri::command]
pub async fn keyframes(app: AppHandle, id: i64) -> Result<Option<Vec<f64>>, String> {
    let row = get_row(&app, id)?;
    let path = std::path::PathBuf::from(row.path);
    tokio::task::spawn_blocking(move || qshare_core::media::keyframes::mp4_keyframes(&path))
        .await
        .map_err(|e| e.to_string())
}

/// Open File Explorer with the clip selected.
#[tauri::command]
pub fn reveal(app: AppHandle, id: i64) -> Result<(), String> {
    let row = get_row(&app, id)?;
    let mut cmd = std::process::Command::new("explorer.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.raw_arg(format!("/select,\"{}\"", row.path));
    }
    cmd.spawn().map(|_| ()).map_err(|e| format!("Cannot open File Explorer: {e}"))
}

#[derive(Serialize)]
pub struct Properties {
    row: ClipRow,
    /// Milliseconds since the Unix epoch.
    created: Option<i64>,
    accessed: Option<i64>,
}

fn ms(t: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    t.ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_millis() as i64)
}

/// The clip's row, with metadata read now if the prober has not reached it yet.
pub async fn ensure_probed(app: &AppHandle, id: i64) -> Result<ClipRow, String> {
    let row = get_row(app, id)?;
    let state = app.state::<AppState>();
    if row.state == ClipState::Probed {
        return Ok(row);
    }
    if let Ok(tools) = &state.tools {
        match probe::probe(&tools.ffprobe, std::path::Path::new(&row.path)).await {
            Ok(info) if info.video_codec.is_some() => {
                let _ = state.db.lock().unwrap().set_probe(id, row.size, row.mtime, &info);
            }
            Ok(_) => {
                let _ = state.db.lock().unwrap().set_error(id, row.size, row.mtime, "No video stream in this file.");
            }
            Err(e) => {
                let _ = state.db.lock().unwrap().set_error(id, row.size, row.mtime, &e.to_string());
            }
        }
        return get_row(app, id);
    }
    Ok(row)
}

/// Everything the Properties window shows.
#[tauri::command]
pub async fn clip_properties(app: AppHandle, id: i64) -> Result<Properties, String> {
    let row = ensure_probed(&app, id).await?;
    let meta = tokio::fs::metadata(&row.path).await.map_err(|e| format!("Cannot read {}: {e}", row.path))?;
    Ok(Properties { created: ms(meta.created()), accessed: ms(meta.accessed()), row })
}

/// Open the Properties window for a clip, or point the open one at this clip.
#[tauri::command]
pub async fn open_properties(app: AppHandle, id: i64) -> Result<(), String> {
    let row = get_row(&app, id)?;
    let title = format!("{} Properties", row.name);
    if let Some(w) = app.get_webview_window(PROPERTIES_LABEL) {
        let _ = w.set_title(&title);
        let _ = w.eval(&format!("window.showProperties({id})"));
        let _ = w.unminimize();
        let _ = w.set_focus();
        return Ok(());
    }
    let mut builder =
        WebviewWindowBuilder::new(&app, PROPERTIES_LABEL, WebviewUrl::App(format!("index.html?props={id}").into()))
            .title(title)
            .inner_size(380.0, 500.0)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .center();
    if let Some(main) = app.get_webview_window("main") {
        builder = builder.parent(&main).map_err(|e| e.to_string())?;
    }
    builder.build().map(|_| ()).map_err(|e| format!("Cannot open Properties: {e}"))
}
