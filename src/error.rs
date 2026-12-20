use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum OmogError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("SQLite error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("TOML parse error: {0}")]
    Toml(#[from] toml::de::Error),

    #[error("TOML serialize error: {0}")]
    TomlSer(#[from] toml::ser::Error),

    #[error("HTTP error: {0}")]
    Http(String),

    #[error("Invalid configuration: {0}")]
    InvalidConfig(String),

    #[error("Explicit confirmation required: {0}")]
    ConfirmationRequired(String),

    #[error("Unsafe path {path:?}: {reason}")]
    UnsafePath { path: PathBuf, reason: String },

    #[error("Verification failed: {0}")]
    VerifyFailed(String),

    #[error("Invalid argument: {0}")]
    InvalidArg(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Engine error: {0}")]
    Engine(String),
}

pub type Result<T> = std::result::Result<T, OmogError>;

pub mod exit_code {
    pub const OK: i32 = 0;
    pub const GENERAL: i32 = 1;
    pub const INVALID_ARG: i32 = 2;
    pub const NOT_FOUND: i32 = 3;
    pub const VERIFY_FAILED: i32 = 4;
    pub const UNSAFE_PATH: i32 = 5;
    pub const CONFIRMATION_REQUIRED: i32 = 6;
}

impl OmogError {
    pub fn exit_code(&self) -> i32 {
        match self {
            OmogError::InvalidConfig(_) | OmogError::InvalidArg(_) => exit_code::INVALID_ARG,
            OmogError::NotFound(_) => exit_code::NOT_FOUND,
            OmogError::VerifyFailed(_) => exit_code::VERIFY_FAILED,
            OmogError::UnsafePath { .. } => exit_code::UNSAFE_PATH,
            OmogError::ConfirmationRequired(_) => exit_code::CONFIRMATION_REQUIRED,
            _ => exit_code::GENERAL,
        }
    }
}
