//! q-share core: everything that is not UI.
//!
//! The Tauri app and the spike binary are thin layers over this crate.

pub mod config;
pub mod db;
pub mod error;
pub mod mapping;
pub mod media;
pub mod range;
pub mod scan;
pub mod secrets;
pub mod server;
pub mod share;
pub mod urls;
pub mod version;
pub mod watch;

pub use error::{Error, Result};

/// Reverse-DNS app identifier. Also the config folder name under %APPDATA%.
pub const APP_ID: &str = "com.qshare.app";
