//! Multi-track audio for the player: mix the tracks chosen in settings into a
//! small cached AAC file, served by `audio://` (http://audio.localhost/{key}).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use qshare_core::media::audio::{self, AudioPlan};
use qshare_core::range::{parse_range, RangeReq};
use serde::Serialize;
use tauri::http::{Request, Response, StatusCode};
use tauri::{AppHandle, Manager, Runtime, UriSchemeContext, UriSchemeResponder};
use tokio::sync::OnceCell;

use crate::commands::ensure_probed;
use crate::state::AppState;

/// Mixed tracks are small (about 1.4 MB per minute); keep up to 1 GB.
const CACHE_LIMIT: u64 = 1 << 30;

type MixCell = Arc<OnceCell<Result<PathBuf, String>>>;

#[derive(Default)]
pub struct Mixer {
    jobs: tokio::sync::Mutex<HashMap<String, MixCell>>,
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
        let cell = {
            let mut jobs = state.mixer.jobs.lock().await;
            jobs.entry(key.clone()).or_default().clone()
        };
        let (input, target, t) = (PathBuf::from(&row.path), out.clone(), tracks.clone());
        let result = cell
            .get_or_init(|| async move {
                audio::mix(&tools.ffmpeg, &input, &t, &target).await.map(|_| target).map_err(|e| e.to_string())
            })
            .await
            .clone();
        state.mixer.jobs.lock().await.remove(&key);
        result.map_err(|e| format!("Mixing audio tracks failed: {e}"))?;
        prune(&state.audio_dir);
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
