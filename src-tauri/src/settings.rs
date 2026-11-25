//! Settings page: read, test, detect and save. Saving restarts the app so the
//! library, watcher and prober pick up the new folders.

use std::path::PathBuf;

use qshare_core::config::{self, ClipFolder, FolderMode, LinkFormat, Settings};
use qshare_core::mapping::{detect_server_root, normalize_server_path};
use qshare_core::media::discord::{self, DiscordCopySettings, Encoder};
use qshare_core::server::filebrowser::FileBrowserClient;
use qshare_core::server::FileServer;
use qshare_core::urls::BaseUrl;
use qshare_core::{secrets, version};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::state::AppState;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsForm {
    lan_url: String,
    public_url: String,
    username: String,
    /// Empty = keep the saved password.
    #[serde(default)]
    password: String,
    #[serde(default)]
    has_password: bool,
    folder: String,
    server_path: String,
    expiry_days: u32,
    /// "masked" or "plain".
    link_format: String,
    thumbnails: bool,
    ffmpeg: String,
    ffprobe: String,
    /// Audio tracks to play, 1-based.
    #[serde(default)]
    audio_tracks: Vec<u32>,
    /// Discord copy: "off", "faststart" or "reencode", and encoder settings.
    #[serde(default)]
    discord_copy: DiscordCopySettings,
}

/// Which H.264 encoders work on this PC (one short test encode each).
#[tauri::command]
pub async fn test_encoders(state: State<'_, AppState>) -> Result<Vec<(String, bool)>, String> {
    let tools = state.tools.clone()?;
    let mut out = Vec::new();
    for e in Encoder::AUTO_ORDER {
        out.push((e.ffmpeg_name().to_string(), discord::test_encoder(&tools.ffmpeg, e).await));
    }
    Ok(out)
}

