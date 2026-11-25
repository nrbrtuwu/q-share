//! Settings, stored as TOML in %APPDATA%\com.qshare.app\config.toml.
//! The File Browser password is NOT here; see [`crate::secrets`].

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::server::Expiry;
use crate::{Error, Result, APP_ID};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub filebrowser: FileBrowserSettings,
    pub folders: Vec<ClipFolder>,
    pub share: ShareSettings,
    pub tools: ToolSettings,
    pub ui: UiSettings,
    pub playback: PlaybackSettings,
    /// Optional copy made for Discord when sharing (off by default).
    pub discord_copy: crate::media::discord::DiscordCopySettings,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PlaybackSettings {
    /// Audio tracks to play, 1-based (OBS tracks 1-6; up to 8 supported).
    pub audio_tracks: Vec<u32>,
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        PlaybackSettings { audio_tracks: (1..=8).collect() }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FileBrowserSettings {
    /// URL for API calls (LAN or Tailscale), e.g. http://100.64.0.100:5469
    pub lan_url: String,
    /// Public HTTPS URL that Discord fetches, e.g. https://fb.example.com
    pub public_url: String,
    pub username: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FolderMode {
    /// File Browser sees the folder; share the file where it is.
    #[default]
    Direct,
    /// File Browser does not see the folder; upload first (later step).
    Upload,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ClipFolder {
    pub windows_path: PathBuf,
    pub mode: FolderMode,
    /// Direct mode: the same folder as File Browser shows it.
    pub server_path: String,
    /// Upload mode: target folder in File Browser.
    pub upload_target: String,
}

/// What "copy link" puts on the clipboard.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinkFormat {
    /// `[Game · 2026-11-18 20:41](url)`: Discord shows the title, still embeds the player.
    #[default]
    Masked,
    /// The bare URL.
    Plain,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ShareSettings {
    /// 1, 7, 30, or 0 for no expiry.
    pub expiry_days: u32,
    pub link_format: LinkFormat,
}

impl Default for ShareSettings {
    fn default() -> Self {
        ShareSettings { expiry_days: 7, link_format: LinkFormat::Masked }
    }
}

impl ShareSettings {
    pub fn expiry(&self) -> Expiry {
        if self.expiry_days == 0 {
            Expiry::Never
        } else {
            Expiry::Days(self.expiry_days)
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ToolSettings {
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UiSettings {
    pub thumbnails: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        UiSettings { thumbnails: true }
    }
}

pub fn config_dir() -> Result<PathBuf> {
    dirs::config_dir()
        .map(|d| d.join(APP_ID))
        .ok_or_else(|| Error::Config("Cannot find the app config folder (%APPDATA%).".into()))
}

pub fn data_dir() -> Result<PathBuf> {
    dirs::data_local_dir()
        .map(|d| d.join(APP_ID))
        .ok_or_else(|| Error::Config("Cannot find the local app data folder (%LOCALAPPDATA%).".into()))
}

pub fn default_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("config.toml"))
}

impl Settings {
    /// Unknown keys from older versions are ignored.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|e| Error::Config(format!("Settings file {} is invalid: {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| Error::Config(e.to_string()))?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_defaults() {
        let mut s = Settings::default();
        s.filebrowser.lan_url = "http://100.64.0.100:5469".into();
        s.folders.push(ClipFolder {
            windows_path: PathBuf::from(r"Y:\Kilppek\OBS Clips"),
            server_path: "/Kilppek/OBS Clips".into(),
            ..Default::default()
        });
        let text = toml::to_string_pretty(&s).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.share.expiry(), Expiry::Days(7));
        assert_eq!(back.share.link_format, LinkFormat::Masked);

        let partial: Settings = toml::from_str("[share]\nexpiry_days = 0\n").unwrap();
        assert_eq!(partial.share.expiry(), Expiry::Never);
        assert!(partial.ui.thumbnails);
        assert_eq!(partial.playback.audio_tracks, vec![1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn ignores_keys_from_older_versions() {
        let old = "[filebrowser]\nlan_url = \"http://x\"\nshort_link_base = \"\"\n\
                   [[folders]]\nwindows_path = 'Y:\\C'\nasset_dir = \"\"\n\
                   [share]\ndiscord_copy = \"auto\"\nencoder = \"auto\"\n";
        let s: Settings = toml::from_str(old).unwrap();
        assert_eq!(s.filebrowser.lan_url, "http://x");
        assert_eq!(s.folders.len(), 1);
    }
}
