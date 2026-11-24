//! ffprobe and thumbnail work, at most 3 processes at once, rows on screen first.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;

use qshare_core::db::ClipState;
use qshare_core::media::{probe, thumb};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Notify;

use crate::library::{enqueue_work, ClipsEvent};
use crate::state::AppState;

const WORKERS: usize = 3;
/// Tiles show thumbnails 176 px wide; 320 px stays sharp up to 180 % scaling.
pub const THUMB_WIDTH: u32 = 320;

#[derive(Default)]
struct Inner {
    /// id -> modified time (newest clips go first after visible ones).
    jobs: HashMap<i64, i64>,
    visible: Vec<i64>,
    in_flight: HashSet<i64>,
}

#[derive(Default)]
pub struct Queue {
    inner: Mutex<Inner>,
    notify: Notify,
}

impl Queue {
    pub fn push(&self, id: i64, mtime: i64) {
        self.inner.lock().unwrap().jobs.insert(id, mtime);
        self.notify.notify_one();
    }

    pub fn remove(&self, id: i64) {
        self.inner.lock().unwrap().jobs.remove(&id);
    }

    pub fn set_visible(&self, ids: Vec<i64>) {
        self.inner.lock().unwrap().visible = ids;
    }

    fn try_take(&self) -> Option<i64> {
        let mut g = self.inner.lock().unwrap();
        let pick = g
            .visible
            .iter()
            .copied()
            .find(|id| g.jobs.contains_key(id) && !g.in_flight.contains(id))
            .or_else(|| {
                g.jobs
                    .iter()
                    .filter(|(id, _)| !g.in_flight.contains(id))
                    .max_by_key(|(_, mtime)| **mtime)
                    .map(|(id, _)| *id)
            })?;
        g.jobs.remove(&pick);
        g.in_flight.insert(pick);
        Some(pick)
    }

    async fn next(&self) -> i64 {
        loop {
            if let Some(id) = self.try_take() {
                return id;
            }
            self.notify.notified().await;
        }
    }

    fn done(&self, id: i64) {
        self.inner.lock().unwrap().in_flight.remove(&id);
    }
}

pub fn start(app: AppHandle) {
    let state = app.state::<AppState>();
    if state.tools.is_err() {
        return; // Status bar shows the missing-tool error; rows stay unprobed.
    }
    for _ in 0..WORKERS {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                let id = app.state::<AppState>().queue.next().await;
                work(&app, id).await;
                app.state::<AppState>().queue.done(id);
            }
        });
    }
}

async fn work(app: &AppHandle, id: i64) {
    let state = app.state::<AppState>();
    let Ok(tools) = state.tools.clone() else { return };
    let Ok(Some(row)) = state.db.lock().unwrap().get(id) else { return };
    let path = Path::new(&row.path).to_path_buf();

    if row.state == ClipState::Pending {
        let result = probe::probe(&tools.ffprobe, &path).await;
        let db = state.db.lock().unwrap();
        let _ = match result {
            Ok(info) if info.video_codec.is_some() => db.set_probe(id, row.size, row.mtime, &info),
            Ok(_) => db.set_error(id, row.size, row.mtime, "No video stream in this file."),
            Err(e) => db.set_error(id, row.size, row.mtime, &e.to_string()),
        };
    }

    let Ok(Some(row)) = state.db.lock().unwrap().get(id) else { return };
    emit_row(app, &row);

    if state.settings.ui.thumbnails && row.state == ClipState::Probed && !row.thumb && !row.thumb_failed {
        let out = state.thumbs_dir.join(format!("{}-{}.jpg", row.id, row.mtime));
        let dur = row.duration.unwrap_or(0.0);
        let made = thumb::extract_thumb(&tools.ffmpeg, &path, dur, THUMB_WIDTH, &out).await.is_ok();
        let stored = out.to_string_lossy().into_owned();
        let _ = state.db.lock().unwrap().set_thumb(id, row.mtime, if made { &stored } else { "" });
        if let Ok(Some(row)) = state.db.lock().unwrap().get(id) {
            emit_row(app, &row);
            // If the file changed meanwhile, queue it again.
            enqueue_work(&state, std::slice::from_ref(&row));
        }
    }
}

fn emit_row(app: &AppHandle, row: &qshare_core::db::ClipRow) {
    let _ = app.emit("clips", ClipsEvent { upsert: vec![row.clone()], removed: vec![] });
}
