//! Direct-mode sharing: the clip already sits in a folder File Browser sees.
//! Nothing is uploaded. Assets are written over SMB into
//! `{clip root}\{asset dir}\{id}\`, then each file is shared on its own.
//! Folders are never shared (CVE-2026-54091).

use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::config::ClipFolder;
use crate::embed::{video_mime_for_ext, EmbedPage};
use crate::mapping::FolderMapping;
use crate::media::probe::{self, ProbeInfo};
use crate::media::tools::Tools;
use crate::media::transcode::{self, CopyPlan, Encoder};
use crate::server::{Expiry, FileServer, ShareLink};
use crate::urls::{short_page_url, BaseUrl};
use crate::{Error, Result};

pub const PAGE_NAME: &str = "index.html";
pub const IMAGE_NAME: &str = "preview.jpg";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareRecord {
    pub id: String,
    pub clip_path: PathBuf,
    pub asset_dir: PathBuf,
    /// The link to paste in Discord: short if configured, else the long one.
    pub page_url: String,
    /// Direct File Browser link to the page; always works, no proxy rewrite needed.
    #[serde(default)]
    pub page_url_long: String,
    /// og:title of the page, also the text of a masked link.
    #[serde(default)]
    pub title: String,
    pub video_url: String,
    pub image_url: String,
    pub video_share: ShareLink,
    pub image_share: ShareLink,
    pub page_share: ShareLink,
    pub copy: CopyPlan,
    pub encoder: Option<String>,
    pub video_codec: Option<String>,
    pub width: u32,
    pub height: u32,
    pub created: i64,
    /// Unix seconds; 0 = no expiry.
    pub expire: i64,
}

impl ShareRecord {
    pub fn shares(&self) -> [&ShareLink; 3] {
        [&self.page_share, &self.video_share, &self.image_share]
    }
}

#[derive(Debug, Clone)]
pub enum Stage {
    Probing,
    Probed(Box<ProbeInfo>, CopyPlan),
    Copying(CopyPlan, f64),
    Preview,
    Sharing,
}

#[derive(Debug, Clone)]
pub struct DirectOptions {
    pub expiry: Expiry,
    /// Short page link base (proxy rewrite). None = long File Browser link.
    pub short_link_base: Option<BaseUrl>,
    /// False when Discord copy is "off" (or the user declined in "ask" mode).
    pub allow_copy: bool,
    pub encoder: Encoder,
}

/// Random asset folder id: 10 chars of [a-z0-9].
pub fn new_id() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::thread_rng();
    (0..10).map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char).collect()
}