fn path_text(p: &Option<PathBuf>) -> String {
    p.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> SettingsForm {
    let s = &state.settings;
    let f = s.folders.first().cloned().unwrap_or_default();
    let has_password = !s.filebrowser.username.is_empty()
        && BaseUrl::parse(&s.filebrowser.lan_url)
            .ok()
            .and_then(|u| secrets::get_password(u.as_str(), &s.filebrowser.username).ok())
            .is_some();
    SettingsForm {
        lan_url: s.filebrowser.lan_url.clone(),
        public_url: s.filebrowser.public_url.clone(),
        username: s.filebrowser.username.clone(),
        password: String::new(),
        has_password,
        folder: f.windows_path.to_string_lossy().into_owned(),
        server_path: f.server_path,
        expiry_days: s.share.expiry_days,
        link_format: match s.share.link_format {
            LinkFormat::Masked => "masked".into(),
            LinkFormat::Plain => "plain".into(),
        },
        thumbnails: s.ui.thumbnails,
        ffmpeg: path_text(&s.tools.ffmpeg),
        ffprobe: path_text(&s.tools.ffprobe),
        audio_tracks: s.playback.audio_tracks.clone(),
        discord_copy: s.discord_copy.clone(),
    }
}

/// Build a client from the form, using the typed password or the saved one.
fn client(form: &SettingsForm) -> Result<FileBrowserClient, String> {
    let lan = BaseUrl::parse(&form.lan_url).map_err(|e| format!("API address: {e}"))?;
    let public = BaseUrl::parse(&form.public_url).map_err(|e| format!("Public address: {e}"))?;
    if form.username.trim().is_empty() {
        return Err("Enter the File Browser username.".into());
    }
    let password = if form.password.is_empty() {
        secrets::get_password(lan.as_str(), form.username.trim()).map_err(|_| "Enter the File Browser password.".to_string())?
    } else {
        form.password.clone()
    };
    FileBrowserClient::new(lan, public, form.username.trim(), password).map_err(|e| e.to_string())
}

/// "File Browser 2.63.23. Signed in as clips. This user can share."
#[tauri::command]
pub async fn test_connection(form: SettingsForm) -> Result<String, String> {
    let c = client(&form)?;
    let v = c.version().await.map_err(|e| e.to_string())?;
    version::require_minimum(&v).map_err(|e| e.to_string())?;
    let perms = c.permissions().await.map_err(|e| e.to_string())?;
    let missing = perms.missing(false);
    if !missing.is_empty() {
        return Err(format!("Signed in, but this user lacks {} permission.", missing.join(" and ")));
    }
    Ok(format!("File Browser {v}. Signed in as {}. This user can share.", form.username.trim()))
}

/// Find the clip folder's path inside File Browser.
#[tauri::command]
pub async fn detect_folder(form: SettingsForm) -> Result<String, String> {
    let folder = PathBuf::from(form.folder.trim());
    if !folder.is_dir() {
        return Err(format!("{} is not a folder this PC can see.", folder.display()));
    }
    let c = client(&form)?;
    detect_server_root(&c, &folder).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn save_settings(app: AppHandle, state: State<'_, AppState>, form: SettingsForm) -> Result<(), String> {
    let mut s: Settings = state.settings.clone();

    let lan = if form.lan_url.trim().is_empty() {
        String::new()
    } else {
        BaseUrl::parse(&form.lan_url).map_err(|e| format!("API address: {e}"))?.as_str().to_string()
    };
    let public = if form.public_url.trim().is_empty() {
        String::new()
    } else {
        let u = BaseUrl::parse(&form.public_url).map_err(|e| format!("Public address: {e}"))?;
        if !u.is_https() {
            return Err("The public address must start with https:// so Discord can embed clips.".into());
        }
        u.as_str().to_string()
    };
    s.filebrowser.lan_url = lan.clone();
    s.filebrowser.public_url = public;
    s.filebrowser.username = form.username.trim().to_string();

    let folder = form.folder.trim();
    if folder.is_empty() {
        s.folders.clear();
    } else {
        let server_path = if form.server_path.trim().is_empty() {
            String::new()
        } else {
            normalize_server_path(&form.server_path).map_err(|e| e.to_string())?
        };
        let f = ClipFolder {
            windows_path: PathBuf::from(folder),
            mode: FolderMode::Direct,
            server_path,
            ..s.folders.first().cloned().unwrap_or_default()
        };
        if s.folders.is_empty() {
            s.folders.push(f);
        } else {
            s.folders[0] = f;
        }
    }

    s.share.expiry_days = match form.expiry_days {
        0 | 1 | 7 | 30 => form.expiry_days,
        _ => 7,
    };
    s.share.link_format = if form.link_format == "plain" { LinkFormat::Plain } else { LinkFormat::Masked };
    s.ui.thumbnails = form.thumbnails;
    let mut tracks: Vec<u32> = form.audio_tracks.iter().copied().filter(|t| (1..=8).contains(t)).collect();
    tracks.sort_unstable();
    tracks.dedup();
    s.playback.audio_tracks = tracks;

    let mut dc = form.discord_copy.clone();
    if dc.encoder != "auto" && Encoder::from_name(&dc.encoder).is_none() {
        dc.encoder = "auto".into();
    }
    dc.video_bitrate_kbps = dc.video_bitrate_kbps.clamp(500, 50_000);
    dc.audio_bitrate_kbps = dc.audio_bitrate_kbps.clamp(64, 320);
    if ![0, 480, 720, 1080, 1440].contains(&dc.max_height) {
        dc.max_height = 0;
    }
    if ![0, 30, 60].contains(&dc.max_fps) {
        dc.max_fps = 0;
    }
    s.discord_copy = dc;
    let opt = |t: &str| if t.trim().is_empty() { None } else { Some(PathBuf::from(t.trim())) };
    s.tools.ffmpeg = opt(&form.ffmpeg);
    s.tools.ffprobe = opt(&form.ffprobe);

    if !form.password.is_empty() {
        if lan.is_empty() || s.filebrowser.username.is_empty() {
            return Err("Enter the API address and username before the password.".into());
        }
        secrets::set_password(&lan, &s.filebrowser.username, &form.password).map_err(|e| e.to_string())?;
    }

    let path = config::default_path().map_err(|e| e.to_string())?;
    s.save(&path).map_err(|e| e.to_string())?;
    crate::job::relaunch().map_err(|e| format!("Saved, but restarting failed: {e}. Start q-share again."))?;
    app.exit(0);
    Ok(())
}
