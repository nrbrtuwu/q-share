//! Map Windows clip paths to File Browser paths.
//!
//! A mapping pairs a Windows folder (`Y:\Kilppek\OBS Clips` or
//! `\\server\share\Clips`) with the path File Browser shows for the same
//! folder inside the user's scope (`/Kilppek/OBS Clips`).

use std::path::{Component, Path, PathBuf, Prefix};

use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderMapping {
    pub windows_root: PathBuf,
    /// Always starts with '/', never ends with '/' (except the root "/").
    pub server_root: String,
}

impl FolderMapping {
    pub fn new(windows_root: impl Into<PathBuf>, server_root: &str) -> Result<Self> {
        Ok(FolderMapping {
            windows_root: windows_root.into(),
            server_root: normalize_server_path(server_root)?,
        })
    }

    /// Map a file or folder below `windows_root` to its File Browser path.
    pub fn to_server(&self, windows_path: &Path) -> Result<String> {
        let rel = relative_components(&self.windows_root, windows_path).ok_or_else(|| {
            Error::Mapping(format!(
                "{} is not inside the clip folder {}.",
                windows_path.display(),
                self.windows_root.display()
            ))
        })?;
        Ok(join_server(&self.server_root, &rel))
    }

    /// Map a File Browser path back to Windows, the reverse of [`to_server`].
    pub fn to_windows(&self, server_path: &str) -> Result<PathBuf> {
        let norm = normalize_server_path(server_path)?;
        let root = &self.server_root;
        let rest = if root == "/" {
            norm.trim_start_matches('/')
        } else if norm.eq_ignore_ascii_case(root) {
            ""
        } else {
            let prefix = format!("{root}/");
            if norm.len() >= prefix.len() && norm[..prefix.len()].eq_ignore_ascii_case(&prefix) {
                &norm[prefix.len()..]
            } else {
                return Err(Error::Mapping(format!("{server_path} is not inside {root}.")));
            }
        };
        let mut out = self.windows_root.clone();
        for seg in rest.split('/').filter(|s| !s.is_empty()) {
            out.push(seg);
        }
        Ok(out)
    }
}

/// "OBS Clips/" -> "/OBS Clips"; "\\a\\b" -> "/a/b"; rejects "..".
pub fn normalize_server_path(p: &str) -> Result<String> {
    let p = p.trim().replace('\\', "/");
    let mut parts = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => return Err(Error::Mapping(format!("File Browser path \"{p}\" must not contain \"..\"."))),
            s => parts.push(s),
        }
    }
    Ok(format!("/{}", parts.join("/")))
}

fn join_server(root: &str, rel: &[String]) -> String {
    if rel.is_empty() {
        return root.to_string();
    }
    let base = root.trim_end_matches('/');
    format!("{}/{}", base, rel.join("/"))
}

/// Windows paths compare case-insensitively. Returns the components of `path`
/// below `root`, or None when `path` is outside `root` or uses "..".
fn relative_components(root: &Path, path: &Path) -> Option<Vec<String>> {
    let root_c = canonical_components(root)?;
    let path_c = canonical_components(path)?;
    if path_c.len() < root_c.len() {
        return None;
    }
    for (a, b) in root_c.iter().zip(path_c.iter()) {
        if !eq_ignore_case(a, b) {
            return None;
        }
    }
    Some(path_c[root_c.len()..].to_vec())
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Split a path into comparable parts: a prefix token ("Y:" or "\\server\share")
/// followed by normal components. Works on any host OS by also splitting on '\'.
fn canonical_components(p: &Path) -> Option<Vec<String>> {
    let s = p.to_string_lossy().replace('/', "\\");
    let path = Path::new(&s);
    let mut out = Vec::new();
    for c in path.components() {
        match c {
            Component::Prefix(pre) => out.push(prefix_token(pre.kind())),
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => return None,
            Component::Normal(n) => {
                // On non-Windows hosts the whole string is one component; split it.
                for part in n.to_string_lossy().split('\\').filter(|x| !x.is_empty()) {
                    if part == ".." {
                        return None;
                    }
                    if part != "." {
                        out.push(part.to_string());
                    }
                }
            }
        }
    }
    Some(out)
}

fn prefix_token(kind: Prefix<'_>) -> String {
    match kind {
        Prefix::Disk(d) | Prefix::VerbatimDisk(d) => format!("{}:", (d as char).to_ascii_uppercase()),
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            format!("\\\\{}\\{}", server.to_string_lossy(), share.to_string_lossy())
        }
        Prefix::Verbatim(v) => v.to_string_lossy().to_string(),
        Prefix::DeviceNS(v) => v.to_string_lossy().to_string(),
    }
}

/// Possible File Browser paths for a Windows folder, most specific first.
/// `Y:\Kilppek\OBS Clips` -> ["/Kilppek/OBS Clips", "/OBS Clips", "/"].
/// The caller tries each by asking File Browser for a known file.
pub fn server_root_candidates(windows_root: &Path) -> Vec<String> {
    let comps = canonical_components(windows_root).unwrap_or_default();
    let names: Vec<&String> = comps
        .iter()
        .filter(|c| !c.ends_with(':') && !c.starts_with("\\\\"))
        .collect();
    let mut out = Vec::new();
    for i in 0..names.len() {
        let joined: Vec<&str> = names[i..].iter().map(|s| s.as_str()).collect();
        out.push(format!("/{}", joined.join("/")));
    }
    out.push("/".to_string());
    out
}

