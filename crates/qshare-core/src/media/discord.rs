//! Optional Discord copy of a clip, made when it is shared:
//! - Fast start: video copied untouched, index (moov) moved to the front so
//!   Discord can read it in one request; selected audio tracks mixed into one.
//! - Re-encode: H.264 + AAC with the user's encoder settings.
//! Originals are only read. Output goes to `{out}.part` and is renamed when done.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;

use super::no_window;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CopyMode {
    /// Share the original file.
    #[default]
    Off,
    /// Lossless: move the index to the front, mix audio tracks.
    Faststart,
    /// H.264 + AAC with the encoder settings.
    Reencode,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Fast,
    #[default]
    Balanced,
    Quality,
}

/// Settings > Sharing > Discord copy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DiscordCopySettings {
    pub mode: CopyMode,
    /// "auto" or an ffmpeg encoder name (h264_nvenc, h264_amf, h264_qsv, h264_mf, libx264).
    pub encoder: String,
    pub preset: Preset,
    pub video_bitrate_kbps: u32,
    /// 0 = keep the original height.
    pub max_height: u32,
    /// 0 = keep the original frame rate.
    pub max_fps: u32,
    pub audio_bitrate_kbps: u32,
}

impl Default for DiscordCopySettings {
    fn default() -> Self {
        DiscordCopySettings {
            mode: CopyMode::Off,
            encoder: "auto".into(),
            preset: Preset::Balanced,
            video_bitrate_kbps: 8000,
            max_height: 0,
            max_fps: 0,
            audio_bitrate_kbps: 160,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoder {
    H264Nvenc,
    H264Amf,
    H264Qsv,
    H264Mf,
    Libx264,
}

impl Encoder {
    /// Order tried by "auto": hardware first, software last.
    pub const AUTO_ORDER: [Encoder; 5] =
        [Encoder::H264Nvenc, Encoder::H264Amf, Encoder::H264Qsv, Encoder::H264Mf, Encoder::Libx264];

    pub fn ffmpeg_name(&self) -> &'static str {
        match self {
            Encoder::H264Nvenc => "h264_nvenc",
            Encoder::H264Amf => "h264_amf",
            Encoder::H264Qsv => "h264_qsv",
            Encoder::H264Mf => "h264_mf",
            Encoder::Libx264 => "libx264",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Encoder::AUTO_ORDER.into_iter().find(|e| e.ffmpeg_name() == s)
    }

    /// Encoder options for a target bitrate (bit/s) and keyframe interval.
    pub fn video_args(&self, preset: Preset, bitrate: u64, gop: u32) -> Vec<String> {
        let p = |fast: &str, bal: &str, q: &str| match preset {
            Preset::Fast => fast.to_string(),
            Preset::Balanced => bal.to_string(),
            Preset::Quality => q.to_string(),
        };
        let mut a: Vec<String> = vec!["-c:v".into(), self.ffmpeg_name().into()];
        match self {
            Encoder::Libx264 => a.extend([
                "-preset".into(),
                p("superfast", "veryfast", "medium"),
                "-profile:v".into(),
                "high".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]),
            Encoder::H264Nvenc => a.extend([
                "-preset".into(),
                p("p1", "p4", "p7"),
                "-rc".into(),
                "vbr".into(),
                "-profile:v".into(),
                "high".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]),
            Encoder::H264Amf => a.extend([
                "-quality".into(),
                p("speed", "balanced", "quality"),
                "-rc".into(),
                "vbr_peak".into(),
                "-profile:v".into(),
                "high".into(),
                "-pix_fmt".into(),
                "nv12".into(),
            ]),
            Encoder::H264Qsv => a.extend([
                "-preset".into(),
                p("veryfast", "medium", "veryslow"),
                "-profile:v".into(),
                "high".into(),
                "-pix_fmt".into(),
                "nv12".into(),
            ]),
            Encoder::H264Mf => a.extend(["-hw_encoding".into(), "1".into(), "-pix_fmt".into(), "nv12".into()]),
        }
        a.extend([
            "-b:v".into(),
            bitrate.to_string(),
            "-maxrate".into(),
            (bitrate * 3 / 2).to_string(),
            "-bufsize".into(),
            (bitrate * 2).to_string(),
            "-g".into(),
            gop.max(1).to_string(),
        ]);
        a
    }
}

/// Run a short test encode for each encoder; return the first that works.
pub async fn detect_encoder(ffmpeg: &Path) -> Encoder {
    for enc in Encoder::AUTO_ORDER {
        if test_encoder(ffmpeg, enc).await {
            return enc;
        }
    }
    Encoder::Libx264
}

pub async fn test_encoder(ffmpeg: &Path, enc: Encoder) -> bool {
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=gray:s=640x360:r=30:d=0.2"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    args.extend(enc.video_args(Preset::Fast, 2_000_000, 60));
    args.extend(["-frames:v", "3", "-f", "null", "-"].iter().map(|s| s.to_string()));
    let mut cmd = Command::new(ffmpeg);
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    no_window(&mut cmd);
    matches!(
        tokio::time::timeout(std::time::Duration::from_secs(20), cmd.status()).await,
        Ok(Ok(s)) if s.success()
    )
}

/// What a copy is made from: the probed clip plus the chosen settings.
#[derive(Debug, Clone)]
pub struct CopyJob<'a> {
    pub input: &'a Path,
    pub mode: CopyMode,
    pub settings: &'a DiscordCopySettings,
    /// Encoder to use (re-encode only; "auto" already resolved).
    pub encoder: Encoder,
    /// 0-based audio tracks to include (empty = no audio).
    pub audio_tracks: &'a [u32],
    /// Codec of each audio track in the clip, in order.
    pub audio_codecs: &'a [String],
    pub video_codec: Option<&'a str>,
    pub height: u32,
    pub fps: Option<f64>,
    /// Bitrate of the original file (bit/s), if known.
    pub source_bitrate: Option<u64>,
}

/// Video bitrate for a re-encode: the user's setting, but never more than
/// twice the original's (H.264 needs about twice what AV1/HEVC need), so a
/// small clip does not become a much larger copy.
pub fn target_bitrate(setting_kbps: u32, source_bitrate: Option<u64>) -> u64 {
    let wanted = setting_kbps.max(500) as u64 * 1000;
    match source_bitrate {
        Some(src) if src > 0 => wanted.min((src * 2).max(1_000_000)),
        _ => wanted,
    }
}

/// File name for a copy: changes whenever the clip or the settings change.
pub fn copy_name(clip_id: i64, mtime: i64, job: &CopyJob<'_>) -> String {
    let desc = format!(
        "{:?}|{:?}|{}|{:?}|{}|{}|{}|{}|{:?}",
        job.mode,
        job.settings.preset,
        if job.mode == CopyMode::Reencode { job.encoder.ffmpeg_name() } else { "-" },
        job.settings.mode,
        job.settings.video_bitrate_kbps,
        job.settings.max_height,
        job.settings.max_fps,
        job.settings.audio_bitrate_kbps,
        job.audio_tracks
    );
    // FNV-1a: stable across runs, unlike the std hasher.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in desc.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{clip_id}-{mtime}-{:08x}.mp4", h as u32)
}

/// ffmpeg arguments for a copy (without the output path).
pub fn build_args(job: &CopyJob<'_>) -> Vec<String> {
    let s = job.settings;
    let mut a: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into(), "-y".into(), "-i".into()];
    a.push(job.input.to_string_lossy().into_owned());

    // Audio: one track as is (copied when already AAC in fast start mode),
    // several mixed like the player does.
    let mut audio_args: Vec<String> = Vec::new();
    match job.audio_tracks {
        [] => audio_args.push("-an".into()),
        [t] => {
            a.extend(["-map".into(), "0:v:0".into(), "-map".into(), format!("0:a:{t}")]);
            let is_aac = job.audio_codecs.get(*t as usize).map(|c| c == "aac").unwrap_or(false);
            if job.mode == CopyMode::Faststart && is_aac {
                audio_args.extend(["-c:a".into(), "copy".into()]);
            } else {
                audio_args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), format!("{}k", s.audio_bitrate_kbps), "-ac".into(), "2".into()]);
            }
        }
        many => {
            let ins: String = many.iter().map(|t| format!("[0:a:{t}]")).collect();
            let f = format!("{ins}amix=inputs={}:normalize=0:dropout_transition=0,alimiter=limit=0.97[a]", many.len());
            a.extend(["-filter_complex".into(), f, "-map".into(), "0:v:0".into(), "-map".into(), "[a]".into()]);
            audio_args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), format!("{}k", s.audio_bitrate_kbps), "-ac".into(), "2".into()]);
        }
    }
    if job.audio_tracks.is_empty() {
        a.extend(["-map".into(), "0:v:0".into()]);
    }

    match job.mode {
        CopyMode::Reencode => {
            let mut filters = Vec::new();
            let mut fps = job.fps.unwrap_or(30.0);
            if s.max_fps > 0 && fps > s.max_fps as f64 + 0.5 {
                filters.push(format!("fps={}", s.max_fps));
                fps = s.max_fps as f64;
            }
            if s.max_height > 0 && job.height > s.max_height {
                filters.push(format!("scale=-2:{}", s.max_height));
            }
            if !filters.is_empty() {
                a.extend(["-vf".into(), filters.join(",")]);
            }
            let gop = (fps * 2.0).round() as u32;
            a.extend(job.encoder.video_args(s.preset, target_bitrate(s.video_bitrate_kbps, job.source_bitrate), gop));
        }
        _ => {
            a.extend(["-c:v".into(), "copy".into()]);
            if job.video_codec == Some("hevc") {
                a.extend(["-tag:v".into(), "hvc1".into()]);
            }
        }
    }
    a.extend(audio_args);
    a.extend(["-sn".into(), "-dn".into(), "-movflags".into(), "+faststart".into(), "-f".into(), "mp4".into()]);
    a.extend(["-progress".into(), "pipe:1".into(), "-nostats".into()]);
    a
}

