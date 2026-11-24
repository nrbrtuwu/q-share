//! Locate ffmpeg and ffprobe: PATH first, then the path from settings.

use std::path::{Path, PathBuf};

use crate::{Error, Result};

#[derive(Debug, Clone)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl Tools {
    pub fn locate(ffmpeg_setting: Option<&Path>, ffprobe_setting: Option<&Path>) -> Result<Self> {
        Ok(Tools {
            ffmpeg: find("ffmpeg", ffmpeg_setting)?,
            ffprobe: find("ffprobe", ffprobe_setting)?,
        })
    }
}

/// Find `name` on PATH, then at `setting` (a file, or a folder containing it).
pub fn find(name: &str, setting: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = find_on_path(name) {
        return Ok(p);
    }
    if let Some(s) = setting.filter(|s| !s.as_os_str().is_empty()) {
        if s.is_file() {
            return Ok(s.to_path_buf());
        }
        let candidate = s.join(exe_name(name));
        if candidate.is_file() {
            return Ok(candidate);
        }
        return Err(Error::ToolMissing(format!("{name} (not on PATH, and not at {})", s.display())));
    }
    Err(Error::ToolMissing(name.to_string()))
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exe = exe_name(name);
    std::env::split_paths(&path)
        .map(|dir| dir.join(&exe))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_tool_has_clear_message() {
        let err = find("definitely-not-a-real-tool-qshare", None).unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
    }

    #[test]
    fn uses_setting_folder() {
        let dir = std::env::temp_dir().join("qshare-tools-test");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(exe_name("qshare-fake-tool"));
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(find("qshare-fake-tool", Some(&dir)).unwrap(), exe);
        assert_eq!(find("qshare-fake-tool", Some(&exe)).unwrap(), exe);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
