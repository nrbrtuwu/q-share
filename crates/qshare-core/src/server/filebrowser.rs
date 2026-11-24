//! Client for File Browser 2.63.x (filebrowser/filebrowser, the final release line).
//!
//! Confirmed against the v2.63.23 source:
//! - `POST /api/login` with JSON `{username, password, recaptcha}` returns the JWT
//!   as `text/plain`; wrong credentials give 403.
//! - Authenticated requests send the JWT in the `X-Auth` header. An expired or
//!   bad token gives 401.
//! - The JWT payload carries `user.perm` (admin, create, delete, share, download, ...).
//! - `POST /api/share/{path}` with JSON `{password, expires, unit}`; `expires` is a
//!   string, `unit` is seconds|minutes|hours|days, an empty `expires` means never.
//!   Returns `{hash, path, userID, expire, hasPassword}`. The path must exist.
//! - `GET /api/share/{path}` lists shares for a path, `DELETE /api/share/{hash}` removes one.
//! - Creating and serving shares both require the share AND download permissions.
//! - `GET /api/resources/{path}` returns file info; `POST /api/resources/{path}/`
//!   (trailing slash) creates a folder; `DELETE /api/resources/{path}` deletes.
//! - `/api/public/dl/{hash}/{anything}` serves a file share; `?inline=true` sets
//!   `Content-Disposition: inline`, otherwise it is an attachment.

use async_trait::async_trait;
use base64::Engine;
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use tokio::sync::Mutex;

use super::{Expiry, FileServer, Permissions, RemoteFile, ShareLink};
use crate::urls::{public_file_url, BaseUrl};
use crate::{version, Error, Result};

pub struct FileBrowserClient {
    lan: BaseUrl,
    public: BaseUrl,
    username: String,
    password: String,
    http: reqwest::Client,
    token: Mutex<Option<String>>,
}

#[derive(Deserialize)]
struct ShareResponse {
    hash: String,
    path: String,
    #[serde(default)]
    expire: i64,
}

#[derive(Deserialize)]
struct ResourceResponse {
    #[serde(default)]
    path: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    size: i64,
    #[serde(rename = "isDir", default)]
    is_dir: bool,
}

#[derive(Deserialize)]
struct TokenClaims {
    user: TokenUser,
}

#[derive(Deserialize)]
struct TokenUser {
    perm: TokenPerm,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TokenPerm {
    admin: bool,
    create: bool,
    delete: bool,
    share: bool,
    download: bool,
}

impl FileBrowserClient {
    pub fn new(lan: BaseUrl, public: BaseUrl, username: impl Into<String>, password: impl Into<String>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("q-share/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|e| Error::other(format!("HTTP client: {e}")))?;
        Ok(FileBrowserClient {
            lan,
            public,
            username: username.into(),
            password: password.into(),
            http,
            token: Mutex::new(None),
        })
    }

    pub fn lan(&self) -> &BaseUrl {
        &self.lan
    }

    pub fn public(&self) -> &BaseUrl {
        &self.public
    }

    async fn login(&self) -> Result<String> {
        let url = self.lan.join_raw("api/login");
        let body = serde_json::json!({
            "username": self.username,
            "password": self.password,
            "recaptcha": "",
        });
        let resp = self
            .http
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|source| Error::Network { url: url.clone(), source })?;
        match resp.status() {
            s if s.is_success() => {
                let token = resp.text().await.map_err(|source| Error::Network { url, source })?;
                let token = token.trim().to_string();
                if token.matches('.').count() != 2 {
                    return Err(Error::other("File Browser login returned something that is not a token."));
                }
                Ok(token)
            }
            StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => Err(Error::LoginFailed(self.username.clone())),
            _ => Err(http_error("POST", "/api/login", resp).await),
        }
    }

    async fn token(&self, force_new: bool) -> Result<String> {
        let mut guard = self.token.lock().await;
        if !force_new {
            if let Some(t) = guard.as_ref() {
                return Ok(t.clone());
            }
        }
        let t = self.login().await?;
        *guard = Some(t.clone());
        Ok(t)
    }

    /// Send an authenticated request. On 401, log in again once and retry.
    /// A second 401 becomes [`Error::Unauthorized`].
    async fn send<F>(&self, method: Method, url: String, build: F) -> Result<Response>
    where
        F: Fn(RequestBuilder) -> RequestBuilder,
    {
        let display_path = url.strip_prefix(self.lan.as_str()).unwrap_or(&url).to_string();
        for attempt in 0..2 {
            let token = self.token(attempt > 0).await?;
            let req = build(self.http.request(method.clone(), &url).header("X-Auth", token));
            let resp = req
                .send()
                .await
                .map_err(|source| Error::Network { url: url.clone(), source })?;
            if resp.status() == StatusCode::UNAUTHORIZED {
                continue;
            }
            if !resp.status().is_success() {
                return Err(http_error(method.as_str(), &display_path, resp).await);
            }
            return Ok(resp);
        }
        *self.token.lock().await = None;
        Err(Error::Unauthorized)
    }

