//! File Browser password in Windows Credential Manager (via the keyring crate).

use crate::{Error, Result};

const SERVICE: &str = "q-share";

/// One credential per server and user: "http://host:port|username".
fn entry(server_url: &str, username: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, &format!("{server_url}|{username}")).map_err(|e| Error::Secret(e.to_string()))
}

pub fn set_password(server_url: &str, username: &str, password: &str) -> Result<()> {
    entry(server_url, username)?
        .set_password(password)
        .map_err(|e| Error::Secret(e.to_string()))
}

pub fn get_password(server_url: &str, username: &str) -> Result<String> {
    match entry(server_url, username)?.get_password() {
        Ok(p) => Ok(p),
        Err(keyring::Error::NoEntry) => Err(Error::Secret(format!(
            "No saved password for \"{username}\" at {server_url}. Log in first."
        ))),
        Err(e) => Err(Error::Secret(e.to_string())),
    }
}

pub fn delete_password(server_url: &str, username: &str) -> Result<()> {
    match entry(server_url, username)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(Error::Secret(e.to_string())),
    }
}