/// Find the File Browser path of a Windows clip folder: take the newest clip,
/// ask File Browser for it under each candidate root, and keep the root
/// where the file exists with the same size.
pub async fn detect_server_root(server: &dyn crate::server::FileServer, windows_root: &Path) -> Result<String> {
    let root = windows_root.to_path_buf();
    let found = tokio::task::spawn_blocking(move || crate::scan::scan_folder(&root))
        .await
        .map_err(|e| Error::other(e.to_string()))?
        .map_err(|e| Error::Mapping(format!("Cannot read {}: {e}", windows_root.display())))?;
    let clip = found
        .iter()
        .max_by_key(|f| f.mtime_ms)
        .ok_or_else(|| Error::Mapping(format!("No clips in {} to test with.", windows_root.display())))?;
    let rel = relative_components(windows_root, &clip.path)
        .ok_or_else(|| Error::Mapping("Clip is outside the folder.".into()))?
        .join("/");
    for candidate_root in server_root_candidates(windows_root) {
        let candidate = join_server(&candidate_root, &[rel.clone()]);
        if let Ok(r) = server.stat(&candidate).await {
            if !r.is_dir && r.size == clip.size {
                return Ok(candidate_root);
            }
        }
    }
    Err(Error::Mapping(
        "File Browser does not show this folder. Make sure File Browser can see it, or type its File Browser path.".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(win: &str, srv: &str) -> FolderMapping {
        FolderMapping::new(win, srv).unwrap()
    }

    #[test]
    fn maps_drive_letter_paths() {
        let map = m(r"Y:\Kilppek\OBS Clips", "/Kilppek/OBS Clips");
        assert_eq!(
            map.to_server(Path::new(r"Y:\Kilppek\OBS Clips\Replay 2026-11-18 20-41-18.mp4")).unwrap(),
            "/Kilppek/OBS Clips/Replay 2026-11-18 20-41-18.mp4"
        );
        assert_eq!(
            map.to_server(Path::new(r"Y:\Kilppek\OBS Clips\Game\clip.mkv")).unwrap(),
            "/Kilppek/OBS Clips/Game/clip.mkv"
        );
        assert_eq!(map.to_server(Path::new(r"Y:\Kilppek\OBS Clips")).unwrap(), "/Kilppek/OBS Clips");
    }

    #[test]
    fn is_case_insensitive_and_accepts_forward_slashes() {
        let map = m(r"y:\kilppek\obs clips\", "/Kilppek/OBS Clips/");
        assert_eq!(
            map.to_server(Path::new("Y:/Kilppek/OBS Clips/a.mp4")).unwrap(),
            "/Kilppek/OBS Clips/a.mp4"
        );
    }

    #[test]
    fn maps_unc_paths() {
        let map = m(r"\\100.64.0.100\nrbrt\Kilppek", "/");
        assert_eq!(
            map.to_server(Path::new(r"\\100.64.0.100\nrbrt\Kilppek\x\y.mp4")).unwrap(),
            "/x/y.mp4"
        );
        assert!(map.to_server(Path::new(r"\\other\nrbrt\Kilppek\y.mp4")).is_err());
    }

    #[test]
    fn rejects_outside_and_parent_dirs() {
        let map = m(r"Y:\Clips", "/Clips");
        assert!(map.to_server(Path::new(r"Y:\Other\a.mp4")).is_err());
        assert!(map.to_server(Path::new(r"Z:\Clips\a.mp4")).is_err());
        assert!(map.to_server(Path::new(r"Y:\Clips\..\secret.txt")).is_err());
        assert!(map.to_server(Path::new(r"Y:\ClipsX\a.mp4")).is_err());
        assert!(FolderMapping::new(r"Y:\Clips", "/a/../b").is_err());
    }

    #[test]
    fn maps_back_to_windows() {
        let map = m(r"Y:\Kilppek\OBS Clips", "/Kilppek/OBS Clips");
        assert_eq!(
            map.to_windows("/Kilppek/OBS Clips/clipshare/ab12/index.html").unwrap(),
            PathBuf::from(r"Y:\Kilppek\OBS Clips").join("clipshare").join("ab12").join("index.html")
        );
        assert!(map.to_windows("/Elsewhere/a.mp4").is_err());
        let root = m(r"Y:\", "/");
        assert_eq!(root.to_windows("/a/b.mp4").unwrap(), PathBuf::from(r"Y:\").join("a").join("b.mp4"));
    }

    #[test]
    fn normalizes_server_paths() {
        assert_eq!(normalize_server_path("OBS Clips/").unwrap(), "/OBS Clips");
        assert_eq!(normalize_server_path("").unwrap(), "/");
        assert_eq!(normalize_server_path(r"\a\.\b").unwrap(), "/a/b");
    }

    #[test]
    fn lists_candidates() {
        assert_eq!(
            server_root_candidates(Path::new(r"Y:\Kilppek\OBS Clips")),
            vec!["/Kilppek/OBS Clips", "/OBS Clips", "/"]
        );
        assert_eq!(
            server_root_candidates(Path::new(r"\\nas\share\Clips")),
            vec!["/Clips", "/"]
        );
    }
}