    async fn json<T: for<'de> Deserialize<'de>>(&self, resp: Response) -> Result<T> {
        let url = resp.url().to_string();
        resp.json::<T>()
            .await
            .map_err(|e| Error::other(format!("Unexpected reply from File Browser at {url}: {e}")))
    }
}

async fn http_error(method: &str, path: &str, resp: Response) -> Error {
    let status = resp.status().as_u16();
    let mut body = resp.text().await.unwrap_or_default();
    body.truncate(200);
    Error::Http {
        method: method.to_string(),
        path: path.to_string(),
        status,
        body: body.trim().to_string(),
    }
}

/// Read permissions from the JWT payload. File Browser verifies the signature;
/// the client only reads the claims it was given.
pub fn permissions_from_token(token: &str) -> Result<Permissions> {
    let payload = token
        .split('.')
        .nth(1)
        .ok_or_else(|| Error::other("Login token has no payload."))?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .map_err(|e| Error::other(format!("Login token payload is not base64: {e}")))?;
    let claims: TokenClaims =
        serde_json::from_slice(&bytes).map_err(|e| Error::other(format!("Login token payload: {e}")))?;
    let p = claims.user.perm;
    Ok(Permissions {
        admin: p.admin,
        create: p.create,
        delete: p.delete,
        share: p.share,
        download: p.download,
    })
}

fn expiry_body(expiry: Expiry) -> serde_json::Value {
    match expiry {
        Expiry::Days(n) => serde_json::json!({ "password": "", "expires": n.to_string(), "unit": "days" }),
        Expiry::Never => serde_json::json!({ "password": "", "expires": "", "unit": "days" }),
    }
}

#[async_trait]
impl FileServer for FileBrowserClient {
    async fn version(&self) -> Result<String> {
        let url = format!("{}/", self.lan.as_str());
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|source| Error::Network { url: url.clone(), source })?;
        if !resp.status().is_success() {
            return Err(http_error("GET", "/", resp).await);
        }
        let html = resp.text().await.map_err(|source| Error::Network { url: url.clone(), source })?;
        version::from_index_html(&html)
            .ok_or_else(|| Error::other(format!("{url} does not look like File Browser: no version on the page.")))
    }

    async fn permissions(&self) -> Result<Permissions> {
        let token = self.token(false).await?;
        permissions_from_token(&token)
    }

    async fn stat(&self, path: &str) -> Result<RemoteFile> {
        let url = self.lan.api_path("api/resources", path);
        let resp = self.send(Method::GET, url, |r| r).await?;
        let r: ResourceResponse = self.json(resp).await?;
        Ok(RemoteFile {
            path: if r.path.is_empty() { path.to_string() } else { r.path },
            name: r.name,
            size: r.size.max(0) as u64,
            is_dir: r.is_dir,
        })
    }

    async fn create_share(&self, path: &str, expiry: Expiry) -> Result<ShareLink> {
        let url = self.lan.api_path("api/share", path);
        let body = expiry_body(expiry);
        let resp = self.send(Method::POST, url, |r| r.json(&body)).await?;
        let s: ShareResponse = self.json(resp).await?;
        Ok(ShareLink { hash: s.hash, path: s.path, expire: s.expire })
    }

    async fn list_shares(&self, path: &str) -> Result<Vec<ShareLink>> {
        let url = self.lan.api_path("api/share", path);
        let resp = self.send(Method::GET, url, |r| r).await?;
        let list: Vec<ShareResponse> = self.json(resp).await?;
        Ok(list
            .into_iter()
            .map(|s| ShareLink { hash: s.hash, path: s.path, expire: s.expire })
            .collect())
    }

    async fn delete_share(&self, hash: &str) -> Result<()> {
        if hash.is_empty() || hash.contains('/') {
            return Err(Error::other(format!("Invalid share hash \"{hash}\".")));
        }
        let url = self.lan.join_raw(&format!("api/share/{hash}"));
        self.send(Method::DELETE, url, |r| r).await?;
        Ok(())
    }

    async fn mkdir(&self, path: &str) -> Result<()> {
        let dir = format!("{}/", path.trim_end_matches('/'));
        let url = self.lan.api_path("api/resources", &dir);
        self.send(Method::POST, url, |r| r).await?;
        Ok(())
    }

    async fn delete(&self, path: &str) -> Result<()> {
        let url = self.lan.api_path("api/resources", path);
        self.send(Method::DELETE, url, |r| r).await?;
        Ok(())
    }

    fn public_url(&self, share: &ShareLink, file_name: &str) -> String {
        public_file_url(&self.public, &share.hash, file_name, true)
    }
}
