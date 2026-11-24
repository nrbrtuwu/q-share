//! Share a clip (one File Browser share of the original file), copy the link,
//! keep a history, revoke. The File Browser client is created once and keeps
//! its login token in memory.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use qshare_core::config::ClipFolder;
use qshare_core::db::ShareEntry;
use qshare_core::server::filebrowser::FileBrowserClient;
use qshare_core::server::FileServer;
use qshare_core::share::{self, clipboard_text};
use qshare_core::urls::BaseUrl;
use qshare_core::{secrets, version, Error};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;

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

/// Share a clip and copy its link. Returns the existing link while it is valid.
#[tauri::command]
pub async fn share_clip(app: AppHandle, id: i64) -> Result<ShareResult, String> {
    let state = app.state::<AppState>();
    let row = state
        .db
        .lock()
        .unwrap()
        .get(id)
        .map_err(|e| e.to_string())?
        .ok_or("This clip is no longer in the folder.")?;
    let folder = folder_for(&state, &row.root)?;
    let c = client(&app)?;
    let shared = share::share_clip(c.as_ref(), &folder, std::path::Path::new(&row.path), state.settings.share.expiry(), now_unix())
        .await
        .map_err(friendly)?;

    let entry = ShareEntry {
        hash: shared.share.hash.clone(),
        clip_path: row.path.clone(),
        clip_name: row.name.clone(),
        title: shared.title.clone(),
        url: shared.url.clone(),
        expire: shared.share.expire,
        created: now_unix(),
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
        warning: embed_warning(&row.name),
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

/// Delete the share on File Browser (the link stops working) and from the history.
#[tauri::command]
pub async fn revoke_share(app: AppHandle, hash: String) -> Result<(), String> {
    let c = client(&app)?;
    match c.delete_share(&hash).await {
        Ok(()) | Err(Error::Http { status: 404, .. }) => {}
        Err(e) => return Err(e.to_string()),
    }
    app.state::<AppState>().db.lock().unwrap().delete_share(&hash).map_err(|e| e.to_string())?;
    let _ = app.emit("shares", SharesChanged {});
    Ok(())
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
