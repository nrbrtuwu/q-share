use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Every message is written to be shown to the user as "Error: {message}".
#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    Config(String),

    #[error("{0}")]
    Mapping(String),

    #[error("File Browser {version} is older than {minimum}. Update File Browser first.")]
    ServerTooOld { version: String, minimum: String },

    #[error("File Browser login failed for user \"{0}\". Check the username and password.")]
    LoginFailed(String),

    #[error("File Browser rejected the request twice with 401 after logging in again.")]
    Unauthorized,

    #[error("File Browser returned {status} for {method} {path}: {body}")]
    Http {
        method: String,
        path: String,
        status: u16,
        body: String,
    },

    #[error("Cannot reach File Browser at {url}: {source}")]
    Network {
        url: String,
        #[source]
        source: reqwest::Error,
    },

    #[error("{0} not found. Install FFmpeg and put it on PATH, or set its path in settings.")]
    ToolMissing(String),

    #[error("{tool} failed: {message}")]
    Tool { tool: String, message: String },

    #[error("Password store: {0}")]
    Secret(String),

    #[error("{0}")]
    Other(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Error {
    pub fn other(msg: impl Into<String>) -> Self {
        Error::Other(msg.into())
    }
}
