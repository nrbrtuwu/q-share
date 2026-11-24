//! ffprobe: container, codecs, resolution, duration.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use super::{mp4, no_window};
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeInfo {
    /// ffprobe format_name, e.g. "mov,mp4,m4a,3gp,3g2,mj2" or "matroska,webm".
    pub format_name: String,
    /// Lower-case file extension.
    pub extension: String,
    pub video_codec: Option<String>,
    pub pix_fmt: Option<String>,
    /// Display size, after rotation.
    pub width: u32,
    pub height: u32,
    pub fps: Option<f64>,
    pub duration: f64,
    pub bit_rate: Option<u64>,
    pub audio_codecs: Vec<String>,
    pub size: u64,
    pub moov: mp4::MoovPosition,
}

impl ProbeInfo {
    pub fn container(&self) -> Container {
        Container::from(&self.format_name, &self.extension)
    }

    pub fn first_audio(&self) -> Option<&str> {
        self.audio_codecs.first().map(|s| s.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Mp4,
    Mov,
    WebM,
    Other,
}

impl Container {
    pub fn from(format_name: &str, ext: &str) -> Self {
        let ext = ext.to_ascii_lowercase();
        if format_name.contains("mp4") || format_name.contains("mov") {
            match ext.as_str() {
                "mov" => Container::Mov,
                "mp4" | "m4v" => Container::Mp4,
                _ => Container::Other,
            }
        } else if format_name.contains("webm") || format_name.contains("matroska") {
            if ext == "webm" {
                Container::WebM
            } else {
                Container::Other
            }
        } else {
            Container::Other
        }
    }
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    streams: Vec<RawStream>,
    format: Option<RawFormat>,
}

#[derive(Deserialize)]
struct RawStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    pix_fmt: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    #[serde(default)]
    side_data_list: Vec<serde_json::Value>,
    #[serde(default)]
    tags: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    disposition: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct RawFormat {
    format_name: Option<String>,
    duration: Option<String>,
    size: Option<String>,
    bit_rate: Option<String>,
}

pub async fn probe(ffprobe: &Path, file: &Path) -> Result<ProbeInfo> {
    let mut cmd = Command::new(ffprobe);
    cmd.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams", "--"])
        .arg(file)
        .kill_on_drop(true);
    no_window(&mut cmd);
    let out = cmd
        .output()
        .await
        .map_err(|e| Error::Tool { tool: "ffprobe".into(), message: e.to_string() })?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(Error::Tool {
            tool: "ffprobe".into(),
            message: if msg.is_empty() { format!("exit code {:?}", out.status.code()) } else { msg },
        });
    }
    let ext = file
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let mut info = parse(&out.stdout, &ext)?;
    let path = file.to_path_buf();
    info.moov = tokio::task::spawn_blocking(move || mp4::moov_position(&path))
        .await
        .map_err(|e| Error::other(e.to_string()))?
        .unwrap_or(mp4::MoovPosition::Unknown);
    Ok(info)
}

/// Parse ffprobe JSON. Split out for tests.
pub fn parse(json: &[u8], extension: &str) -> Result<ProbeInfo> {
    let raw: Raw = serde_json::from_slice(json)
        .map_err(|e| Error::Tool { tool: "ffprobe".into(), message: format!("unreadable output: {e}") })?;
    let format = raw.format.unwrap_or(RawFormat { format_name: None, duration: None, size: None, bit_rate: None });

    let video = raw.streams.iter().find(|s| {
        s.codec_type.as_deref() == Some("video")
            && s.disposition.get("attached_pic").and_then(|v| v.as_i64()).unwrap_or(0) == 0
    });
    let audio_codecs = raw
        .streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("audio"))
        .filter_map(|s| s.codec_name.clone())
        .collect();

    let (mut width, mut height) = video.map(|v| (v.width.unwrap_or(0), v.height.unwrap_or(0))).unwrap_or((0, 0));
    if let Some(v) = video {
        let rot = rotation(v);
        if rot % 180 != 0 {
            std::mem::swap(&mut width, &mut height);
        }
    }
    let fps = video.and_then(|v| {
        parse_rate(v.avg_frame_rate.as_deref()).or_else(|| parse_rate(v.r_frame_rate.as_deref()))
    });

    Ok(ProbeInfo {
        format_name: format.format_name.unwrap_or_default(),
        extension: extension.to_string(),
        video_codec: video.and_then(|v| v.codec_name.clone()),
        pix_fmt: video.and_then(|v| v.pix_fmt.clone()),
        width,
        height,
        fps,
        duration: format.duration.and_then(|d| d.parse().ok()).unwrap_or(0.0),
        bit_rate: format.bit_rate.and_then(|b| b.parse().ok()),
        audio_codecs,
        size: format.size.and_then(|s| s.parse().ok()).unwrap_or(0),
        moov: mp4::MoovPosition::Unknown,
    })
}

fn rotation(v: &RawStream) -> i64 {
    for sd in &v.side_data_list {
        if let Some(r) = sd.get("rotation").and_then(|r| r.as_i64()) {
            return r.rem_euclid(360);
        }
    }
    v.tags
        .get("rotate")
        .and_then(|r| r.as_str())
        .and_then(|r| r.parse::<i64>().ok())
        .map(|r| r.rem_euclid(360))
        .unwrap_or(0)
}

fn parse_rate(r: Option<&str>) -> Option<f64> {
    let (n, d) = r?.split_once('/')?;
    let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
    if d == 0.0 || n == 0.0 {
        None
    } else {
        Some(n / d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AV1_OBS: &str = r#"{"streams":[
        {"index":0,"codec_name":"av1","codec_type":"video","width":1920,"height":1080,"pix_fmt":"yuv420p","r_frame_rate":"60/1","avg_frame_rate":"60/1"},
        {"index":1,"codec_name":"aac","codec_type":"audio"},
        {"index":2,"codec_name":"aac","codec_type":"audio"}],
        "format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","duration":"58.150000","size":"169468464","bit_rate":"23314664"}}"#;

    #[test]
    fn parses_obs_av1_clip() {
        let p = parse(AV1_OBS.as_bytes(), "mp4").unwrap();
        assert_eq!(p.video_codec.as_deref(), Some("av1"));
        assert_eq!((p.width, p.height), (1920, 1080));
        assert_eq!(p.fps, Some(60.0));
        assert_eq!(p.audio_codecs, vec!["aac", "aac"]);
        assert_eq!(p.size, 169_468_464);
        assert!((p.duration - 58.15).abs() < 1e-9);
        assert_eq!(p.container(), Container::Mp4);
    }

    #[test]
    fn applies_rotation_and_skips_cover_art() {
        let json = r#"{"streams":[
            {"codec_name":"mjpeg","codec_type":"video","width":300,"height":300,"disposition":{"attached_pic":1}},
            {"codec_name":"h264","codec_type":"video","width":1920,"height":1080,"side_data_list":[{"rotation":-90}]}],
            "format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","duration":"1"}}"#;
        let p = parse(json.as_bytes(), "mov").unwrap();
        assert_eq!(p.video_codec.as_deref(), Some("h264"));
        assert_eq!((p.width, p.height), (1080, 1920));
        assert_eq!(p.container(), Container::Mov);
    }

    #[test]
    fn classifies_containers() {
        assert_eq!(Container::from("matroska,webm", "mkv"), Container::Other);
        assert_eq!(Container::from("matroska,webm", "webm"), Container::WebM);
        assert_eq!(Container::from("mov,mp4,m4a,3gp,3g2,mj2", "mp4"), Container::Mp4);
        assert_eq!(Container::from("avi", "avi"), Container::Other);
    }
}
