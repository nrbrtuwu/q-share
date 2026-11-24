//! File Browser version handling.

use crate::{Error, Result};

/// The final File Browser release. The project was archived after it.
pub const MINIMUM_FILEBROWSER: &str = "2.63.23";

/// Parse "2.63.23", "v2.63.23" or "2.63.23-rc1" into (major, minor, patch).
pub fn parse(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim().trim_start_matches('v');
    let core = v.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

/// Ok when `version` is at least [`MINIMUM_FILEBROWSER`].
pub fn require_minimum(version: &str) -> Result<()> {
    let have = parse(version)
        .ok_or_else(|| Error::other(format!("Cannot read File Browser version \"{version}\".")))?;
    let need = parse(MINIMUM_FILEBROWSER).expect("valid constant");
    if have < need {
        return Err(Error::ServerTooOld {
            version: version.to_string(),
            minimum: MINIMUM_FILEBROWSER.to_string(),
        });
    }
    Ok(())
}

/// Pull `"Version":"x.y.z"` out of the File Browser index page.
/// The page embeds its settings as JSON, sometimes with escaped quotes.
pub fn from_index_html(html: &str) -> Option<String> {
    let flat = html.replace("\\\"", "\"");
    let key = "\"Version\"";
    let start = flat.find(key)? + key.len();
    let rest = flat[start..].trim_start().strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        assert_eq!(parse("2.63.23"), Some((2, 63, 23)));
        assert_eq!(parse("v2.63.23"), Some((2, 63, 23)));
        assert_eq!(parse("2.63.23-rc1"), Some((2, 63, 23)));
        assert_eq!(parse("2.63"), Some((2, 63, 0)));
        assert_eq!(parse("junk"), None);
    }

    #[test]
    fn enforces_minimum() {
        assert!(require_minimum("2.63.23").is_ok());
        assert!(require_minimum("2.64.0").is_ok());
        assert!(matches!(require_minimum("2.63.22"), Err(Error::ServerTooOld { .. })));
        assert!(matches!(require_minimum("2.9.99"), Err(Error::ServerTooOld { .. })));
    }

    #[test]
    fn reads_index_page() {
        let html = r#"<script>window.FileBrowser = {"BaseURL":"","Version":"2.63.23","NoAuth":false};</script>"#;
        assert_eq!(from_index_html(html).as_deref(), Some("2.63.23"));
        let escaped = r#"JSON.parse("{\"Version\": \"2.63.23\"}")"#;
        assert_eq!(from_index_html(escaped).as_deref(), Some("2.63.23"));
        assert_eq!(from_index_html("<html></html>"), None);
    }
}
