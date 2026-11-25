//! Share a clip (one File Browser share of the original file), copy the link,
//! keep a history, revoke. The File Browser client is created once and keeps
//! its login token in memory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use qshare_core::config::ClipFolder;
use qshare_core::db::{ClipRow, ShareEntry};
use qshare_core::media::discord::{self, CopyJob, CopyMode, Encoder};
use qshare_core::server::filebrowser::FileBrowserClient;
use qshare_core::server::FileServer;
use qshare_core::share::{self, clipboard_text};
use qshare_core::urls::BaseUrl;
use qshare_core::{secrets, version, Error};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::commands::ensure_probed;
use crate::state::AppState;

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// The shared client, created on first use from settings and the saved password.
pub fn client(app: &AppHandle) -> Result<Arc<FileBrowserClient>, String> {
    let state = app.state::<AppState>();
    let mut slot = state.client.lock().unwrap();
    if let Some(c) = slot.as_ref() {
        return Ok(c.clone());
    }
    let fb = &state.settings.filebrowser;
    if fb.lan_url.is_empty() || fb.public_url.is_empty() || fb.username.is_empty() {
        return Err("Set up File Browser in Settings first.".into());
    }
    let lan = BaseUrl::parse(&fb.lan_url).map_err(|e| e.to_string())?;
    let public = BaseUrl::parse(&fb.public_url).map_err(|e| e.to_string())?;
    let password = secrets::get_password(lan.as_str(), &fb.username)
        .map_err(|_| "No saved File Browser password. Enter it in Settings.".to_string())?;
    let c = Arc::new(FileBrowserClient::new(lan, public, &fb.username, password).map_err(|e| e.to_string())?);
    *slot = Some(c.clone());
    Ok(c)
}

fn folder_for(state: &AppState, root: &str) -> Result<ClipFolder, String> {
    let f = state
        .settings
        .folders
        .iter()
        .find(|f| f.windows_path.to_string_lossy() == root)
        .cloned()
        .ok_or_else(|| "This clip's folder is no longer in Settings.".to_string())?;
    if f.server_path.trim().is_empty() {
        return Err("Set where File Browser sees the clip folder (Settings > Clip folder > Detect).".into());
    }
    Ok(f)
}

/// Discord embeds .mp4, .webm and .mov; other files may only show a link.
fn embed_warning(name: &str) -> Option<String> {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "m4v" | "webm" | "mov" => None,
        _ => Some(format!("Discord may not play .{ext} files inline; it may show a plain link instead.")),
    }
}

#[derive(Serialize)]
pub struct ShareResult {
    title: String,
    url: String,
    /// What went on the clipboard.
    copied: String,
    reused: bool,
    expire: i64,
    warning: Option<String>,
}

#[derive(Clone, Serialize)]
struct SharesChanged {}

#[derive(Clone, Serialize)]
struct ShareProgress {
    id: i64,
    /// 0-100.
    percent: u32,
    /// "fast start" or "re-encode".
    stage: &'static str,
}

/// Folder for Discord copies, inside the clip folder so File Browser can
/// share them. The scanner skips folders starting with a dot.
pub const COPY_DIR: &str = ".q-share";

