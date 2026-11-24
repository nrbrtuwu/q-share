//! The file server abstraction. File Browser is the only implementation today;
//! a move to another server (e.g. FileBrowser Quantum) means a new client that
//! implements [`FileServer`], nothing else.

pub mod filebrowser;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Expiry {
    Days(u32),
    Never,
}

impl Expiry {
    pub fn label(&self) -> String {
        match self {
            Expiry::Days(1) => "1 day".into(),
            Expiry::Days(n) => format!("{n} days"),
            Expiry::Never => "no expiry".into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    pub admin: bool,
    pub create: bool,
    pub delete: bool,
    pub share: bool,
    pub download: bool,
}

impl Permissions {
    /// Names of the permissions q-share needs but the user lacks.
    pub fn missing(&self, need_create: bool) -> Vec<&'static str> {
        let mut out = Vec::new();
        if !self.share {
            out.push("share");
        }
        if !self.download {
            out.push("download");
        }
        if need_create && !self.create {
            out.push("create");
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFile {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareLink {
    pub hash: String,
    pub path: String,
    /// Unix seconds; 0 means no expiry.
    pub expire: i64,
}

#[async_trait]
pub trait FileServer: Send + Sync {
    /// Server software version, readable without logging in.
    async fn version(&self) -> Result<String>;

    /// Log in (or reuse the cached token) and return the user's permissions.
    async fn permissions(&self) -> Result<Permissions>;

    /// Metadata for one file or folder, by server path.
    async fn stat(&self, path: &str) -> Result<RemoteFile>;

    /// Create a public, password-less share for a single file.
    async fn create_share(&self, path: &str, expiry: Expiry) -> Result<ShareLink>;

    /// Shares that exist for one file.
    async fn list_shares(&self, path: &str) -> Result<Vec<ShareLink>>;

    async fn delete_share(&self, hash: &str) -> Result<()>;

    /// Create a folder and its parents.
    async fn mkdir(&self, path: &str) -> Result<()>;

    /// Delete a file or folder.
    async fn delete(&self, path: &str) -> Result<()>;

    /// Public URL for a shared file, safe to give to Discord.
    fn public_url(&self, share: &ShareLink, file_name: &str) -> String;
}
