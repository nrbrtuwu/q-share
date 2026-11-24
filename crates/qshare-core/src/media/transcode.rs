//! Discord copies (faststart remux or H.264 transcode) and preview frames.
//! Original clips are only ever read.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;

use super::mp4::MoovPosition;
use super::no_window;
use super::probe::{Container, ProbeInfo};
use crate::{Error, Result};

/// What has to happen before a clip can be shared to Discord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyPlan {
    /// Share the original file as is.
    Original,
    /// Stream copy into MP4 with faststart. No video quality loss.
    Remux,
    /// Re-encode to H.264 + AAC in MP4 with faststart.
    Transcode,
}

impl CopyPlan {
    pub fn reason(&self, info: &ProbeInfo) -> String {
        match self {
            CopyPlan::Original => "original is Discord-ready".into(),
            CopyPlan::Remux => {
                if info.container() == Container::Other {
                    format!("container .{} is not mp4/mov/webm", info.extension)
                } else {
                    "moov atom is at the end of the file".into()
                }
            }
            CopyPlan::Transcode => format!(
                "video codec {} is not 8-bit H.264",
                info.video_codec.as_deref().unwrap_or("unknown")
            ),
        }
    }
}

pub fn plan(info: &ProbeInfo) -> CopyPlan {
    let is_h264 = info.video_codec.as_deref() == Some("h264");
    // 10-bit or 4:2:2/4:4:4 H.264 does not play in most browsers.
    let plain_pix = matches!(info.pix_fmt.as_deref(), None | Some("yuv420p") | Some("yuvj420p") | Some("nv12"));
    if !is_h264 || !plain_pix {
        return CopyPlan::Transcode;
    }
    match info.container() {
        Container::Other => CopyPlan::Remux,
        Container::Mp4 | Container::Mov => {
            if info.moov == MoovPosition::Start {
                CopyPlan::Original
            } else {
                CopyPlan::Remux
            }
        }
        // WebM cannot hold H.264, so a WebM here is already handled above.
        Container::WebM => CopyPlan::Original,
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

    fn video_args(&self, bitrate: u64, gop: u32) -> Vec<String> {
        let b = bitrate.to_string();
        let max = (bitrate * 3 / 2).to_string();
        let buf = (bitrate * 2).to_string();
        let mut a: Vec<String> = vec!["-c:v".into(), self.ffmpeg_name().into()];
        let extra: &[&str] = match self {
            Encoder::Libx264 => &["-preset", "veryfast", "-crf", "21", "-profile:v", "high", "-pix_fmt", "yuv420p"],
            Encoder::H264Nvenc => &["-preset", "p5", "-rc", "vbr", "-cq", "21", "-profile:v", "high", "-pix_fmt", "yuv420p"],
            Encoder::H264Amf => &["-quality", "quality", "-rc", "vbr_peak", "-profile:v", "high", "-pix_fmt", "nv12"],
            Encoder::H264Qsv => &["-preset", "medium", "-profile:v", "high", "-pix_fmt", "nv12"],
            Encoder::H264Mf => &["-hw_encoding", "1", "-pix_fmt", "nv12"],
        };
        a.extend(extra.iter().map(|s| s.to_string()));
        if *self == Encoder::Libx264 {
            a.extend(["-maxrate".into(), max, "-bufsize".into(), buf]);
        } else {
            a.extend(["-b:v".into(), b, "-maxrate".into(), max, "-bufsize".into(), buf]);
        }
        a.extend(["-g".into(), gop.to_string()]);
        a
    }
}

/// Run a one-frame test encode for each encoder in order; return the first that works.
pub async fn detect_encoder(ffmpeg: &Path, order: &[Encoder]) -> Encoder {
    for enc in order {
        if test_encoder(ffmpeg, *enc).await {
            return *enc;
        }
    }
    Encoder::Libx264
}

pub async fn test_encoder(ffmpeg: &Path, enc: Encoder) -> bool {
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=gray:s=640x360:r=30:d=0.2"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    args.extend(enc.video_args(2_000_000, 60));
    args.extend(["-frames:v", "3", "-f", "null", "-"].iter().map(|s| s.to_string()));
    let mut cmd = Command::new(ffmpeg);
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    no_window(&mut cmd);
    matches!(
        tokio::time::timeout(std::time::Duration::from_secs(20), cmd.status()).await,
        Ok(Ok(s)) if s.success()
    )
}

/// About 0.07 bits per pixel per frame, between 2 and 12 Mbit/s, never above the source.
pub fn target_bitrate(info: &ProbeInfo) -> u64 {
    let fps = info.fps.unwrap_or(30.0).clamp(1.0, 240.0);
    let px = (info.width.max(1) as f64) * (info.height.max(1) as f64);
    let mut b = (px * fps * 0.07) as u64;
    b = b.clamp(2_000_000, 12_000_000);
    if let Some(src) = info.bit_rate {
        if src > 500_000 {
            b = b.min(src);
        }
    }
    b
}

/// Make the Discord copy. Writes to `{out}.part` first and renames on success,
/// so a half-written file is never shared. `progress` receives 0.0..=1.0.
pub async fn make_copy(
    ffmpeg: &Path,
    input: &Path,
    info: &ProbeInfo,
    plan: CopyPlan,
    encoder: Encoder,
    out: &Path,
    progress: impl FnMut(f64),
) -> Result<()> {
    let audio_ok = matches!(info.first_audio(), Some("aac") | Some("mp3"));
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-y".into(), "-i".into(), path_arg(input)];
    // First video stream, first audio track (OBS track 1 is the full mix).
    args.extend(["-map".into(), "0:v:0".into(), "-map".into(), "0:a:0?".into()]);
    match plan {
        CopyPlan::Original => return Err(Error::other("No copy needed for this clip.")),
        CopyPlan::Remux => args.extend(["-c:v".into(), "copy".into()]),
        CopyPlan::Transcode => {
            let gop = (info.fps.unwrap_or(30.0) * 2.0).round().max(1.0) as u32;
            args.extend(encoder.video_args(target_bitrate(info), gop));
        }
    }
    if audio_ok {
        args.extend(["-c:a".into(), "copy".into()]);
    } else {
        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "160k".into(), "-ac".into(), "2".into()]);
    }
    args.extend(
        ["-sn", "-dn", "-movflags", "+faststart", "-f", "mp4", "-progress", "pipe:1", "-nostats"]
            .iter()
            .map(|s| s.to_string()),
    );
    let part = part_path(out);
    args.push(path_arg(&part));

    let result = run_with_progress(ffmpeg, &args, info.duration, progress).await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(e);
    }
    tokio::fs::rename(&part, out).await?;
    Ok(())
}