/// Make (or reuse) the Discord copy for a clip; returns its path.
async fn discord_copy(app: &AppHandle, row: &ClipRow, folder: &ClipFolder) -> Result<PathBuf, String> {
    let state = app.state::<AppState>();
    let settings = state.settings.discord_copy.clone();
    let tools = state.tools.clone()?;
    let codecs: Vec<String> = row
        .audio_codecs
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    // Same audio tracks as the player (Settings > Playback).
    let mut tracks: Vec<u32> = state
        .settings
        .playback
        .audio_tracks
        .iter()
        .filter(|t| **t >= 1 && **t as usize <= codecs.len())
        .map(|t| t - 1)
        .collect();
    tracks.sort_unstable();
    tracks.dedup();
    let encoder = if settings.mode == CopyMode::Reencode {
        match Encoder::from_name(&settings.encoder) {
            Some(e) => e,
            None => *state.encoder.get_or_init(|| discord::detect_encoder(&tools.ffmpeg)).await,
        }
    } else {
        Encoder::Libx264 // not used for fast start
    };
    let job = CopyJob {
        input: Path::new(&row.path),
        mode: settings.mode,
        settings: &settings,
        encoder,
        audio_tracks: &tracks,
        audio_codecs: &codecs,
        video_codec: row.video_codec.as_deref(),
        height: row.height.unwrap_or(0) as u32,
        fps: row.fps,
        source_bitrate: row.bit_rate.map(|b| b as u64),
    };
    let dir = folder.windows_path.join(COPY_DIR);
    tokio::fs::create_dir_all(&dir).await.map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let out = dir.join(discord::copy_name(row.id, row.mtime, &job));
    if out.is_file() {
        return Ok(out);
    }
    let stage = if settings.mode == CopyMode::Reencode { "re-encode" } else { "fast start" };
    let args = discord::build_args(&job);
    let (id, app2) = (row.id, app.clone());
    let _ = app.emit("share-progress", ShareProgress { id, percent: 0, stage });
    let (ffmpeg, duration, target) = (tools.ffmpeg.clone(), row.duration.unwrap_or(0.0), out.clone());
    // Run in its own task so Cancel can stop it (ffmpeg is killed with it).
    let task = tokio::spawn(async move {
        let mut last = u32::MAX;
        discord::make_copy(&ffmpeg, &args, duration, &target, move |f| {
            let percent = (f * 100.0) as u32;
            if percent != last {
                last = percent;
                let _ = app2.emit("share-progress", ShareProgress { id, percent, stage });
            }
        })
        .await
    });
    let mut part = out.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    *state.copy_job.lock().unwrap() = Some((task.abort_handle(), part.clone()));
    let result = task.await;
    *state.copy_job.lock().unwrap() = None;
    match result {
        Ok(Ok(())) => Ok(out),
        Ok(Err(e)) => Err(format!("Making the Discord copy failed: {e}")),
        Err(_) => {
            let _ = tokio::fs::remove_file(&part).await;
            Err(CANCELLED.into())
        }
    }
}

/// Error text when the user cancelled a share.
pub const CANCELLED: &str = "cancelled";

/// Stop the Discord copy being made (Cancel in the progress panel).
#[tauri::command]
pub async fn cancel_share(app: AppHandle) {
    let job = app.state::<AppState>().copy_job.lock().unwrap().take();
    if let Some((handle, part)) = job {
        handle.abort();
        // Give ffmpeg a moment to exit, then remove the half-written file.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let _ = tokio::fs::remove_file(&part).await;
    }
}

/// Share a clip and copy its link. Returns the existing link while it is valid.
/// With Discord copy on, the copy is made (or reused) and shared instead.
#[tauri::command]
pub async fn share_clip(app: AppHandle, id: i64) -> Result<ShareResult, String> {
    let row = ensure_probed(&app, id).await?;
    let state = app.state::<AppState>();
    let folder = folder_for(&state, &row.root)?;
    let c = client(&app)?;
    let clip = PathBuf::from(&row.path);
    let title = share::title_for(&folder, &clip).map_err(|e| e.to_string())?;
    let (file, copy_path) = if state.settings.discord_copy.mode == CopyMode::Off {
        (clip.clone(), None)
    } else {
        let out = discord_copy(&app, &row, &folder).await?;
        (out.clone(), Some(out.to_string_lossy().into_owned()))
    };
    let shared = share::share_file(c.as_ref(), &folder, &file, title, state.settings.share.expiry(), now_unix())
        .await
        .map_err(friendly)?;

    let warning = if copy_path.is_none() { embed_warning(&row.name) } else { None };
    let entry = ShareEntry {
        hash: shared.share.hash.clone(),
        clip_path: row.path.clone(),
        clip_name: row.name.clone(),
        title: shared.title.clone(),
        url: shared.url.clone(),
        expire: shared.share.expire,
        created: now_unix(),
        copy_path,
    };
    {
        let db = state.db.lock().unwrap();
        // Keep the original share date when a link is reused.
        let created = db.share(&entry.hash).ok().flatten().map(|e| e.created).unwrap_or(entry.created);
        db.upsert_share(&ShareEntry { created, ..entry }).map_err(|e| e.to_string())?;
    }
    let text = clipboard_text(&shared.title, &shared.url, state.settings.share.link_format);
    app.clipboard().write_text(text.clone()).map_err(|e| format!("Copying the link failed: {e}"))?;
    let _ = app.emit("shares", SharesChanged {});
    Ok(ShareResult {
        title: shared.title,
        url: shared.url,
        copied: text,
        reused: shared.reused,
        expire: shared.share.expire,
        warning,
    })
}

fn friendly(e: Error) -> String {
    match e {
        Error::Http { status: 403, .. } => "File Browser refused the share. The user needs share and download permission.".into(),
        Error::Http { status: 404, .. } => {
            "File Browser cannot find this clip. Check the File Browser folder in Settings (Detect).".into()
        }
        other => other.to_string(),
    }
}

