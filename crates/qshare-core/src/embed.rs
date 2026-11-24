//! The public index.html that Discord reads. No JavaScript: Discord runs none
//! and File Browser sends `script-src 'none'` on inline files.

/// Escape text for use in HTML element content and double-quoted attributes.
pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            // Control characters other than tab/newline have no place in a title.
            c if c.is_control() && c != '\t' && c != '\n' => {}
            c => out.push(c),
        }
    }
    out
}

/// Discord limits og:title to 70 bytes. Cut on a char boundary.
pub fn truncate_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub const TITLE_MAX_BYTES: usize = 70;

#[derive(Debug, Clone)]
pub struct EmbedPage {
    pub title: String,
    pub video_url: String,
    /// One of video/mp4, video/webm, video/quicktime.
    pub video_mime: &'static str,
    pub video_width: u32,
    pub video_height: u32,
    pub image_url: String,
    pub image_width: u32,
    pub image_height: u32,
}

impl EmbedPage {
    pub fn render(&self) -> String {
        let title = escape_html(truncate_bytes(self.title.trim(), TITLE_MAX_BYTES));
        let video = escape_html(&self.video_url);
        let image = escape_html(&self.image_url);
        let mime = escape_html(self.video_mime);
        let (vw, vh, iw, ih) = (self.video_width, self.video_height, self.image_width, self.image_height);
        format!(
            r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex, nofollow">
<title>{title}</title>
<meta property="og:type" content="video.other">
<meta property="og:title" content="{title}">
<meta property="og:video" content="{video}">
<meta property="og:video:secure_url" content="{video}">
<meta property="og:video:type" content="{mime}">
<meta property="og:video:width" content="{vw}">
<meta property="og:video:height" content="{vh}">
<meta property="og:image" content="{image}">
<meta property="og:image:width" content="{iw}">
<meta property="og:image:height" content="{ih}">
<style>html,body{{margin:0;height:100%;background:#000}}video{{display:block;width:100%;height:100%;object-fit:contain}}</style>
</head>
<body>
<video controls preload="metadata" playsinline width="{vw}" height="{vh}" poster="{image}" src="{video}"></video>
</body>
</html>
"#
        )
    }
}

/// MIME type Discord accepts for a container extension, if any.
pub fn video_mime_for_ext(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "mp4" | "m4v" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        "mov" => Some("video/quicktime"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_all_special_characters() {
        assert_eq!(
            escape_html(r#"<script>alert("x")</script> & 'y'"#),
            "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; &amp; &#39;y&#39;"
        );
        assert_eq!(escape_html("a\u{0}b\u{1b}c"), "abc");
        assert_eq!(escape_html("Játék – ő"), "Játék – ő");
    }

    #[test]
    fn truncates_on_char_boundary() {
        assert_eq!(truncate_bytes("abc", 70), "abc");
        let s = "ő".repeat(40); // 80 bytes
        let t = truncate_bytes(&s, 70);
        assert_eq!(t.len(), 70);
        assert!(t.chars().all(|c| c == 'ő'));
        assert_eq!(truncate_bytes("aő", 2), "a");
    }

    #[test]
    fn renders_required_tags_escaped() {
        let page = EmbedPage {
            title: r#"Game "X" <1> & co"#.into(),
            video_url: "https://fb.example.com/api/public/dl/AAAA/video.mp4?inline=true&x=1".into(),
            video_mime: "video/mp4",
            video_width: 1920,
            video_height: 1080,
            image_url: "https://fb.example.com/api/public/dl/BBBB/preview.jpg?inline=true".into(),
            image_width: 1280,
            image_height: 720,
        };
        let html = page.render();
        assert!(html.contains(r#"<meta property="og:type" content="video.other">"#));
        assert!(html.contains(r#"<meta property="og:title" content="Game &quot;X&quot; &lt;1&gt; &amp; co">"#));
        assert!(html.contains(
            r#"<meta property="og:video" content="https://fb.example.com/api/public/dl/AAAA/video.mp4?inline=true&amp;x=1">"#
        ));
        assert!(html.contains(r#"<meta property="og:video:type" content="video/mp4">"#));
        assert!(html.contains(r#"<meta property="og:video:width" content="1920">"#));
        assert!(html.contains(r#"<meta property="og:video:height" content="1080">"#));
        assert!(html.contains(r#"<meta property="og:image:width" content="1280">"#));
        assert!(html.contains(r#"<meta property="og:image:height" content="720">"#));
        assert!(html.contains("<video controls"));
        assert!(!html.to_lowercase().contains("<script"));
        assert!(!html.contains("<1>"));
    }

    #[test]
    fn maps_mime_types() {
        assert_eq!(video_mime_for_ext("MP4"), Some("video/mp4"));
        assert_eq!(video_mime_for_ext("mov"), Some("video/quicktime"));
        assert_eq!(video_mime_for_ext("webm"), Some("video/webm"));
        assert_eq!(video_mime_for_ext("mkv"), None);
    }
}
