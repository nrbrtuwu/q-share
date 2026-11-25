//! Sharing = one public File Browser share of the original clip file.
//! No copies, no pages, no extra folders. Discord embeds the video link
//! directly (confirmed on PC and phone, 2026-11-24).

use std::path::Path;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use crate::config::{ClipFolder, LinkFormat};
use crate::mapping::FolderMapping;
use crate::server::{Expiry, FileServer, ShareLink};
use crate::Result;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SharedClip {
    pub share: ShareLink,
    /// Public link, e.g. https://fb.example.com/api/public/dl/{hash}/clip.mp4?inline=true
    pub url: String,
    /// Game and date, used as masked-link text.
    pub title: String,
    /// True when an existing, still valid share was reused.
    pub reused: bool,
}

/// Game name = first subfolder below the clip root, if any.
pub fn game_name(root: &Path, clip: &Path) -> Option<String> {
    let rel = clip.strip_prefix(root).ok()?;
    let mut comps = rel.components();
    let first = comps.next()?;
    comps.next()?; // must be a folder, not the file itself
    Some(first.as_os_str().to_string_lossy().into_owned())
}

pub fn clip_title(game: Option<&str>, modified: DateTime<Local>) -> String {
    let date = modified.format("%Y-%m-%d %H:%M");
    match game {
        Some(g) if !g.trim().is_empty() => format!("{} · {date}", g.trim()),
        _ => format!("Clip · {date}"),
    }
}

/// File name used after the hash in the public URL. File Browser ignores it
/// for file shares; it keeps the clip's own name out of the link.
pub fn url_file_name(clip: &Path) -> String {
    let ext = clip
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| "mp4".into());
    format!("clip.{ext}")
}

/// A share is still usable if it never expires or has more than a minute left.
pub fn is_valid(share: &ShareLink, now_unix: i64) -> bool {
    share.expire == 0 || share.expire > now_unix + 60
}

/// Title for a clip: game (subfolder) and modified time.
pub fn title_for(folder: &ClipFolder, clip: &Path) -> Result<String> {
    let modified: DateTime<Local> = std::fs::metadata(clip)?.modified()?.into();
    Ok(clip_title(game_name(&folder.windows_path, clip).as_deref(), modified))
}

/// Share one clip. Returns the existing link if the clip already has a valid share.
pub async fn share_clip(
    server: &dyn FileServer,
    folder: &ClipFolder,
    clip: &Path,
    expiry: Expiry,
    now_unix: i64,
) -> Result<SharedClip> {
    let title = title_for(folder, clip)?;
    share_file(server, folder, clip, title, expiry, now_unix).await
}

/// Share any file inside the clip folder (the clip or its Discord copy)
/// under the given title. Reuses a valid existing share of that file.
pub async fn share_file(
    server: &dyn FileServer,
    folder: &ClipFolder,
    file: &Path,
    title: String,
    expiry: Expiry,
    now_unix: i64,
) -> Result<SharedClip> {
    let mapping = FolderMapping::new(&folder.windows_path, &folder.server_path)?;
    let server_path = mapping.to_server(file)?;
    let name = url_file_name(file);

    let existing = server.list_shares(&server_path).await?;
    if let Some(s) = existing.into_iter().filter(|s| is_valid(s, now_unix)).max_by_key(|s| {
        // Prefer never-expiring, then the one that lasts longest.
        if s.expire == 0 { i64::MAX } else { s.expire }
    }) {
        let url = server.public_url(&s, &name);
        return Ok(SharedClip { share: s, url, title, reused: true });
    }

    let share = server.create_share(&server_path, expiry).await?;
    let url = server.public_url(&share, &name);
    Ok(SharedClip { share, url, title, reused: false })
}