#[tauri::command]
pub fn list_shares(app: AppHandle) -> Result<Vec<ShareEntry>, String> {
    app.state::<AppState>().db.lock().unwrap().shares().map_err(|e| e.to_string())
}

/// Copy a link from the history again.
#[tauri::command]
pub fn copy_share(app: AppHandle, hash: String) -> Result<String, String> {
    let state = app.state::<AppState>();
    let s = state.db.lock().unwrap().share(&hash).map_err(|e| e.to_string())?.ok_or("Share not found.")?;
    let text = clipboard_text(&s.title, &s.url, state.settings.share.link_format);
    app.clipboard().write_text(text.clone()).map_err(|e| format!("Copying the link failed: {e}"))?;
    Ok(text)
}

/// Delete the share on File Browser (the link stops working), its Discord
/// copy, and the history entry.
#[tauri::command]
pub async fn revoke_share(app: AppHandle, hash: String) -> Result<(), String> {
    let c = client(&app)?;
    match c.delete_share(&hash).await {
        Ok(()) | Err(Error::Http { status: 404, .. }) => {}
        Err(e) => return Err(e.to_string()),
    }
    let state = app.state::<AppState>();
    let entry = state.db.lock().unwrap().share(&hash).map_err(|e| e.to_string())?;
    state.db.lock().unwrap().delete_share(&hash).map_err(|e| e.to_string())?;
    if let Some(copy) = entry.and_then(|e| e.copy_path) {
        let still_used = state.db.lock().unwrap().copies_in_use().map(|u| u.contains(&copy)).unwrap_or(true);
        if !still_used {
            remove_copy(&copy).await?;
        }
    }
    let _ = app.emit("shares", SharesChanged {});
    Ok(())
}

async fn remove_copy(path: &str) -> Result<(), String> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Cannot delete the Discord copy {path}: {e}")),
    }
}

/// Delete Discord copies whose link expired, and leftovers no share uses
/// (older than two hours, so a copy being made is never touched).
async fn cleanup_copies(app: &AppHandle) {
    let state = app.state::<AppState>();
    let expired = state.db.lock().unwrap().expired_copies(now_unix()).unwrap_or_default();
    let mut changed = false;
    for e in expired {
        let Some(copy) = e.copy_path.clone() else { continue };
        if remove_copy(&copy).await.is_ok() {
            let _ = state.db.lock().unwrap().clear_copy(&e.hash);
            changed = true;
            // The share is expired anyway; remove it on the server too.
            if let Ok(c) = client(app) {
                let _ = c.delete_share(&e.hash).await;
            }
        }
    }
    let in_use = state.db.lock().unwrap().copies_in_use().unwrap_or_default();
    let cutoff = SystemTime::now() - std::time::Duration::from_secs(2 * 3600);
    for f in &state.settings.folders {
        let dir = f.windows_path.join(COPY_DIR);
        let Ok(mut rd) = tokio::fs::read_dir(&dir).await else { continue };
        while let Ok(Some(entry)) = rd.next_entry().await {
            let path = entry.path().to_string_lossy().into_owned();
            let old = entry.metadata().await.ok().and_then(|m| m.modified().ok()).map(|t| t < cutoff).unwrap_or(false);
            if old && !in_use.contains(&path) {
                let _ = tokio::fs::remove_file(&path).await;
            }
        }
    }
    if changed {
        let _ = app.emit("shares", SharesChanged {});
    }
}

/// Clean up copies now and every five minutes while the app runs.
pub fn start_cleanup(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            cleanup_copies(&app).await;
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        }
    });
}

/// Check the server once at startup: version, login and permissions.
/// Problems are sent to the window as a "server" event.
pub fn startup_check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let result: Result<(), String> = async {
            let c = client(&app)?;
            let v = c.version().await.map_err(|e| e.to_string())?;
            version::require_minimum(&v).map_err(|e| e.to_string())?;
            let missing = c.permissions().await.map_err(|e| e.to_string())?.missing(false);
            if !missing.is_empty() {
                return Err(format!("File Browser user lacks {} permission; sharing will fail.", missing.join(" and ")));
            }
            Ok(())
        }
        .await;
        let error = result.err();
        *app.state::<AppState>().server_error.lock().unwrap() = error.clone();
        let _ = app.emit("server", error);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warns_for_containers_discord_does_not_embed() {
        assert_eq!(embed_warning("a.mp4"), None);
        assert_eq!(embed_warning("a.MOV"), None);
        assert!(embed_warning("a.mkv").unwrap().contains(".mkv"));
    }
}
