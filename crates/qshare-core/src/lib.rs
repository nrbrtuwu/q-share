//! q-share core: everything that is not UI.
//!
//! The Tauri app and the spike binary are thin layers over this crate.

pub mod config;
pub mod embed;
pub mod error;
pub mod mapping;
pub mod media;
pub mod secrets;
pub mod server;
pub mod share;
pub mod urls;
pub mod version;

pub use error::{Error, Result};

/// Name of the per-clip-root folder that holds share assets. The scanner skips it.
pub const DEFAULT_ASSET_DIR: &str = "clipshare";

/// Reverse-DNS app identifier. Also the config folder name under %APPDATA%.
pub const APP_ID: &str = "com.qshare.app";
