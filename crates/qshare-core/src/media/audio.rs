//! Mix selected audio tracks into one stereo AAC file for the player.
//! Browsers play only the first audio track of a video, so OBS multi-track
//! clips get a separate mixed track that plays in sync with the video.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

use super::no_window;
use crate::{Error, Result};

/// What the player should do for audio, given the tracks the user wants
/// (1-based, from settings) and how many tracks the clip has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioPlan {
    /// The video's own first track is exactly what is wanted.
    Native,
    /// None of the wanted tracks exist in this clip.
    Silent,
    /// Mix these tracks (0-based audio stream indexes).
    Mix(Vec<u32>),
}

pub fn plan(wanted: &[u32], track_count: u32) -> AudioPlan {
    let mut tracks: Vec<u32> = wanted.iter().copied().filter(|t| *t >= 1 && *t <= track_count).map(|t| t - 1).collect();
    tracks.sort_unstable();
    tracks.dedup();
    match tracks.as_slice() {
        [] => AudioPlan::Silent,
        [0] => AudioPlan::Native,
        _ => AudioPlan::Mix(tracks),
    }
}

/// Bit mask of 0-based tracks, used in cache file names.
pub fn mask(tracks: &[u32]) -> u32 {
    tracks.iter().fold(0, |m, t| m | (1 << t))
}

/// ffmpeg filter for the tracks: a single track is mapped as is; several are
/// summed (not averaged, so levels match OBS) with a limiter against clipping.
pub fn filter(tracks: &[u32]) -> Option<String> {
    if tracks.len() < 2 {
        return None;
    }
    let ins: String = tracks.iter().map(|t| format!("[0:a:{t}]")).collect();
    Some(format!("{ins}amix=inputs={}:normalize=0:dropout_transition=0,alimiter=limit=0.97[a]", tracks.len()))
}

/// Write the mix to `out` (via `{out}.part`, renamed when complete).
pub async fn mix(ffmpeg: &Path, input: &Path, tracks: &[u32], out: &Path) -> Result<()> {
    let mut part = out.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);

    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"]).arg(input).args(["-vn", "-sn", "-dn"]);
    match filter(tracks) {
        Some(f) => {
            cmd.args(["-filter_complex", &f, "-map", "[a]"]);
        }
        None => {
            cmd.args(["-map", &format!("0:a:{}", tracks.first().copied().unwrap_or(0))]);
        }
    }
    cmd.args(["-c:a", "aac", "-b:a", "192k", "-ac", "2", "-movflags", "+faststart", "-f", "mp4"])
        .arg(&part)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    no_window(&mut cmd);
    let output = cmd
        .output()
        .await
        .map_err(|e| Error::Tool { tool: "ffmpeg".into(), message: e.to_string() })?;
    if !output.status.success() {
        let _ = tokio::fs::remove_file(&part).await;
        let msg = String::from_utf8_lossy(&output.stderr).lines().last().unwrap_or("").trim().to_string();
        return Err(Error::Tool {
            tool: "ffmpeg".into(),
            message: if msg.is_empty() { format!("exit code {:?}", output.status.code()) } else { msg },
        });
    }
    tokio::fs::rename(&part, out).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_audio() {
        assert_eq!(plan(&[1], 5), AudioPlan::Native);
        assert_eq!(plan(&[1, 2, 3, 4, 5, 6, 7, 8], 1), AudioPlan::Native);
        assert_eq!(plan(&[1, 2, 3, 4, 5, 6, 7, 8], 5), AudioPlan::Mix(vec![0, 1, 2, 3, 4]));
        assert_eq!(plan(&[3], 5), AudioPlan::Mix(vec![2]));
        assert_eq!(plan(&[7, 8], 5), AudioPlan::Silent);
        assert_eq!(plan(&[], 5), AudioPlan::Silent);
        assert_eq!(plan(&[2, 2, 1], 2), AudioPlan::Mix(vec![0, 1]));
        assert_eq!(plan(&[1], 0), AudioPlan::Silent);
    }

    #[test]
    fn builds_filters_and_masks() {
        assert_eq!(filter(&[0]), None);
        assert_eq!(
            filter(&[0, 2]).unwrap(),
            "[0:a:0][0:a:2]amix=inputs=2:normalize=0:dropout_transition=0,alimiter=limit=0.97[a]"
        );
        assert_eq!(mask(&[0, 2]), 0b101);
        assert_eq!(mask(&[]), 0);
    }
}
