//! SQLite cache: clip metadata (keyed by path, size and modified time) and,
//! from step 4, share history.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;

use crate::media::probe::ProbeInfo;
use crate::scan::FoundFile;
use crate::{Error, Result};

/// A clip's lifecycle in the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipState {
    /// Size or modified time changed recently; maybe still recording.
    Settling = 0,
    /// Stable, waiting for ffprobe.
    Pending = 1,
    Probed = 2,
    Error = 3,
}

impl ClipState {
    fn from_i64(v: i64) -> Self {
        match v {
            1 => ClipState::Pending,
            2 => ClipState::Probed,
            3 => ClipState::Error,
            _ => ClipState::Settling,
        }
    }
}

/// One table row, as the UI sees it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClipRow {
    pub id: i64,
    pub path: String,
    pub root: String,
    pub name: String,
    pub game: Option<String>,
    pub size: i64,
    pub mtime: i64,
    pub state: ClipState,
    pub container: Option<String>,
    pub video_codec: Option<String>,
    pub pix_fmt: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub fps: Option<f64>,
    pub duration: Option<f64>,
    pub bit_rate: Option<i64>,
    pub audio_codecs: Option<String>,
    pub error: Option<String>,
    /// True when a thumbnail file exists.
    pub thumb: bool,
    /// True when thumbnail generation failed; no retry until the file changes.
    pub thumb_failed: bool,
}

/// One entry in the share history.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShareEntry {
    pub hash: String,
    pub clip_path: String,
    pub clip_name: String,
    pub title: String,
    pub url: String,
    /// Unix seconds; 0 = never expires.
    pub expire: i64,
    /// Unix seconds.
    pub created: i64,
    /// Discord copy that was shared instead of the original, if any.
    pub copy_path: Option<String>,
}

#[derive(Debug, Default)]
pub struct SyncResult {
    pub changed: Vec<ClipRow>,
    pub removed: Vec<i64>,
    /// Clips in this root still settling after the sync.
    pub settling: usize,
}

pub struct Db {
    conn: Connection,
}

const SCHEMA_V1: &str = "
CREATE TABLE clips (
    id           INTEGER PRIMARY KEY,
    path         TEXT NOT NULL UNIQUE,
    root         TEXT NOT NULL,
    name         TEXT NOT NULL,
    game         TEXT,
    size         INTEGER NOT NULL,
    mtime        INTEGER NOT NULL,
    state        INTEGER NOT NULL DEFAULT 0,
    changed_at   INTEGER NOT NULL,
    container    TEXT,
    video_codec  TEXT,
    pix_fmt      TEXT,
    width        INTEGER,
    height       INTEGER,
    fps          REAL,
    duration     REAL,
    bit_rate     INTEGER,
    audio_codecs TEXT,
    error        TEXT,
    thumb        TEXT
);
CREATE INDEX clips_root ON clips(root);
";

const COLUMNS: &str = "id, path, root, name, game, size, mtime, state, container, video_codec, pix_fmt, \
     width, height, fps, duration, bit_rate, audio_codecs, error, thumb";

fn row_from(r: &Row<'_>) -> rusqlite::Result<ClipRow> {
    let thumb: Option<String> = r.get(18)?;
    Ok(ClipRow {
        id: r.get(0)?,
        path: r.get(1)?,
        root: r.get(2)?,
        name: r.get(3)?,
        game: r.get(4)?,
        size: r.get(5)?,
        mtime: r.get(6)?,
        state: ClipState::from_i64(r.get(7)?),
        container: r.get(8)?,
        video_codec: r.get(9)?,
        pix_fmt: r.get(10)?,
        width: r.get(11)?,
        height: r.get(12)?,
        fps: r.get(13)?,
        duration: r.get(14)?,
        bit_rate: r.get(15)?,
        audio_codecs: r.get(16)?,
        error: r.get(17)?,
        thumb: thumb.as_deref().map(|t| !t.is_empty()).unwrap_or(false),
        thumb_failed: thumb.as_deref() == Some(""),
    })
}

