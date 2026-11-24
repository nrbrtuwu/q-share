//! Folder change notifications. SMB notifications are unreliable, so callers
//! also poll network folders (see [`is_network_path`]).

use std::path::{Path, PathBuf};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

/// True for UNC paths and mapped network drives.
pub fn is_network_path(p: &Path) -> bool {
    let s = p.to_string_lossy();
    if s.starts_with(r"\\") || s.starts_with("//") {
        return true;
    }
    #[cfg(windows)]
    {
        let bytes = s.as_bytes();
        if bytes.len() >= 2 && bytes[1] == b':' {
            use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
            const DRIVE_REMOTE: u32 = 4;
            let root: Vec<u16> = format!("{}:\\", bytes[0] as char).encode_utf16().chain(Some(0)).collect();
            // SAFETY: root is a valid NUL-terminated UTF-16 string.
            let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
            return kind == DRIVE_REMOTE;
        }
    }
    false
}

pub struct FolderWatcher {
    _watcher: RecommendedWatcher,
}

impl FolderWatcher {
    /// Watch each root recursively. `on_change(index)` gets the index of the
    /// root that changed. Returns the watcher plus (index, error) for roots
    /// that could not be watched; poll those.
    pub fn start(
        roots: Vec<PathBuf>,
        on_change: impl Fn(usize) + Send + 'static,
    ) -> notify::Result<(Self, Vec<(usize, String)>)> {
        let cb_roots = roots.clone();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(ev) = res else { return };
            let mut hit = vec![false; cb_roots.len()];
            for p in &ev.paths {
                for (i, root) in cb_roots.iter().enumerate() {
                    if p.starts_with(root) {
                        hit[i] = true;
                    }
                }
            }
            for (i, h) in hit.into_iter().enumerate() {
                if h {
                    on_change(i);
                }
            }
        })?;
        let mut errors = Vec::new();
        for (i, root) in roots.iter().enumerate() {
            if let Err(e) = watcher.watch(root, RecursiveMode::Recursive) {
                errors.push((i, e.to_string()));
            }
        }
        Ok((FolderWatcher { _watcher: watcher }, errors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_unc_paths() {
        assert!(is_network_path(Path::new(r"\\server\share\Clips")));
        assert!(!is_network_path(Path::new(r"relative\path")));
    }
}
