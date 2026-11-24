//! Walk a clip folder. Subfolder name = game name.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const VIDEO_EXTS: [&str; 4] = ["mp4", "mov", "mkv", "webm"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFile {
    pub path: PathBuf,
    pub size: u64,
    /// Modified time, milliseconds since the Unix epoch.
    pub mtime_ms: i64,
    /// First subfolder below the root, if the clip is in one.
    pub game: Option<String>,
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .map(|e| {
            let e = e.to_string_lossy().to_ascii_lowercase();
            VIDEO_EXTS.contains(&e.as_str())
        })
        .unwrap_or(false)
}

fn skip_dir(name: &str) -> bool {
    name.starts_with('.')
        || name.eq_ignore_ascii_case("$RECYCLE.BIN")
        || name.eq_ignore_ascii_case("System Volume Information")
}

pub fn mtime_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Recursively list clips below `root`. An unreadable root is an error (folder
/// offline); unreadable subfolders are skipped.
pub fn scan_folder(root: &Path) -> std::io::Result<Vec<FoundFile>> {
    let mut out = Vec::new();
    // (dir, game)
    let mut stack: Vec<(PathBuf, Option<String>)> = vec![(root.to_path_buf(), None)];
    let mut first = true;
    while let Some((dir, game)) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if first => return Err(e),
            Err(_) => continue,
        };
        first = false;
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            if ft.is_dir() {
                if skip_dir(&name) {
                    continue;
                }
                let g = game.clone().or_else(|| Some(name.clone()));
                stack.push((entry.path(), g));
            } else if ft.is_file() {
                let path = entry.path();
                if !is_video(&path) {
                    continue;
                }
                let Ok(meta) = entry.metadata() else { continue };
                out.push(FoundFile { path, size: meta.len(), mtime_ms: mtime_ms(&meta), game: game.clone() });
            }
            // Symlinks and junctions are not followed.
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_subfolders_and_skips_hidden() {
        let root = std::env::temp_dir().join(format!("qshare-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Valorant").join("Ranked")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join("Replay 1.mp4"), b"12345").unwrap();
        std::fs::write(root.join("notes.txt"), b"x").unwrap();
        std::fs::write(root.join("Valorant").join("ace.MKV"), b"1").unwrap();
        std::fs::write(root.join("Valorant").join("Ranked").join("clutch.mov"), b"1").unwrap();
        std::fs::write(root.join("Valorant").join("rec.mp4.part"), b"1").unwrap();
        std::fs::write(root.join(".hidden").join("x.mp4"), b"1").unwrap();

        let found = scan_folder(&root).unwrap();
        let mut names: Vec<(String, Option<String>)> = found
            .iter()
            .map(|f| (f.path.file_name().unwrap().to_string_lossy().into_owned(), f.game.clone()))
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                ("Replay 1.mp4".to_string(), None),
                ("ace.MKV".to_string(), Some("Valorant".to_string())),
                ("clutch.mov".to_string(), Some("Valorant".to_string())),
            ]
        );
        assert_eq!(found.iter().find(|f| f.path.ends_with("Replay 1.mp4")).unwrap().size, 5);
        assert!(found.iter().all(|f| f.mtime_ms > 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_root_is_an_error() {
        assert!(scan_folder(Path::new(r"Z:\definitely\not\here\qshare")).is_err());
    }
}
