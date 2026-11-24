//! Settings, stored as TOML in %APPDATA%\com.qshare.app\config.toml.
//! The File Browser password is NOT here; see [`crate::secrets`].

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::server::Expiry;
use crate::{Error, Result, APP_ID, DEFAULT_ASSET_DIR};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub filebrowser: FileBrowserSettings,
    pub folders: Vec<ClipFolder>,
    pub share: ShareSettings,
    pub tools: ToolSettings,
    pub ui: UiSettings,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FileBrowserSettings {
    /// URL for API calls (LAN or Tailscale), e.g. http://100.64.0.100:5469
    pub lan_url: String,
    /// Public HTTPS URL that Discord fetches, e.g. https://fb.example.com
    pub public_url: String,
    /// Optional short page links, e.g. https://fb.example.com/c. Needs the proxy
    /// rewrite from deploy/. Empty = use the long File Browser link.
    pub short_link_base: String,
    pub username: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FolderMode {
    #[default]
    Direct,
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
    /// Asset folder name inside the clip root (direct mode).
    pub asset_dir: String,
}

impl ClipFolder {
    pub fn asset_dir_name(&self) -> &str {
        if self.asset_dir.trim().is_empty() {
            DEFAULT_ASSET_DIR
        } else {
            self.asset_dir.trim()
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscordCopy {
    #[default]
    Auto,
    Ask,
    Off,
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
    pub discord_copy: DiscordCopy,
    /// "auto" or an ffmpeg encoder name.
    pub encoder: String,
    /// Encoder found by the last auto-detection, reused until settings change.
    pub detected_encoder: String,
}

impl Default for ShareSettings {
    fn default() -> Self {
        ShareSettings {
            expiry_days: 7,
            link_format: LinkFormat::Masked,
            discord_copy: DiscordCopy::Auto,
            encoder: "auto".into(),
            detected_encoder: String::new(),
        }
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
        assert_eq!(back.folders[0].asset_dir_name(), "clipshare");

        let partial: Settings = toml::from_str("[share]\nexpiry_days = 0\n").unwrap();
        assert_eq!(partial.share.expiry(), Expiry::Never);
        assert!(partial.ui.thumbnails);
    }
}