fn db_err(e: rusqlite::Error) -> Error {
    Error::other(format!("Cache database: {e}"))
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path).map_err(db_err)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().map_err(db_err)?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL").map_err(db_err)?;
        conn.pragma_update(None, "synchronous", "NORMAL").map_err(db_err)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(db_err)?;
        if version < 1 {
            conn.execute_batch(SCHEMA_V1).map_err(db_err)?;
            conn.pragma_update(None, "user_version", 1).map_err(db_err)?;
        }
        if version < 2 {
            // v2: larger thumbnails for the icon grid; make them again.
            conn.execute("UPDATE clips SET thumb = NULL", []).map_err(db_err)?;
            conn.pragma_update(None, "user_version", 2).map_err(db_err)?;
        }
        if version < 3 {
            // v3: share history.
            conn.execute_batch(
                "CREATE TABLE shares (
                    hash      TEXT PRIMARY KEY,
                    clip_path TEXT NOT NULL,
                    clip_name TEXT NOT NULL,
                    title     TEXT NOT NULL,
                    url       TEXT NOT NULL,
                    expire    INTEGER NOT NULL,
                    created   INTEGER NOT NULL
                );
                CREATE INDEX shares_clip ON shares(clip_path);",
            )
            .map_err(db_err)?;
            conn.pragma_update(None, "user_version", 3).map_err(db_err)?;
        }
        if version < 4 {
            // v4: Discord copies, deleted when their link expires.
            conn.execute("ALTER TABLE shares ADD COLUMN copy_path TEXT", []).map_err(db_err)?;
            conn.pragma_update(None, "user_version", 4).map_err(db_err)?;
        }
        Ok(Db { conn })
    }

    pub fn all(&self) -> Result<Vec<ClipRow>> {
        let mut st = self.conn.prepare(&format!("SELECT {COLUMNS} FROM clips")).map_err(db_err)?;
        let rows = st.query_map([], row_from).map_err(db_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db_err)
    }

    pub fn get(&self, id: i64) -> Result<Option<ClipRow>> {
        self.conn
            .query_row(&format!("SELECT {COLUMNS} FROM clips WHERE id = ?1"), [id], row_from)
            .optional()
            .map_err(db_err)
    }

    /// Thumbnail file path, if one was made.
    pub fn thumb_path(&self, id: i64) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT thumb FROM clips WHERE id = ?1", [id], |r| r.get::<_, Option<String>>(0))
            .optional()
            .map(|o| o.flatten().filter(|s| !s.is_empty()))
            .map_err(db_err)
    }

    /// Bring the cache in line with a fresh scan of one root.
    /// New or changed files start as Settling; unchanged files become Pending
    /// once they have not changed for `settle_ms`.
    pub fn sync_root(&mut self, root: &str, found: &[FoundFile], now_ms: i64, settle_ms: i64) -> Result<SyncResult> {
        let tx = self.conn.transaction().map_err(db_err)?;
        let mut existing: HashMap<String, (i64, i64, i64, i64, i64)> = HashMap::new();
        {
            let mut st = tx
                .prepare("SELECT path, id, size, mtime, state, changed_at FROM clips WHERE root = ?1")
                .map_err(db_err)?;
            let rows = st
                .query_map([root], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))))
                .map_err(db_err)?;
            for row in rows {
                let (p, v) = row.map_err(db_err)?;
                existing.insert(p, v);
            }
        }

        let mut changed_ids = Vec::new();
        let mut settling = 0usize;
        for f in found {
            let path = f.path.to_string_lossy().into_owned();
            let name = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let size = f.size as i64;
            match existing.remove(&path) {
                None => {
                    tx.execute(
                        "INSERT INTO clips (path, root, name, game, size, mtime, state, changed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
                        params![path, root, name, f.game, size, f.mtime_ms, now_ms],
                    )
                    .map_err(db_err)?;
                    changed_ids.push(tx.last_insert_rowid());
                    settling += 1;
                }
                Some((id, old_size, old_mtime, state, changed_at)) => {
                    if old_size != size || old_mtime != f.mtime_ms {
                        // Content changed: forget metadata and thumbnail, settle again.
                        tx.execute(
                            "UPDATE clips SET size = ?2, mtime = ?3, game = ?4, state = 0, changed_at = ?5, container = NULL, \
                             video_codec = NULL, pix_fmt = NULL, width = NULL, height = NULL, fps = NULL, duration = NULL, \
                             bit_rate = NULL, audio_codecs = NULL, error = NULL, thumb = NULL WHERE id = ?1",
                            params![id, size, f.mtime_ms, f.game, now_ms],
                        )
                        .map_err(db_err)?;
                        changed_ids.push(id);
                        settling += 1;
                    } else if state == ClipState::Settling as i64 {
                        if now_ms - changed_at >= settle_ms {
                            tx.execute("UPDATE clips SET state = 1 WHERE id = ?1", [id]).map_err(db_err)?;
                            changed_ids.push(id);
                        } else {
                            settling += 1;
                        }
                    }
                }
            }
        }

        let removed: Vec<i64> = existing.into_values().map(|v| v.0).collect();
        for id in &removed {
            tx.execute("DELETE FROM clips WHERE id = ?1", [id]).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;

        let mut changed = Vec::with_capacity(changed_ids.len());
        for id in changed_ids {
            if let Some(r) = self.get(id)? {
                changed.push(r);
            }
        }
        Ok(SyncResult { changed, removed, settling })
    }

    /// Drop rows for roots no longer in settings. Returns removed ids.
    pub fn retain_roots(&mut self, roots: &[String]) -> Result<Vec<i64>> {
        let all = self.all()?;
        let gone: Vec<i64> = all.iter().filter(|r| !roots.contains(&r.root)).map(|r| r.id).collect();
        let tx = self.conn.transaction().map_err(db_err)?;
        for id in &gone {
            tx.execute("DELETE FROM clips WHERE id = ?1", [id]).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(gone)
    }

    /// Store probe results, unless the file changed since the probe started.
    pub fn set_probe(&self, id: i64, size: i64, mtime: i64, info: &ProbeInfo) -> Result<bool> {
        let n = self
            .conn
            .execute(
                "UPDATE clips SET state = 2, error = NULL, container = ?4, video_codec = ?5, pix_fmt = ?6, width = ?7, \
                 height = ?8, fps = ?9, duration = ?10, bit_rate = ?11, audio_codecs = ?12 \
                 WHERE id = ?1 AND size = ?2 AND mtime = ?3",
                params![
                    id,
                    size,
                    mtime,
                    info.format_name,
                    info.video_codec,
                    info.pix_fmt,
                    info.width as i64,
                    info.height as i64,
                    info.fps,
                    info.duration,
                    info.bit_rate.map(|b| b as i64),
                    info.audio_codecs.join(","),
                ],
            )
            .map_err(db_err)?;
        Ok(n > 0)
    }

    pub fn set_error(&self, id: i64, size: i64, mtime: i64, message: &str) -> Result<bool> {
        let n = self
            .conn
            .execute(
                "UPDATE clips SET state = 3, error = ?4 WHERE id = ?1 AND size = ?2 AND mtime = ?3",
                params![id, size, mtime, message],
            )
            .map_err(db_err)?;
        Ok(n > 0)
    }

    /// Add or refresh a share in the history.
    pub fn upsert_share(&self, s: &ShareEntry) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO shares (hash, clip_path, clip_name, title, url, expire, created, copy_path)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(hash) DO UPDATE SET clip_path = ?2, clip_name = ?3, title = ?4, url = ?5, expire = ?6, copy_path = ?8",
                params![s.hash, s.clip_path, s.clip_name, s.title, s.url, s.expire, s.created, s.copy_path],
            )
            .map_err(db_err)?;
        Ok(())
    }

    /// Share history, newest first.
    pub fn shares(&self) -> Result<Vec<ShareEntry>> {
        let mut st = self
            .conn
            .prepare("SELECT hash, clip_path, clip_name, title, url, expire, created, copy_path FROM shares ORDER BY created DESC")
            .map_err(db_err)?;
        let rows = st
            .query_map([], |r| {
                Ok(ShareEntry {
                    hash: r.get(0)?,
                    clip_path: r.get(1)?,
                    clip_name: r.get(2)?,
                    title: r.get(3)?,
                    url: r.get(4)?,
                    expire: r.get(5)?,
                    created: r.get(6)?,
                    copy_path: r.get(7)?,
                })
            })
            .map_err(db_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db_err)
    }

    pub fn share(&self, hash: &str) -> Result<Option<ShareEntry>> {
        Ok(self.shares()?.into_iter().find(|s| s.hash == hash))
    }

    /// Shares whose link has expired but whose Discord copy still exists.
    pub fn expired_copies(&self, now_unix: i64) -> Result<Vec<ShareEntry>> {
        Ok(self
            .shares()?
            .into_iter()
            .filter(|s| s.copy_path.is_some() && s.expire != 0 && s.expire <= now_unix)
            .collect())
    }

    /// The copy of this share was deleted.
    pub fn clear_copy(&self, hash: &str) -> Result<()> {
        self.conn.execute("UPDATE shares SET copy_path = NULL WHERE hash = ?1", [hash]).map_err(db_err)?;
        Ok(())
    }

    /// Copy files some share still points at (to spare them from cleanup).
    pub fn copies_in_use(&self) -> Result<Vec<String>> {
        Ok(self.shares()?.into_iter().filter_map(|s| s.copy_path).collect())
    }

    pub fn delete_share(&self, hash: &str) -> Result<()> {
        self.conn.execute("DELETE FROM shares WHERE hash = ?1", [hash]).map_err(db_err)?;
        Ok(())
    }

    /// Record a thumbnail path, or "" when generation failed.
    pub fn set_thumb(&self, id: i64, mtime: i64, thumb: &str) -> Result<bool> {
        let n = self
            .conn
            .execute("UPDATE clips SET thumb = ?3 WHERE id = ?1 AND mtime = ?2", params![id, mtime, thumb])
            .map_err(db_err)?;
        Ok(n > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn f(path: &str, size: u64, mtime: i64) -> FoundFile {
        FoundFile { path: PathBuf::from(path), size, mtime_ms: mtime, game: None }
    }

    fn probe_info() -> ProbeInfo {
        ProbeInfo {
            format_name: "mov,mp4".into(),
            extension: "mp4".into(),
            video_codec: Some("av1".into()),
            pix_fmt: Some("yuv420p".into()),
            width: 1920,
            height: 1080,
            fps: Some(60.0),
            duration: 58.15,
            bit_rate: Some(23_314_664),
            audio_codecs: vec!["aac".into(), "aac".into()],
            size: 100,
        }
    }

    #[test]
    fn new_files_settle_then_become_pending() {
        let mut db = Db::open_in_memory().unwrap();
        let r = db.sync_root("Y:\\C", &[f("Y:\\C\\a.mp4", 100, 1)], 1_000, 3_000).unwrap();
        assert_eq!(r.changed.len(), 1);
        assert_eq!(r.changed[0].state, ClipState::Settling);
        assert_eq!(r.settling, 1);

        // Still within the settle window: no change reported.
        let r = db.sync_root("Y:\\C", &[f("Y:\\C\\a.mp4", 100, 1)], 2_000, 3_000).unwrap();
        assert!(r.changed.is_empty());
        assert_eq!(r.settling, 1);

        let r = db.sync_root("Y:\\C", &[f("Y:\\C\\a.mp4", 100, 1)], 4_500, 3_000).unwrap();
        assert_eq!(r.changed[0].state, ClipState::Pending);
        assert_eq!(r.settling, 0);
    }

    #[test]
    fn growing_file_keeps_settling() {
        let mut db = Db::open_in_memory().unwrap();
        db.sync_root("R", &[f("R\\rec.mp4", 100, 1)], 0, 3_000).unwrap();
        let r = db.sync_root("R", &[f("R\\rec.mp4", 200, 2)], 5_000, 3_000).unwrap();
        assert_eq!(r.changed[0].state, ClipState::Settling);
        assert_eq!(r.changed[0].size, 200);
        let r = db.sync_root("R", &[f("R\\rec.mp4", 200, 2)], 7_000, 3_000).unwrap();
        assert!(r.changed.is_empty(), "only 2 s since last change");
        let r = db.sync_root("R", &[f("R\\rec.mp4", 200, 2)], 8_000, 3_000).unwrap();
        assert_eq!(r.changed[0].state, ClipState::Pending);
    }

    #[test]
    fn caches_probe_by_size_and_mtime() {
        let mut db = Db::open_in_memory().unwrap();
        db.sync_root("R", &[f("R\\a.mp4", 100, 1)], 0, 0).unwrap();
        let r = db.sync_root("R", &[f("R\\a.mp4", 100, 1)], 10, 0).unwrap();
        let id = r.changed[0].id;
        assert!(db.set_probe(id, 100, 1, &probe_info()).unwrap());
        assert!(db.set_thumb(id, 1, "C:\\thumbs\\1.jpg").unwrap());
        let row = db.get(id).unwrap().unwrap();
        assert_eq!(row.state, ClipState::Probed);
        assert_eq!(row.video_codec.as_deref(), Some("av1"));
        assert_eq!(row.audio_codecs.as_deref(), Some("aac,aac"));
        assert!(row.thumb);

        // Same size and mtime: cache survives a rescan.
        let r = db.sync_root("R", &[f("R\\a.mp4", 100, 1)], 20, 0).unwrap();
        assert!(r.changed.is_empty());
        assert_eq!(db.get(id).unwrap().unwrap().state, ClipState::Probed);

        // Probe result for an older version of the file is ignored.
        assert!(!db.set_probe(id, 99, 1, &probe_info()).unwrap());

        // File replaced: metadata and thumbnail are dropped.
        let r = db.sync_root("R", &[f("R\\a.mp4", 300, 5)], 30, 0).unwrap();
        let row = &r.changed[0];
        assert_eq!(row.state, ClipState::Settling);
        assert!(row.video_codec.is_none() && !row.thumb);
        assert_eq!(db.thumb_path(id).unwrap(), None);
    }

    #[test]
    fn removes_deleted_files_and_old_roots() {
        let mut db = Db::open_in_memory().unwrap();
        db.sync_root("A", &[f("A\\1.mp4", 1, 1), f("A\\2.mp4", 1, 1)], 0, 0).unwrap();
        db.sync_root("B", &[f("B\\3.mp4", 1, 1)], 0, 0).unwrap();
        let r = db.sync_root("A", &[f("A\\1.mp4", 1, 1)], 1, 0).unwrap();
        assert_eq!(r.removed.len(), 1);
        assert_eq!(db.all().unwrap().len(), 2);
        let gone = db.retain_roots(&["A".to_string()]).unwrap();
        assert_eq!(gone.len(), 1);
        assert_eq!(db.all().unwrap().len(), 1);
    }

    #[test]
    fn keeps_share_history() {
        let db = Db::open_in_memory().unwrap();
        let mut e = ShareEntry {
            hash: "h1".into(),
            clip_path: r"Y:\C\a.mp4".into(),
            clip_name: "a.mp4".into(),
            title: "Clip · 2026-11-18 20:41".into(),
            url: "https://x/api/public/dl/h1/clip.mp4?inline=true".into(),
            expire: 100,
            created: 10,
            copy_path: None,
        };
        db.upsert_share(&e).unwrap();
        e.expire = 200;
        db.upsert_share(&e).unwrap(); // same hash: updated, not duplicated
        db.upsert_share(&ShareEntry { hash: "h2".into(), created: 20, ..e.clone() }).unwrap();
        let all = db.shares().unwrap();
        assert_eq!(all.iter().map(|s| s.hash.as_str()).collect::<Vec<_>>(), vec!["h2", "h1"]);
        assert_eq!(db.share("h1").unwrap().unwrap().expire, 200);
        db.delete_share("h1").unwrap();
        assert_eq!(db.shares().unwrap().len(), 1);
        assert!(db.share("h1").unwrap().is_none());
    }

    #[test]
    fn finds_expired_copies() {
        let db = Db::open_in_memory().unwrap();
        let base = ShareEntry {
            hash: "a".into(),
            clip_path: "c".into(),
            clip_name: "c".into(),
            title: "t".into(),
            url: "u".into(),
            expire: 100,
            created: 1,
            copy_path: Some(r"Y:\C\.q-share.mp4".into()),
        };
        db.upsert_share(&base).unwrap();
        db.upsert_share(&ShareEntry { hash: "b".into(), expire: 0, copy_path: Some("keep-forever".into()), ..base.clone() }).unwrap();
        db.upsert_share(&ShareEntry { hash: "c".into(), expire: 500, copy_path: Some("still-valid".into()), ..base.clone() }).unwrap();
        db.upsert_share(&ShareEntry { hash: "d".into(), expire: 50, copy_path: None, ..base.clone() }).unwrap();
        let expired: Vec<String> = db.expired_copies(200).unwrap().into_iter().map(|s| s.hash).collect();
        assert_eq!(expired, vec!["a"]);
        db.clear_copy("a").unwrap();
        assert!(db.expired_copies(200).unwrap().is_empty());
        let mut used = db.copies_in_use().unwrap();
        used.sort();
        assert_eq!(used, vec!["keep-forever", "still-valid"]);
    }

    #[test]
    fn records_errors_and_failed_thumbs() {
        let mut db = Db::open_in_memory().unwrap();
        db.sync_root("R", &[f("R\\bad.mkv", 5, 1)], 0, 0).unwrap();
        let id = db.sync_root("R", &[f("R\\bad.mkv", 5, 1)], 1, 0).unwrap().changed[0].id;
        assert!(db.set_error(id, 5, 1, "Invalid data found").unwrap());
        assert!(db.set_thumb(id, 1, "").unwrap());
        let row = db.get(id).unwrap().unwrap();
        assert_eq!(row.state, ClipState::Error);
        assert_eq!(row.error.as_deref(), Some("Invalid data found"));
        assert!(!row.thumb && row.thumb_failed);
    }
}
