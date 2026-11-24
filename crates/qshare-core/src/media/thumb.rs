//! Small JPEG thumbnails for the clip table, stored in the local cache folder.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

use super::no_window;
use crate::{Error, Result};

/// One frame at 25 % of the clip, `width` px wide. Written to `{out}.part`
/// first and renamed, so a half-written file is never shown.
pub async fn extract_thumb(ffmpeg: &Path, input: &Path, duration: f64, width: u32, out: &Path) -> Result<()> {
    let at = if duration > 4.0 { duration * 0.25 } else { 0.0 };
    let mut part = out.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);

    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-ss", &format!("{at:.3}"), "-i"])
        .arg(input)
        .args(["-frames:v", "1", "-an", "-vf", &format!("scale={width}:-2:flags=bilinear")])
        .args(["-q:v", "5", "-f", "image2", "-c:v", "mjpeg"])
        .arg(&part)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    no_window(&mut cmd);
    let out_status = cmd
        .output()
        .await
        .map_err(|e| Error::Tool { tool: "ffmpeg".into(), message: e.to_string() })?;
    if !out_status.status.success() {
        let _ = tokio::fs::remove_file(&part).await;
        let msg = String::from_utf8_lossy(&out_status.stderr).lines().last().unwrap_or("").trim().to_string();
        return Err(Error::Tool {
            tool: "ffmpeg".into(),
            message: if msg.is_empty() { format!("exit code {:?}", out_status.status.code()) } else { msg },
        });
    }
    tokio::fs::rename(&part, out).await?;
    Ok(())
}
