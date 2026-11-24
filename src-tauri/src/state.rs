use std::path::PathBuf;
use std::sync::Mutex;

use qshare_core::config::{self, Settings};
use qshare_core::db::Db;
use qshare_core::media::tools::Tools;
use tokio::sync::mpsc;

use crate::prober::Queue;

/// What the library task should rescan: one folder by index, or all (None).
pub type RescanMsg = Option<usize>;

pub struct AppState {
    pub settings: Settings,
    pub db: Mutex<Db>,
    /// Ok(tools) or the error text shown in the status bar.
    pub tools: Result<Tools, String>,
    pub thumbs_dir: PathBuf,
    pub queue: Queue,
    pub rescan_tx: mpsc::UnboundedSender<RescanMsg>,
    /// Per clip folder: last scan error, if the folder could not be read.
    pub folder_errors: Mutex<Vec<Option<String>>>,
    /// Problems found at startup (settings, tools), shown in the status bar.
    pub startup_errors: Vec<String>,
    /// The clip the player is reading, with its block cache.
    pub stream: Mutex<Option<std::sync::Arc<crate::stream::ClipStream>>>,
    /// Cached audio mixes (multi-track playback).
    pub audio_dir: PathBuf,
    pub mixer: crate::audio::Mixer,
    /// File Browser client, created on first share.
    pub client: Mutex<Option<std::sync::Arc<qshare_core::server::filebrowser::FileBrowserClient>>>,
    /// Result of the startup server check, if it failed.
    pub server_error: Mutex<Option<String>>,
}

impl AppState {
    pub fn init() -> Result<(Self, mpsc::UnboundedReceiver<RescanMsg>), Box<dyn std::error::Error>> {
        let mut startup_errors = Vec::new();
        let settings = match config::default_path().and_then(|p| Settings::load(&p)) {
            Ok(s) => s,
            Err(e) => {
                startup_errors.push(e.to_string());
                Settings::default()
            }
        };
        let data = config::data_dir()?;
        let db = Db::open(&data.join("cache.sqlite3"))?;
        // Thumbnail size is part of the folder name; drop folders from older sizes.
        let thumbs_dir = data.join(format!("thumbs-{}", crate::prober::THUMB_WIDTH));
        std::fs::create_dir_all(&thumbs_dir)?;
        let _ = std::fs::remove_dir_all(data.join("thumbs"));
        let audio_dir = data.join("audio");
        std::fs::create_dir_all(&audio_dir)?;
        let tools = Tools::locate(settings.tools.ffmpeg.as_deref(), settings.tools.ffprobe.as_deref())
            .map_err(|e| e.to_string());
        if let Err(e) = &tools {
            startup_errors.push(e.clone());
        }
        let (rescan_tx, rescan_rx) = mpsc::unbounded_channel();
        let n = settings.folders.len();
        Ok((
            AppState {
                settings,
                db: Mutex::new(db),
                tools,
                thumbs_dir,
                queue: Queue::default(),
                rescan_tx,
                folder_errors: Mutex::new(vec![None; n]),
                startup_errors,
                stream: Mutex::new(None),
                audio_dir,
                mixer: Default::default(),
                client: Mutex::new(None),
                server_error: Mutex::new(None),
            },
            rescan_rx,
        ))
    }
}
