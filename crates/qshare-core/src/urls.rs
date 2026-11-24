//! URL building for the File Browser API and public share links.

use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use url::Url;

use crate::{Error, Result};

/// Characters escaped inside one path segment (RFC 3986 pchar minus a few that
/// File Browser or proxies treat specially).
const SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}')
    .add(b'+')
    .add(b'&')
    .add(b';')
    .add(b'=');

/// A server root such as `https://example.com` or `https://example.com/files`.
/// Stored without a trailing slash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseUrl(String);

impl BaseUrl {
    pub fn parse(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        let url = Url::parse(trimmed)
            .map_err(|e| Error::Config(format!("\"{trimmed}\" is not a valid URL: {e}")))?;
        if url.scheme() != "http" && url.scheme() != "https" {
            return Err(Error::Config(format!("\"{trimmed}\" must start with http:// or https://")));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(Error::Config(format!("\"{trimmed}\" must not contain ? or #")));
        }
        let s = url.as_str().trim_end_matches('/').to_string();
        Ok(BaseUrl(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_https(&self) -> bool {
        self.0.starts_with("https://")
    }

    /// `base + "/" + rest`, where `rest` is already encoded.
    pub fn join_raw(&self, rest: &str) -> String {
        format!("{}/{}", self.0, rest.trim_start_matches('/'))
    }

    /// An API route with a File Browser path appended, e.g.
    /// `api("api/share", "/OBS Clips/a.mp4")` -> `.../api/share/OBS%20Clips/a.mp4`.
    pub fn api_path(&self, route: &str, server_path: &str) -> String {
        let route = route.trim_matches('/');
        let encoded = encode_path(server_path);
        format!("{}/{}{}", self.0, route, encoded)
    }
}

/// Percent-encode each segment of a File Browser path. Keeps the leading slash
/// and a trailing slash (File Browser uses a trailing slash to mean "directory").
pub fn encode_path(server_path: &str) -> String {
    let p = server_path.replace('\\', "/");
    let trailing = p.ends_with('/') && p.len() > 1;
    let segments: Vec<String> = p
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| utf8_percent_encode(s, SEGMENT).to_string())
        .collect();
    let mut out = String::from("/");
    out.push_str(&segments.join("/"));
    if trailing {
        out.push('/');
    }
    out
}

/// Public download URL for a single-file share:
/// `{public}/api/public/dl/{hash}/{name}?inline=true`.
/// File Browser ignores the name for file shares; it keeps clip names out of
/// links and gives browsers a sensible extension.
/// An empty `file_name` gives the shortest form, `/api/public/dl/{hash}`.
pub fn public_file_url(public: &BaseUrl, hash: &str, file_name: &str, inline: bool) -> String {
    let mut s = format!("{}/api/public/dl/{}", public.as_str(), utf8_percent_encode(hash, SEGMENT));
    if !file_name.is_empty() {
        s.push('/');
        s.push_str(&utf8_percent_encode(file_name, SEGMENT).to_string());
    }
    if inline {
        s.push_str("?inline=true");
    }
    s
}

/// Short page link via a proxy rewrite: `{short_base}/{hash}`, e.g.
/// `https://fb.example.com/c/Ab-_12cd`. The proxy maps it to
/// `/api/public/dl/{hash}?inline=true` (see deploy/).
pub fn short_page_url(short_base: &BaseUrl, hash: &str) -> String {
    format!("{}/{}", short_base.as_str(), utf8_percent_encode(hash, SEGMENT))
}

/// Append a cache-busting parameter, for retesting a link in Discord.
pub fn with_cache_bust(url: &str, v: u32) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}v={v}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_normalizes() {
        assert_eq!(BaseUrl::parse("https://fb.example.com/").unwrap().as_str(), "https://fb.example.com");
        assert_eq!(BaseUrl::parse(" https://example.com/files/ ").unwrap().as_str(), "https://example.com/files");
        assert_eq!(BaseUrl::parse("http://100.64.0.100:5469/").unwrap().as_str(), "http://100.64.0.100:5469");
        assert!(BaseUrl::parse("ftp://x").is_err());
        assert!(BaseUrl::parse("not a url").is_err());
        assert!(BaseUrl::parse("https://x/?a=1").is_err());
    }

    #[test]
    fn encodes_paths() {
        assert_eq!(encode_path("/Kilppek/OBS Clips/a b.mp4"), "/Kilppek/OBS%20Clips/a%20b.mp4");
        assert_eq!(encode_path("/a#b/c?d.mp4"), "/a%23b/c%3Fd.mp4");
        assert_eq!(encode_path("/clipshare/abc/"), "/clipshare/abc/");
        assert_eq!(encode_path("/"), "/");
        assert_eq!(encode_path("rel\\win\\path.mp4"), "/rel/win/path.mp4");
        assert_eq!(encode_path("/100%.mp4"), "/100%25.mp4");
        assert_eq!(encode_path("/Játék/ő.mp4"), "/J%C3%A1t%C3%A9k/%C5%91.mp4");
    }

    #[test]
    fn builds_api_paths_with_base_path() {
        let lan = BaseUrl::parse("http://host:8080/files/").unwrap();
        assert_eq!(
            lan.api_path("api/share", "/OBS Clips/x.mp4"),
            "http://host:8080/files/api/share/OBS%20Clips/x.mp4"
        );
        assert_eq!(lan.join_raw("/api/login"), "http://host:8080/files/api/login");
    }

    #[test]
    fn builds_public_urls() {
        let public = BaseUrl::parse("https://fb.example.com").unwrap();
        assert_eq!(
            public_file_url(&public, "Ab-_12cd", "index.html", true),
            "https://fb.example.com/api/public/dl/Ab-_12cd/index.html?inline=true"
        );
        assert_eq!(
            public_file_url(&public, "uh4SfNAS", "", true),
            "https://fb.example.com/api/public/dl/uh4SfNAS?inline=true"
        );
        let with_base = BaseUrl::parse("https://example.com/files").unwrap();
        assert_eq!(
            public_file_url(&with_base, "h", "video.mp4", false),
            "https://example.com/files/api/public/dl/h/video.mp4"
        );
        assert_eq!(
            with_cache_bust("https://x/a?inline=true", 2),
            "https://x/a?inline=true&v=2"
        );
        assert_eq!(with_cache_bust("https://x/a", 3), "https://x/a?v=3");
    }

    #[test]
    fn builds_short_urls() {
        let short = BaseUrl::parse("https://fb.example.com/c/").unwrap();
        assert_eq!(short_page_url(&short, "uh4SfNAS"), "https://fb.example.com/c/uh4SfNAS");
        let sub = BaseUrl::parse("https://c.example.com").unwrap();
        assert_eq!(short_page_url(&sub, "Ab-_12cd"), "https://c.example.com/Ab-_12cd");
    }
}