/// Run the copy into `{out}.part`, then rename to `out`. `progress` gets 0.0..=1.0.
pub async fn make_copy(ffmpeg: &Path, args: &[String], duration: f64, out: &Path, mut progress: impl FnMut(f64)) -> Result<()> {
    let mut part = out.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let mut cmd = Command::new(ffmpeg);
    cmd.args(args)
        .arg(&part)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    no_window(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Tool { tool: "ffmpeg".into(), message: e.to_string() })?;
    let mut stderr = child.stderr.take().expect("piped");
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    });
    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(us) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")) {
                if let (Ok(us), true) = (us.trim().parse::<f64>(), duration > 0.0) {
                    progress((us / 1_000_000.0 / duration).clamp(0.0, 1.0));
                }
            }
        }
    }
    let status = child.wait().await.map_err(|e| Error::Tool { tool: "ffmpeg".into(), message: e.to_string() })?;
    let stderr = err_task.await.unwrap_or_default();
    if !status.success() {
        let _ = tokio::fs::remove_file(&part).await;
        let text = String::from_utf8_lossy(&stderr);
        let msg = text.lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
        return Err(Error::Tool {
            tool: "ffmpeg".into(),
            message: if msg.is_empty() { format!("exit code {:?}", status.code()) } else { msg },
        });
    }
    tokio::fs::rename(&part, out).await?;
    progress(1.0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job<'a>(mode: CopyMode, s: &'a DiscordCopySettings, tracks: &'a [u32], codecs: &'a [String]) -> CopyJob<'a> {
        CopyJob {
            input: Path::new(r"Y:\C\a.mp4"),
            mode,
            settings: s,
            encoder: Encoder::Libx264,
            audio_tracks: tracks,
            audio_codecs: codecs,
            video_codec: Some("av1"),
            height: 1080,
            fps: Some(60.0),
            source_bitrate: Some(23_000_000),
        }
    }

    #[test]
    fn caps_bitrate_at_twice_the_source() {
        assert_eq!(target_bitrate(8000, Some(23_000_000)), 8_000_000);
        assert_eq!(target_bitrate(4000, Some(470_000)), 1_000_000);
        assert_eq!(target_bitrate(4000, Some(1_500_000)), 3_000_000);
        assert_eq!(target_bitrate(4000, None), 4_000_000);
        assert_eq!(target_bitrate(100, None), 500_000);
    }

    fn joined(a: &[String]) -> String {
        a.join(" ")
    }

    #[test]
    fn faststart_copies_video_and_single_aac_track() {
        let s = DiscordCopySettings::default();
        let codecs = vec!["aac".to_string(); 5];
        let a = joined(&build_args(&job(CopyMode::Faststart, &s, &[0], &codecs)));
        assert!(a.contains("-map 0:v:0 -map 0:a:0"), "{a}");
        assert!(a.contains("-c:v copy"));
        assert!(a.contains("-c:a copy"));
        assert!(a.contains("-movflags +faststart"));
        assert!(!a.contains("libx264"));
    }

    #[test]
    fn mixes_several_tracks() {
        let s = DiscordCopySettings::default();
        let codecs = vec!["aac".to_string(); 5];
        let a = joined(&build_args(&job(CopyMode::Faststart, &s, &[0, 1, 4], &codecs)));
        assert!(a.contains("[0:a:0][0:a:1][0:a:4]amix=inputs=3"), "{a}");
        assert!(a.contains("-map [a]"));
        assert!(a.contains("-c:a aac -b:a 160k"));
        let none = joined(&build_args(&job(CopyMode::Faststart, &s, &[], &codecs)));
        assert!(none.contains("-map 0:v:0") && none.contains("-an"), "{none}");
    }

    #[test]
    fn reencode_applies_user_settings() {
        let s = DiscordCopySettings {
            mode: CopyMode::Reencode,
            preset: Preset::Quality,
            video_bitrate_kbps: 6000,
            max_height: 720,
            max_fps: 30,
            audio_bitrate_kbps: 192,
            ..Default::default()
        };
        let codecs = vec!["aac".to_string()];
        let a = joined(&build_args(&job(CopyMode::Reencode, &s, &[0], &codecs)));
        assert!(a.contains("-vf fps=30,scale=-2:720"), "{a}");
        assert!(a.contains("-c:v libx264 -preset medium"));
        assert!(a.contains("-b:v 6000000 -maxrate 9000000 -bufsize 12000000 -g 60"));
        assert!(a.contains("-c:a aac -b:a 192k"));
    }

    #[test]
    fn copy_name_changes_with_settings() {
        let s1 = DiscordCopySettings::default();
        let s2 = DiscordCopySettings { video_bitrate_kbps: 5000, ..Default::default() };
        let codecs = vec!["aac".to_string()];
        let a = copy_name(7, 100, &job(CopyMode::Reencode, &s1, &[0], &codecs));
        let b = copy_name(7, 100, &job(CopyMode::Reencode, &s2, &[0], &codecs));
        assert_ne!(a, b);
        assert_eq!(a, copy_name(7, 100, &job(CopyMode::Reencode, &s1, &[0], &codecs)));
        assert!(a.starts_with("7-100-") && a.ends_with(".mp4"));
    }

    #[test]
    fn encoder_names_round_trip() {
        for e in Encoder::AUTO_ORDER {
            assert_eq!(Encoder::from_name(e.ffmpeg_name()), Some(e));
        }
    }
}
