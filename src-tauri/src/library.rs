//! Keeps the cache in step with the clip folders: scans at startup, on file
//! system notifications, and by polling (every 10 s for network folders,
//! every 3 s while a clip is still growing, every 60 s otherwise).

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use qshare_core::db::{ClipRow, ClipState};
use qshare_core::scan::scan_folder;
use qshare_core::watch::{is_network_path, FolderWatcher};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;
use tokio::time::{sleep_until, Instant};

use crate::state::{AppState, RescanMsg};

/// A clip must keep the same size and modified time this long before it is probed.
const SETTLE_MS: i64 = 3_000;
const POLL_NETWORK: Duration = Duration::from_secs(10);
const POLL_LOCAL: Duration = Duration::from_secs(60);
const POLL_SETTLING: Duration = Duration::from_secs(3);
const DEBOUNCE: Duration = Duration::from_millis(800);

#[derive(Clone, Serialize)]
pub struct ClipsEvent {
    pub upsert: Vec<ClipRow>,
    pub removed: Vec<i64>,
}

#[derive(Clone, Serialize)]
struct FolderEvent {
    index: usize,
    error: Option<String>,
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Queue probe/thumbnail work for rows that need it.
pub fn enqueue_work(state: &AppState, rows: &[ClipRow]) {
    let thumbs = state.settings.ui.thumbnails;
    for r in rows {
        let needs_probe = r.state == ClipState::Pending;
        let needs_thumb = thumbs && r.state == ClipState::Probed && !r.thumb && !r.thumb_failed;
        if needs_probe || needs_thumb {
            state.queue.push(r.id, r.mtime);
        } else {
            state.queue.remove(r.id);
        }
    }
}

pub fn start(app: AppHandle, rx: mpsc::UnboundedReceiver<RescanMsg>) {
    tauri::async_runtime::spawn(run(app, rx));
}

async fn run(app: AppHandle, mut rx: mpsc::UnboundedReceiver<RescanMsg>) {
    let state = app.state::<AppState>();
    let roots: Vec<PathBuf> = state.settings.folders.iter().map(|f| f.windows_path.clone()).collect();
    let root_keys: Vec<String> = roots.iter().map(|r| r.to_string_lossy().into_owned()).collect();

    // Forget folders that were removed from settings; queue leftover work.
    {
        let removed = state.db.lock().unwrap().retain_roots(&root_keys).unwrap_or_default();
        if !removed.is_empty() {
            let _ = app.emit("clips", ClipsEvent { upsert: vec![], removed });
        }
        let rows = state.db.lock().unwrap().all().unwrap_or_default();
        enqueue_work(&state, &rows);
    }
    if roots.is_empty() {
        return;
    }

    let tx = state.rescan_tx.clone();
    let _watcher = match FolderWatcher::start(roots.clone(), move |i| {
        let _ = tx.send(Some(i));
    }) {
        Ok((w, _errors)) => Some(w), // Unwatchable folders are still polled.
        Err(_) => None,
    };
    let network: Vec<bool> = roots.iter().map(|r| is_network_path(r)).collect();
    let mut due: Vec<Instant> = vec![Instant::now(); roots.len()];

    loop {
        let next = *due.iter().min().expect("at least one root");
        tokio::select! {
            msg = rx.recv() => match msg {
                Some(Some(i)) if i < due.len() => due[i] = due[i].min(Instant::now() + DEBOUNCE),
                Some(_) => due.iter_mut().for_each(|d| *d = Instant::now()),
                None => break,
            },
            _ = sleep_until(next) => {}
        }
        let now = Instant::now();
        for i in 0..roots.len() {
            if due[i] > now {
                continue;
            }
            let settling = scan_root(&app, i, &roots[i], &root_keys[i]).await;
            let wait = if settling > 0 {
                POLL_SETTLING
            } else if network[i] {
                POLL_NETWORK
            } else {
                POLL_LOCAL
            };
            due[i] = Instant::now() + wait;
        }
    }
}

/// Scan one folder and sync it into the cache. Returns how many clips are settling.
async fn scan_root(app: &AppHandle, index: usize, root: &PathBuf, key: &str) -> usize {
    let state = app.state::<AppState>();
    let dir = root.clone();
    let found = tauri::async_runtime::spawn_blocking(move || scan_folder(&dir)).await;
    let found = match found {
        Ok(Ok(f)) => f,
        Ok(Err(e)) => {
            set_folder_error(app, index, Some(format!("Cannot read {}: {e}", root.display())));
            return 0;
        }
        Err(e) => {
            set_folder_error(app, index, Some(format!("Scan of {} failed: {e}", root.display())));
            return 0;
        }
    };
    set_folder_error(app, index, None);

    let result = state.db.lock().unwrap().sync_root(key, &found, now_ms(), SETTLE_MS);
    match result {
        Ok(r) => {
            for id in &r.removed {
                state.queue.remove(*id);
            }
            enqueue_work(&state, &r.changed);
            if !r.changed.is_empty() || !r.removed.is_empty() {
                let _ = app.emit("clips", ClipsEvent { upsert: r.changed, removed: r.removed });
            }
            r.settling
        }
        Err(e) => {
            set_folder_error(app, index, Some(e.to_string()));
            0
        }
    }
}

fn set_folder_error(app: &AppHandle, index: usize, error: Option<String>) {
    let state = app.state::<AppState>();
    let mut errs = state.folder_errors.lock().unwrap();
    if errs.get(index) != Some(&error) {
        if let Some(slot) = errs.get_mut(index) {
            *slot = error.clone();
        }
        let _ = app.emit("folder", FolderEvent { index, error });
    }
}