/// Grab one frame as JPEG, at most 1280 px wide. Returns (width, height).
pub async fn extract_jpeg(ffmpeg: &Path, ffprobe: &Path, input: &Path, duration: f64, out: &Path) -> Result<(u32, u32)> {
    let at = if duration > 2.0 { duration * 0.4 } else { 0.0 };
    let part = part_path(out);
    let args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-ss".into(),
        format!("{at:.3}"),
        "-i".into(),
        path_arg(input),
        "-frames:v".into(),
        "1".into(),
        "-vf".into(),
        "scale='min(1280,iw)':-2".into(),
        "-q:v".into(),
        "3".into(),
        "-f".into(),
        "image2".into(),
        "-c:v".into(),
        "mjpeg".into(),
        path_arg(&part),
    ];
    run_with_progress(ffmpeg, &args, 0.0, |_| {}).await?;
    tokio::fs::rename(&part, out).await?;
    let info = super::probe::probe(ffprobe, out).await?;
    Ok((info.width, info.height))
}

fn part_path(out: &Path) -> PathBuf {
    let mut s = out.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

fn path_arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

async fn run_with_progress(ffmpeg: &Path, args: &[String], duration: f64, mut progress: impl FnMut(f64)) -> Result<()> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(args)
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
            } else if line == "progress=end" {
                progress(1.0);
            }
        }
    }
    let status = child
        .wait()
        .await
        .map_err(|e| Error::Tool { tool: "ffmpeg".into(), message: e.to_string() })?;
    let stderr = err_task.await.unwrap_or_default();
    if !status.success() {
        let text = String::from_utf8_lossy(&stderr);
        let tail: Vec<&str> = text.lines().rev().take(4).collect();
        let msg = tail.into_iter().rev().collect::<Vec<_>>().join(" | ");
        return Err(Error::Tool {
            tool: "ffmpeg".into(),
            message: if msg.is_empty() { format!("exit code {:?}", status.code()) } else { msg },
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(codec: &str, ext: &str, format: &str, moov: MoovPosition) -> ProbeInfo {
        ProbeInfo {
            format_name: format.into(),
            extension: ext.into(),
            video_codec: Some(codec.into()),
            pix_fmt: Some("yuv420p".into()),
            width: 1920,
            height: 1080,
            fps: Some(60.0),
            duration: 60.0,
            bit_rate: Some(20_000_000),
            audio_codecs: vec!["aac".into()],
            size: 1,
            moov,
        }
    }

    const MP4: &str = "mov,mp4,m4a,3gp,3g2,mj2";

    #[test]
    fn plans_copies() {
        assert_eq!(plan(&info("h264", "mp4", MP4, MoovPosition::Start)), CopyPlan::Original);
        assert_eq!(plan(&info("h264", "mp4", MP4, MoovPosition::End)), CopyPlan::Remux);
        assert_eq!(plan(&info("h264", "mov", MP4, MoovPosition::Start)), CopyPlan::Original);
        assert_eq!(plan(&info("h264", "mkv", "matroska,webm", MoovPosition::Unknown)), CopyPlan::Remux);
        assert_eq!(plan(&info("av1", "mp4", MP4, MoovPosition::Start)), CopyPlan::Transcode);
        assert_eq!(plan(&info("hevc", "mp4", MP4, MoovPosition::Start)), CopyPlan::Transcode);
        assert_eq!(plan(&info("vp9", "webm", "matroska,webm", MoovPosition::Unknown)), CopyPlan::Transcode);
        let mut ten_bit = info("h264", "mp4", MP4, MoovPosition::Start);
        ten_bit.pix_fmt = Some("yuv420p10le".into());
        assert_eq!(plan(&ten_bit), CopyPlan::Transcode);
    }

    #[test]
    fn picks_sane_bitrates() {
        let i = info("av1", "mp4", MP4, MoovPosition::Start);
        let b = target_bitrate(&i);
        assert!((8_000_000..=9_000_000).contains(&b), "{b}");
        let mut low = i.clone();
        low.bit_rate = Some(3_000_000);
        assert_eq!(target_bitrate(&low), 3_000_000);
        let mut tiny = i;
        tiny.width = 320;
        tiny.height = 240;
        tiny.fps = Some(30.0);
        assert_eq!(target_bitrate(&tiny), 2_000_000);
    }

    #[test]
    fn encoder_names_round_trip() {
        for e in Encoder::AUTO_ORDER {
            assert_eq!(Encoder::from_name(e.ffmpeg_name()), Some(e));
        }
        assert_eq!(Encoder::from_name("nope"), None);
    }
}