/// Discord markdown masked link: `[text](url)`. Brackets, backslashes and
/// markdown markers in the text are escaped so a clip name cannot break it.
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
pub fn clipboard_text(title: &str, url: &str, format: LinkFormat) -> String {
    match format {
        LinkFormat::Plain => url.to_string(),
        LinkFormat::Masked => masked_link(title, url),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{Permissions, RemoteFile};
    use async_trait::async_trait;
    use chrono::TimeZone;
    use std::path::PathBuf;
    use std::sync::Mutex;

    #[test]
    fn derives_game_names() {
        let root = Path::new(r"Y:\Clips");
        assert_eq!(game_name(root, &root.join("Valorant").join("a.mp4")).as_deref(), Some("Valorant"));
        assert_eq!(game_name(root, &root.join("a.mp4")), None);
    }

    #[test]
    fn builds_titles_and_names() {
        let t = Local.with_ymd_and_hms(2026, 11, 18, 20, 41, 18).unwrap();
        assert_eq!(clip_title(Some("Valorant"), t), "Valorant · 2026-11-18 20:41");
        assert_eq!(clip_title(None, t), "Clip · 2026-11-18 20:41");
        assert_eq!(url_file_name(Path::new(r"Y:\c\Replay 1.MP4")), "clip.mp4");
        assert_eq!(url_file_name(Path::new(r"Y:\c\x.mov")), "clip.mov");
    }

    #[test]
    fn builds_masked_links() {
        let url = "https://fb.example.com/api/public/dl/5DAznHja/clip.mp4?inline=true";
        assert_eq!(
            masked_link("Clip · 2026-11-18 20:41", url),
            "[Clip · 2026-11-18 20:41](https://fb.example.com/api/public/dl/5DAznHja/clip.mp4?inline=true)"
        );
        assert_eq!(masked_link("a]b[c*d_e\\", "https://x/y"), r"[a\]b\[c\*d\_e\\](https://x/y)");
        assert_eq!(masked_link("  ", "https://x/(y)"), "[Clip](https://x/%28y%29)");
        assert_eq!(masked_link("two\nlines", "https://x"), "[two lines](https://x)");
        assert_eq!(clipboard_text("T", "https://x", LinkFormat::Plain), "https://x");
    }

    #[test]
    fn validity() {
        let s = |expire| ShareLink { hash: "h".into(), path: "/a".into(), expire };
        assert!(is_valid(&s(0), 1000));
        assert!(is_valid(&s(2000), 1000));
        assert!(!is_valid(&s(1030), 1000));
        assert!(!is_valid(&s(500), 1000));
    }

    /// In-memory FileServer for share_clip tests.
    struct Fake {
        shares: Mutex<Vec<ShareLink>>,
        created: Mutex<u32>,
    }

    #[async_trait]
    impl FileServer for Fake {
        async fn version(&self) -> Result<String> {
            Ok("2.63.23".into())
        }
        async fn permissions(&self) -> Result<Permissions> {
            Ok(Permissions::default())
        }
        async fn stat(&self, path: &str) -> Result<RemoteFile> {
            Ok(RemoteFile { path: path.into(), name: String::new(), size: 0, is_dir: false })
        }
        async fn create_share(&self, path: &str, expiry: Expiry) -> Result<ShareLink> {
            *self.created.lock().unwrap() += 1;
            let expire = match expiry {
                Expiry::Never => 0,
                Expiry::Days(d) => 1_000 + d as i64 * 86_400,
            };
            let s = ShareLink { hash: format!("new{}", self.created.lock().unwrap()), path: path.into(), expire };
            self.shares.lock().unwrap().push(s.clone());
            Ok(s)
        }
        async fn list_shares(&self, path: &str) -> Result<Vec<ShareLink>> {
            Ok(self.shares.lock().unwrap().iter().filter(|s| s.path == path).cloned().collect())
        }
        async fn delete_share(&self, _hash: &str) -> Result<()> {
            Ok(())
        }
        async fn mkdir(&self, _path: &str) -> Result<()> {
            Ok(())
        }
        async fn delete(&self, _path: &str) -> Result<()> {
            Ok(())
        }
        fn public_url(&self, share: &ShareLink, file_name: &str) -> String {
            format!("https://fb.example.com/api/public/dl/{}/{}?inline=true", share.hash, file_name)
        }
    }

    #[tokio::test]
    async fn shares_once_then_reuses_valid_link() {
        let dir = std::env::temp_dir().join(format!("qshare-share-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Valorant")).unwrap();
        let clip = dir.join("Valorant").join("ace.mp4");
        std::fs::write(&clip, b"x").unwrap();
        let folder = ClipFolder { windows_path: dir.clone(), server_path: "/Clips".into(), ..Default::default() };
        let fake = Fake {
            shares: Mutex::new(vec![
                // An expired share for the same file must be ignored.
                ShareLink { hash: "old".into(), path: "/Clips/Valorant/ace.mp4".into(), expire: 10 },
            ]),
            created: Mutex::new(0),
        };

        let a = share_clip(&fake, &folder, &clip, Expiry::Days(7), 1_000).await.unwrap();
        assert!(!a.reused);
        assert_eq!(a.url, "https://fb.example.com/api/public/dl/new1/clip.mp4?inline=true");
        assert!(a.title.starts_with("Valorant · "));

        let b = share_clip(&fake, &folder, &clip, Expiry::Days(7), 2_000).await.unwrap();
        assert!(b.reused);
        assert_eq!(b.share.hash, "new1");
        assert_eq!(*fake.created.lock().unwrap(), 1);

        let outside = PathBuf::from(r"Z:\elsewhere\x.mp4");
        assert!(share_clip(&fake, &folder, &outside, Expiry::Never, 0).await.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