pub fn is_valid_id(id: &str) -> bool {
    id.len() == 10 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Game name = first subfolder below the clip root, if any.
pub fn game_name(root: &Path, clip: &Path) -> Option<String> {
    let rel = clip.strip_prefix(root).ok()?;
    let mut comps = rel.components();
    let first = comps.next()?;
    comps.next()?; // must be a folder, not the file itself
    Some(first.as_os_str().to_string_lossy().into_owned())
}

pub fn page_title(game: Option<&str>, modified: DateTime<Local>) -> String {
    let date = modified.format("%Y-%m-%d %H:%M");
    match game {
        Some(g) if !g.trim().is_empty() => format!("{} · {date}", g.trim()),
        _ => format!("Clip · {date}"),
    }
}

pub async fn share_direct(
    server: &dyn FileServer,
    tools: &Tools,
    folder: &ClipFolder,
    clip: &Path,
    opts: &DirectOptions,
    mut on_stage: impl FnMut(Stage),
) -> Result<ShareRecord> {
    let mapping = FolderMapping::new(&folder.windows_path, &folder.server_path)?;
    // Fail early if the clip is outside the mapped folder.
    mapping.to_server(clip)?;

    on_stage(Stage::Probing);
    let info = probe::probe(&tools.ffprobe, clip).await?;
    if info.video_codec.is_none() {
        return Err(Error::other(format!("{} has no video stream.", clip.display())));
    }
    let mut plan = transcode::plan(&info);
    if !opts.allow_copy {
        plan = CopyPlan::Original;
    }
    if plan == CopyPlan::Original && video_mime_for_ext(&info.extension).is_none() {
        return Err(Error::other(format!(
            ".{} files cannot embed in Discord without a copy. Turn Discord copy on.",
            info.extension
        )));
    }
    on_stage(Stage::Probed(Box::new(info.clone()), plan));

    let id = new_id();
    let asset_dir = folder.windows_path.join(folder.asset_dir_name()).join(&id);
    tokio::fs::create_dir_all(&asset_dir).await?;

    let mut created: Vec<ShareLink> = Vec::new();
    let result = build(server, tools, &mapping, clip, &info, plan, opts, &id, &asset_dir, &mut created, &mut on_stage).await;
    match result {
        Ok(rec) => Ok(rec),
        Err(e) => {
            for s in &created {
                let _ = server.delete_share(&s.hash).await;
            }
            let _ = tokio::fs::remove_dir_all(&asset_dir).await;
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn build(
    server: &dyn FileServer,
    tools: &Tools,
    mapping: &FolderMapping,
    clip: &Path,
    info: &ProbeInfo,
    plan: CopyPlan,
    opts: &DirectOptions,
    id: &str,
    asset_dir: &Path,
    created: &mut Vec<ShareLink>,
    on_stage: &mut impl FnMut(Stage),
) -> Result<ShareRecord> {
    let (video_file, video_ext, encoder) = if plan == CopyPlan::Original {
        (clip.to_path_buf(), info.extension.clone(), None)
    } else {
        on_stage(Stage::Copying(plan, 0.0));
        let out = asset_dir.join("video.mp4");
        transcode::make_copy(&tools.ffmpeg, clip, info, plan, opts.encoder, &out, |f| {
            on_stage(Stage::Copying(plan, f))
        })
        .await?;
        let enc = (plan == CopyPlan::Transcode).then(|| opts.encoder.ffmpeg_name().to_string());
        (out, "mp4".to_string(), enc)
    };
    let mime = video_mime_for_ext(&video_ext).unwrap_or("video/mp4");

    on_stage(Stage::Preview);
    let image_file = asset_dir.join(IMAGE_NAME);
    let (iw, ih) = transcode::extract_jpeg(&tools.ffmpeg, &tools.ffprobe, &video_file, info.duration, &image_file).await?;

    on_stage(Stage::Sharing);
    let video_share = server.create_share(&mapping.to_server(&video_file)?, opts.expiry).await?;
    created.push(video_share.clone());
    let image_share = server.create_share(&mapping.to_server(&image_file)?, opts.expiry).await?;
    created.push(image_share.clone());

    let video_url = server.public_url(&video_share, &format!("video.{video_ext}"));
    let image_url = server.public_url(&image_share, IMAGE_NAME);

    let modified: DateTime<Local> = std::fs::metadata(clip)?.modified()?.into();
    let title = page_title(game_name(&mapping.windows_root, clip).as_deref(), modified);
    let page = EmbedPage {
        title: title.clone(),
        video_url: video_url.clone(),
        video_mime: mime,
        video_width: info.width,
        video_height: info.height,
        image_url: image_url.clone(),
        image_width: iw,
        image_height: ih,
    };
    let page_file = asset_dir.join(PAGE_NAME);
    tokio::fs::write(&page_file, page.render()).await?;
    let page_share = server.create_share(&mapping.to_server(&page_file)?, opts.expiry).await?;
    created.push(page_share.clone());
    // No file name after the hash: File Browser ignores it for file shares, and
    // the page link is the one people see. The video keeps its name (.mp4).
    let page_url_long = server.public_url(&page_share, "");
    let page_url = match &opts.short_link_base {
        Some(base) => short_page_url(base, &page_share.hash),
        None => page_url_long.clone(),
    };

    Ok(ShareRecord {
        id: id.to_string(),
        clip_path: clip.to_path_buf(),
        asset_dir: asset_dir.to_path_buf(),
        page_url,
        page_url_long,
        title,
        video_url,
        image_url,
        expire: page_share.expire,
        video_share,
        image_share,
        page_share,
        copy: plan,
        encoder,
        video_codec: info.video_codec.clone(),
        width: info.width,
        height: info.height,
        created: chrono::Utc::now().timestamp(),
    })
}

/// Discord markdown masked link: `[text](url)`. Brackets, backslashes and
/// markdown markers in the text are escaped so the clip name cannot break it.
pub fn masked_link(text: &str, url: &str) -> String {
    let mut t = String::with_capacity(text.len());
    for ch in text.trim().chars() {
        match ch {
            '[' | ']' | '\\' | '*' | '_' | '~' | '`' | '|' | '<' | '>' => {
                t.push('\\');
                t.push(ch);
            }
            '\n' | '\r' => t.push(' '),
            c => t.push(c),
        }
    }
    if t.is_empty() {
        t.push_str("Clip");
    }
    // Discord ends the URL at the first ')' or whitespace; encode both.
    let u = url.replace(')', "%29").replace('(', "%28").replace(' ', "%20");
    format!("[{t}]({u})")
}

/// Text for the clipboard in the configured format.
pub fn clipboard_text(rec: &ShareRecord, format: crate::config::LinkFormat) -> String {
    match format {
        crate::config::LinkFormat::Plain => rec.page_url.clone(),
        crate::config::LinkFormat::Masked => masked_link(&rec.title, &rec.page_url),
    }
}

/// Delete the three shares and the asset folder.
pub async fn revoke_direct(server: &dyn FileServer, folder: &ClipFolder, rec: &ShareRecord) -> Result<()> {
    let mut errors = Vec::new();
    for s in rec.shares() {
        if let Err(e) = server.delete_share(&s.hash).await {
            // Already gone is fine.
            if !matches!(e, Error::Http { status: 404, .. }) {
                errors.push(e.to_string());
            }
        }
    }
    let expected_parent = folder.windows_path.join(folder.asset_dir_name());
    let safe = is_valid_id(&rec.id) && rec.asset_dir == expected_parent.join(&rec.id);
    if !safe {
        errors.push(format!("Refusing to delete unexpected folder {}.", rec.asset_dir.display()));
    } else if let Err(e) = tokio::fs::remove_dir_all(&rec.asset_dir).await {
        if e.kind() != std::io::ErrorKind::NotFound {
            errors.push(format!("Cannot delete {}: {e}", rec.asset_dir.display()));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Error::other(errors.join(" ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn ids_are_valid() {
        for _ in 0..100 {
            assert!(is_valid_id(&new_id()));
        }
        assert!(!is_valid_id("../etc"));
        assert!(!is_valid_id("ABCDEFGHIJ"));
    }

    #[test]
    fn derives_game_names() {
        let root = Path::new(r"Y:\Clips");
        assert_eq!(game_name(root, &root.join("Valorant").join("a.mp4")).as_deref(), Some("Valorant"));
        assert_eq!(game_name(root, &root.join("a.mp4")), None);
    }

    #[test]
    fn builds_masked_links() {
        let url = "https://fb.example.com/api/public/dl/uh4SfNAS?inline=true";
        assert_eq!(
            masked_link("Clip · 2026-11-18 20:41", url),
            "[Clip · 2026-11-18 20:41](https://fb.example.com/api/public/dl/uh4SfNAS?inline=true)"
        );
        assert_eq!(masked_link("a]b[c*d_e\\", "https://x/y"), r"[a\]b\[c\*d\_e\\](https://x/y)");
        assert_eq!(masked_link("  ", "https://x/(y)"), "[Clip](https://x/%28y%29)");
        assert_eq!(masked_link("two\nlines", "https://x"), "[two lines](https://x)");
    }

    #[test]
    fn builds_titles() {
        let t = Local.with_ymd_and_hms(2026, 11, 18, 20, 41, 18).unwrap();
        assert_eq!(page_title(Some("Valorant"), t), "Valorant · 2026-11-18 20:41");
        assert_eq!(page_title(None, t), "Clip · 2026-11-18 20:41");
    }
}
