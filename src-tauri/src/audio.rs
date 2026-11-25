//! Multi-track audio for the player: mix the tracks chosen in settings into a
//! small cached AAC file, served by `audio://` (http://audio.localhost/{key}).

use std::path::PathBuf;

use qshare_core::media::audio::{self, AudioPlan};
use qshare_core::range::{parse_range, RangeReq};
use serde::Serialize;
use tauri::http::{Request, Response, StatusCode};
use tauri::{AppHandle, Manager, Runtime, UriSchemeContext, UriSchemeResponder};

/// Error text for a mix that was stopped because another clip was opened.
const CANCELLED: &str = "cancelled";

use crate::commands::ensure_probed;
use crate::state::AppState;

/// Mixed tracks are small (about 1.4 MB per minute); keep up to 1 GB.
const CACHE_LIMIT: u64 = 1 << 30;

/// At most one mix runs at a time. It reads the whole clip over the network,
/// so a mix for a clip that is no longer open is cancelled (ffmpeg killed)
/// instead of taking bandwidth from the clip being watched.
#[derive(Default)]
pub struct Mixer {
    current: std::sync::Mutex<Option<(String, tokio::task::AbortHandle)>>,
}

impl Mixer {
    fn cancel(&self) {
        if let Some((_, h)) = self.current.lock().unwrap().take() {
            h.abort();
        }
    }

    fn is_current(&self, key: &str) -> bool {
        matches!(self.current.lock().unwrap().as_ref(), Some((k, _)) if k == key)
    }
}

/// Player closed: stop any running mix and all read-ahead.
#[tauri::command]
pub fn cancel_audio(app: AppHandle) {
    let state = app.state::<AppState>();
    state.mixer.cancel();
    state.stop_streams();
}

#[derive(Serialize)]
pub struct AudioInfo {
    /// "native", "silent" or "mixed".
    mode: &'static str,
    url: Option<String>,
    /// Tracks in the clip, and the 1-based tracks that will play.
    track_count: u32,
    playing: Vec<u32>,
}

/// Decide how to play this clip's audio; create the mix if needed (cached).
#[tauri::command]
pub async fn prepare_audio(app: AppHandle, id: i64) -> Result<AudioInfo, String> {
    let row = ensure_probed(&app, id).await?;
    let state = app.state::<AppState>();
    let track_count = row.audio_codecs.as_deref().map(|a| a.split(',').filter(|s| !s.is_empty()).count()).unwrap_or(0) as u32;
    let wanted = &state.settings.playback.audio_tracks;
    let tracks = match audio::plan(wanted, track_count) {
        AudioPlan::Native => return Ok(AudioInfo { mode: "native", url: None, track_count, playing: vec![1] }),
        AudioPlan::Silent => return Ok(AudioInfo { mode: "silent", url: None, track_count, playing: vec![] }),
        AudioPlan::Mix(t) => t,
    };
    let tools = state.tools.clone()?;
    let key = format!("{}-{}-{:x}", row.id, row.mtime, audio::mask(&tracks));
    let out = state.audio_dir.join(format!("{key}.m4a"));

    if !out.is_file() {
        if state.mixer.is_current(&key) {
            // Already mixing this clip: wait for that job.
            while !out.is_file() {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                if !state.mixer.is_current(&key) && !out.is_file() {
                    return Err(CANCELLED.into());
                }
            }
        } else {
            let (input, target, t) = (PathBuf::from(&row.path), out.clone(), tracks.clone());
            let job = tokio::spawn(async move { audio::mix(&tools.ffmpeg, &input, &t, &target).await.map_err(|e| e.to_string()) });
            if let Some((_, old)) = state.mixer.current.lock().unwrap().replace((key.clone(), job.abort_handle())) {
                old.abort();
            }
            let result = job.await;
            {
                let mut cur = state.mixer.current.lock().unwrap();
                if matches!(cur.as_ref(), Some((k, _)) if *k == key) {
                    *cur = None;
                }
            }
            match result {
                Ok(Ok(())) => prune(&state.audio_dir),
                Ok(Err(e)) => return Err(format!("Mixing audio tracks failed: {e}")),
                Err(_) => return Err(CANCELLED.into()),
            }
        }
    }
    Ok(AudioInfo {
        mode: "mixed",
        url: Some(format!("http://audio.localhost/{key}")),
        track_count,
        playing: tracks.iter().map(|t| t + 1).collect(),
    })
}

/// Delete the oldest mixes when the cache grows past CACHE_LIMIT.
fn prune(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.0);
    for (_, len, path) in files {
        if total <= CACHE_LIMIT {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

fn status(code: StatusCode) -> Response<Vec<u8>> {
    Response::builder().status(code).body(Vec::new()).expect("valid response")
}

pub fn protocol<R: Runtime>(ctx: UriSchemeContext<'_, R>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let app = ctx.app_handle().clone();
    let key = request.uri().path().trim_start_matches('/').to_string();
    let range = request.headers().get("range").and_then(|v| v.to_str().ok()).map(String::from);
    tauri::async_runtime::spawn(async move {
        // Keys look like "123-1763494883000-1f"; nothing else is served.
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            responder.respond(status(StatusCode::BAD_REQUEST));
            return;
        }
        let path = app.state::<AppState>().audio_dir.join(format!("{key}.m4a"));
        let Ok(data) = tokio::fs::read(&path).await else {
            responder.respond(status(StatusCode::NOT_FOUND));
            return;
        };
        let len = data.len() as u64;
        let (start, end) = match parse_range(range.as_deref(), len) {
            RangeReq::Full => (0, len.saturating_sub(1)),
            RangeReq::Bytes(s, e) => (s, e),
            RangeReq::Unsatisfiable => {
                responder.respond(
                    Response::builder()
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header("Content-Range", format!("bytes */{len}"))
                        .body(Vec::new())
                        .expect("valid response"),
                );
                return;
            }
        };
        let body = data[start as usize..=end as usize].to_vec();
        responder.respond(
            Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header("Content-Type", "audio/mp4")
                .header("Accept-Ranges", "bytes")
                .header("Content-Range", format!("bytes {start}-{end}/{len}"))
                .header("Content-Length", body.len().to_string())
                .body(body)
                .expect("valid response"),
        );
    });
}
